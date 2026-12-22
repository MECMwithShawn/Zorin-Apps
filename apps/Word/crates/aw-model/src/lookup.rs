//! Indexes behind the style and numbering lookups (`StyleSheet::get`, `Numbering::num`,
//! `Numbering::resolve_abstract` ...).
//!
//! Those were linear searches, run for every paragraph laid out, and a `numStyleLink`
//! chain cost one search per hop: a crafted numbering.xml of 20,000 linked abstractNums
//! (about 2 MB) made each numbered paragraph take over a second (audit 2026-11-29).
//! Property resolution now indexes the document's style sheet and numbering once, and
//! the lookups use the index: layout stays linear in the size of the document.
//!
//! An index lives in a small per-thread cache, keyed by the address of the value inside
//! its `Arc`, and holds a `Weak` to that `Arc`. While the `Weak` exists the allocation is
//! never reused, and the value cannot change in place: `Arc::make_mut` moves or copies it
//! to a new allocation, and `Arc::get_mut` refuses. So an entry whose `Arc` is still
//! alive describes the value exactly as it is, with no invalidation to forget. A value
//! that has no index on this thread (one not in an `Arc`, or not indexed yet) is searched
//! linearly, as before; the results are the same either way.

use std::cell::RefCell;
use std::collections::HashMap;
use std::collections::hash_map::Entry as MapEntry;
use std::rc::Rc;
use std::sync::{Arc, Weak};

use crate::numbering::Numbering;
use crate::style::{StyleKind, StyleSheet};

/// Values indexed per thread, for each kind: the documents open on the thread, and the
/// copies undo and layout keep. The oldest entry goes first.
const KEEP: usize = 8;

/// The ids of a style sheet.
pub(crate) struct StyleIndex {
    /// The first style with each `w:styleId`.
    pub by_id: HashMap<String, usize>,
    /// The first style with each `w:name`, in ASCII lower case.
    pub by_name: HashMap<String, usize>,
    /// The first default style (`w:default="1"`) of each kind, by [`kind_slot`].
    pub defaults: [Option<usize>; 4],
}

pub(crate) fn kind_slot(kind: StyleKind) -> usize {
    match kind {
        StyleKind::Paragraph => 0,
        StyleKind::Character => 1,
        StyleKind::Table => 2,
        StyleKind::Numbering => 3,
    }
}

impl StyleIndex {
    fn new(sheet: &StyleSheet) -> Self {
        let mut ix = StyleIndex {
            by_id: HashMap::with_capacity(sheet.styles.len()),
            by_name: HashMap::with_capacity(sheet.styles.len()),
            defaults: [None; 4],
        };
        for (i, s) in sheet.styles.iter().enumerate() {
            ix.by_id.entry(s.id.clone()).or_insert(i);
            ix.by_name.entry(s.name.to_ascii_lowercase()).or_insert(i);
            if s.is_default {
                ix.defaults[kind_slot(s.kind)].get_or_insert(i);
            }
        }
        ix
    }
}

/// The ids of a numbering part, and where each abstractNum's `numStyleLink` leads.
pub(crate) struct NumberingIndex {
    /// The first `w:num` with each id.
    pub nums: HashMap<u32, usize>,
    /// The first `w:abstractNum` with each id.
    pub abstracts: HashMap<u32, usize>,
    /// For each abstractNum (by position), the abstractNum that defines its levels: the
    /// end of its `numStyleLink` chain.
    pub resolved: Vec<usize>,
    /// (num position, ilvl) -> the num's first `w:lvlOverride` for that level.
    pub overrides: HashMap<(usize, u8), usize>,
    /// (abstractNum position, ilvl) -> the abstractNum's first `w:lvl` for that level.
    pub levels: HashMap<(usize, u8), usize>,
}

impl NumberingIndex {
    fn new(n: &Numbering) -> Self {
        let mut nums = HashMap::with_capacity(n.nums.len());
        let mut overrides = HashMap::new();
        for (i, num) in n.nums.iter().enumerate() {
            nums.entry(num.id).or_insert(i);
            for (j, o) in num.overrides.iter().enumerate() {
                overrides.entry((i, o.ilvl)).or_insert(j);
            }
        }
        let mut abstracts = HashMap::with_capacity(n.abstracts.len());
        let mut levels = HashMap::new();
        // styleLink -> (the first abstractNum with it, the first later one with it whose
        // id differs from the first's).
        let mut links: HashMap<&str, (usize, Option<usize>)> = HashMap::new();
        for (i, a) in n.abstracts.iter().enumerate() {
            abstracts.entry(a.id).or_insert(i);
            for (j, l) in a.levels.iter().enumerate() {
                levels.entry((i, l.ilvl)).or_insert(j);
            }
            if let Some(link) = a.style_link.as_deref() {
                match links.entry(link) {
                    MapEntry::Vacant(v) => {
                        v.insert((i, None));
                    }
                    MapEntry::Occupied(mut o) => {
                        let (first, other) = o.get_mut();
                        if other.is_none() && n.abstracts[*first].id != a.id {
                            *other = Some(i);
                        }
                    }
                }
            }
        }
        // The first abstractNum, other than `cur`, whose styleLink `cur` names.
        let next = |cur: &crate::numbering::AbstractNum| {
            let &(first, other) = links.get(cur.num_style_link.as_deref()?)?;
            if n.abstracts[first].id != cur.id {
                Some(first)
            } else {
                other
            }
        };
        let resolved = (0..n.abstracts.len())
            .map(|i| n.follow_style_links(i, next))
            .collect();
        NumberingIndex {
            nums,
            abstracts,
            resolved,
            overrides,
            levels,
        }
    }
}

struct Entry<T, I> {
    target: Weak<T>,
    index: Rc<I>,
}

struct Cache<T, I>(Vec<Entry<T, I>>);

impl<T, I> Cache<T, I> {
    fn get(&self, value: &T) -> Option<Rc<I>> {
        self.0
            .iter()
            .rev()
            .find(|e| std::ptr::eq(e.target.as_ptr(), value) && e.target.strong_count() > 0)
            .map(|e| Rc::clone(&e.index))
    }

    fn ensure(&mut self, value: &Arc<T>, build: impl FnOnce(&T) -> I) {
        if self.get(value).is_some() {
            return;
        }
        self.0.retain(|e| e.target.strong_count() > 0);
        if self.0.len() >= KEEP {
            self.0.remove(0);
        }
        let index = Rc::new(build(value));
        self.0.push(Entry {
            target: Arc::downgrade(value),
            index,
        });
    }
}

thread_local! {
    static STYLES: RefCell<Cache<StyleSheet, StyleIndex>> = const { RefCell::new(Cache(Vec::new())) };
    static NUMBERING: RefCell<Cache<Numbering, NumberingIndex>> =
        const { RefCell::new(Cache(Vec::new())) };
}

/// The index of `sheet`, if one was built on this thread.
pub(crate) fn styles(sheet: &StyleSheet) -> Option<Rc<StyleIndex>> {
    STYLES
        .try_with(|c| c.try_borrow().ok()?.get(sheet))
        .ok()
        .flatten()
}

/// The index of `numbering`, if one was built on this thread.
pub(crate) fn numbering(numbering: &Numbering) -> Option<Rc<NumberingIndex>> {
    NUMBERING
        .try_with(|c| c.try_borrow().ok()?.get(numbering))
        .ok()
        .flatten()
}

/// Index `sheet` on this thread (once).
pub(crate) fn index_styles(sheet: &Arc<StyleSheet>) {
    let _ = STYLES.try_with(|c| {
        if let Ok(mut c) = c.try_borrow_mut() {
            c.ensure(sheet, StyleIndex::new);
        }
    });
}

/// Index `numbering` on this thread (once).
pub(crate) fn index_numbering(numbering: &Arc<Numbering>) {
    let _ = NUMBERING.try_with(|c| {
        if let Ok(mut c) = c.try_borrow_mut() {
            c.ensure(numbering, NumberingIndex::new);
        }
    });
}

/// Where `item` is in `items`, when it is one of them (found by address).
pub(crate) fn position_in<T>(items: &[T], item: &T) -> Option<usize> {
    let size = std::mem::size_of::<T>();
    if size == 0 {
        return None;
    }
    let offset = (item as *const T)
        .addr()
        .checked_sub(items.as_ptr().addr())?;
    let i = offset / size;
    (offset % size == 0 && i < items.len()).then_some(i)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::Style;

    /// A small xorshift generator: the same cases every run.
    struct Rng(u64);

    impl Rng {
        fn below(&mut self, n: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 % n
        }

        fn name(&mut self) -> Option<String> {
            ["A", "b", "B", "C", "d"]
                .get(self.below(7) as usize)
                .map(|s| (*s).to_owned())
        }
    }

    /// A numbering with duplicate ids, link cycles, dangling links, levels and
    /// overrides for repeated and out-of-range levels.
    fn tangled_numbering(rng: &mut Rng) -> Numbering {
        let mut n = Numbering::default();
        crate::template::add_numbered_list(&mut n);
        let template = n.abstracts[0].levels[0].clone();
        let level = |ilvl: u8, start: u32| crate::numbering::Level {
            ilvl,
            start: Some(start),
            ..template.clone()
        };
        let mut n = Numbering::default();
        for i in 0..30 {
            let mut a = crate::numbering::AbstractNum {
                id: rng.below(20) as u32,
                nsid: None,
                multi_level_type: None,
                tmpl: None,
                name: None,
                style_link: rng.name(),
                num_style_link: rng.name(),
                levels: Vec::new(),
                extra: Vec::new(),
            };
            for _ in 0..rng.below(4) {
                a.levels.push(level(rng.below(12) as u8, i));
            }
            n.abstracts.push(a);
        }
        for i in 0..40 {
            let mut num = crate::numbering::Num {
                id: rng.below(30) as u32,
                abstract_id: rng.below(24) as u32,
                overrides: Vec::new(),
                extra: Vec::new(),
            };
            for _ in 0..rng.below(4) {
                num.overrides.push(crate::numbering::LevelOverride {
                    ilvl: rng.below(12) as u8,
                    start_override: (rng.below(2) == 0).then_some(100 + i),
                    level: (rng.below(2) == 0).then(|| level(rng.below(12) as u8, 200 + i)),
                });
            }
            n.nums.push(num);
        }
        n
    }

    fn at<T>(items: &[T], item: Option<&T>) -> Option<usize> {
        item.map(|x| items.iter().position(|y| std::ptr::eq(x, y)).unwrap())
    }

    #[test]
    fn indexed_numbering_lookups_answer_as_the_linear_ones_do() {
        let mut rng = Rng(0x2545_F491_4F6C_DD1D);
        for _ in 0..300 {
            let indexed = Arc::new(tangled_numbering(&mut rng));
            index_numbering(&indexed);
            assert!(numbering(&indexed).is_some());
            let linear = (*indexed).clone();
            assert!(numbering(&linear).is_none());
            let (a, b) = (&*indexed, &linear);
            for id in 0..32 {
                assert_eq!(at(&a.nums, a.num(id)), at(&b.nums, b.num(id)));
                assert_eq!(
                    at(&a.abstracts, a.abstract_num(id)),
                    at(&b.abstracts, b.abstract_num(id))
                );
                assert_eq!(
                    at(&a.abstracts, a.resolve_abstract(id)),
                    at(&b.abstracts, b.resolve_abstract(id)),
                    "{:?}",
                    b.abstracts
                );
                for ilvl in 0..13 {
                    assert_eq!(a.level(id, ilvl), b.level(id, ilvl));
                }
            }
            // Labels, counters and all.
            let mut ca = crate::numbering::ListCounters::new();
            let mut cb = crate::numbering::ListCounters::new();
            for _ in 0..60 {
                let (id, ilvl) = (rng.below(32) as u32, rng.below(11) as u8);
                assert_eq!(
                    ca.next_label(a, id, ilvl),
                    cb.next_label(b, id, ilvl),
                    "num {id} level {ilvl}"
                );
            }
        }
    }

    #[test]
    fn indexed_style_lookups_answer_as_the_linear_ones_do() {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let kinds = [
            StyleKind::Paragraph,
            StyleKind::Character,
            StyleKind::Table,
            StyleKind::Numbering,
        ];
        let ids = ["A", "b", "B", "C", "d", "missing"];
        for _ in 0..300 {
            let mut sheet = StyleSheet::default();
            for _ in 0..12 {
                let id = rng.name().unwrap_or_default();
                let name = rng.name().unwrap_or_else(|| "Normal".into());
                let mut s = Style::new(&id, &name, kinds[rng.below(4) as usize]);
                s.is_default = rng.below(3) == 0;
                s.based_on = rng.name();
                sheet.styles.push(s);
            }
            let indexed = Arc::new(sheet);
            index_styles(&indexed);
            assert!(styles(&indexed).is_some());
            let linear = (*indexed).clone();
            assert!(styles(&linear).is_none());
            let (a, b) = (&*indexed, &linear);
            for id in ids {
                assert_eq!(at(&a.styles, a.get(id)), at(&b.styles, b.get(id)));
                assert_eq!(at(&a.styles, a.by_name(id)), at(&b.styles, b.by_name(id)));
                let chain = |s: &StyleSheet| -> Vec<usize> {
                    s.chain(id)
                        .into_iter()
                        .map(|x| at(&s.styles, Some(x)).unwrap())
                        .collect()
                };
                assert_eq!(chain(a), chain(b));
            }
            assert_eq!(
                at(&a.styles, a.by_name("NORMAL")),
                at(&b.styles, b.by_name("NORMAL"))
            );
            for kind in kinds {
                assert_eq!(
                    at(&a.styles, a.default_of(kind)),
                    at(&b.styles, b.default_of(kind))
                );
            }
        }
    }

    #[test]
    fn positions_are_found_by_address() {
        let v = vec![1u64, 2, 3];
        assert_eq!(position_in(&v, &v[2]), Some(2));
        let other = 2u64;
        assert_eq!(position_in(&v, &other), None);
        let empty: Vec<u64> = Vec::new();
        assert_eq!(position_in(&empty, &v[0]), None);
    }

    #[test]
    fn an_index_follows_its_arc_and_never_a_changed_value() {
        let mut sheet = StyleSheet::default();
        sheet
            .styles
            .push(Style::new("A", "alpha", StyleKind::Paragraph));
        let mut arc = Arc::new(sheet);
        assert!(styles(&arc).is_none(), "not indexed yet");
        index_styles(&arc);
        assert_eq!(styles(&arc).unwrap().by_id.get("A"), Some(&0));
        // A clone of the value (another address) has no index.
        let copy = (*arc).clone();
        assert!(styles(&copy).is_none());
        // Changing the value moves it out of the indexed allocation (the cache's `Weak`
        // sees to that), so the old index never answers for the new value.
        Arc::make_mut(&mut arc)
            .styles
            .push(Style::new("B", "beta", StyleKind::Paragraph));
        assert!(styles(&arc).is_none());
        assert_eq!(arc.get("B").map(|s| s.name.as_str()), Some("beta"));
        index_styles(&arc);
        assert_eq!(styles(&arc).unwrap().by_id.get("B"), Some(&1));
        // A dropped value's entry is dead and goes at the next insert.
        drop(arc);
        let other = Arc::new(StyleSheet::default());
        index_styles(&other);
        STYLES.with(|c| {
            assert!(c.borrow().0.iter().all(|e| e.target.strong_count() > 0));
        });
    }

    #[test]
    fn the_cache_keeps_a_few_entries() {
        let sheets: Vec<_> = (0..KEEP + 3)
            .map(|_| Arc::new(StyleSheet::default()))
            .collect();
        for s in &sheets {
            index_styles(s);
        }
        STYLES.with(|c| assert!(c.borrow().0.len() <= KEEP));
        // The newest are kept, the oldest went first.
        assert!(styles(sheets.last().unwrap()).is_some());
        assert!(styles(&sheets[0]).is_none());
    }
}
