//! Bulleted and numbered lists (research/editing-behaviours.md §6).

use std::sync::Arc;

use aw_model::template::{add_bullet_list, add_numbered_list};
use aw_model::{
    BlockPath, FontSpec, LevelOverride, ListCounters, Num, NumFmt, NumRef, Numbering, StoryId,
};

use crate::core::RepeatCmd;
use crate::{Editor, ListKind};

/// What an AutoFormat list trigger asks for (§6.2).
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ListTrigger {
    /// Level-0 bullet text and its font (`None` = the paragraph's font).
    Bullet { text: String, font: Option<String> },
    /// Level-0 number format, `lvlText` and start value.
    Number {
        fmt: NumFmt,
        text: String,
        start: u32,
    },
}

/// The kind of a numbering level.
pub(crate) fn kind_of(numbering: &Numbering, n: NumRef) -> Option<ListKind> {
    let lvl = numbering.level(n.num_id, n.ilvl)?;
    Some(if lvl.num_fmt == NumFmt::Bullet {
        ListKind::Bullet
    } else {
        ListKind::Numbered
    })
}

/// Does level 0 of `num_id` look like Word's default list of `kind`?
fn is_default_format(numbering: &Numbering, num_id: u32, kind: ListKind) -> bool {
    let Some(l) = numbering.level(num_id, 0) else {
        return false;
    };
    match kind {
        ListKind::Bullet => l.num_fmt == NumFmt::Bullet && l.text == "\u{F0B7}",
        ListKind::Numbered => l.num_fmt == NumFmt::Decimal && l.text == "%1.",
    }
}

/// Does level 0 of `num_id` match an AutoFormat trigger's format?
fn matches_trigger(numbering: &Numbering, num_id: u32, t: &ListTrigger) -> bool {
    let Some(l) = numbering.level(num_id, 0) else {
        return false;
    };
    match t {
        ListTrigger::Bullet { text, font } => {
            let lf = l.run.fonts.as_ref().and_then(|f| f.ascii.clone());
            l.num_fmt == NumFmt::Bullet && l.text == *text && lf == *font
        }
        ListTrigger::Number { fmt, text, .. } => l.num_fmt == *fmt && l.text == *text,
    }
}

impl Editor {
    /// Effective numbering of a paragraph (direct or from its style) when it is a list
    /// item with a defined level.
    pub(crate) fn list_numbering(&self, story: StoryId, path: &BlockPath) -> Option<NumRef> {
        let p = self.doc.paragraph(story, path)?;
        let ts = self.table_style_at(story, path);
        let n = self.doc.resolve_para(&p.props, ts.as_deref()).numbering?;
        self.doc.numbering.level(n.num_id, n.ilvl)?;
        Some(n)
    }

    /// Is the paragraph numbered by its style (no direct `numPr`)?
    fn style_numbering(&self, story: StoryId, path: &BlockPath) -> Option<NumRef> {
        let p = self.doc.paragraph(story, path)?;
        let ts = self.table_style_at(story, path);
        let mut probe = p.props.clone();
        probe.numbering = None;
        self.doc.resolve_para(&probe, ts.as_deref()).numbering
    }

    /// Remove the numbering of a paragraph (`numId 0` when its style numbers it).
    fn clear_numbering(&mut self, story: StoryId, path: &BlockPath) {
        let from_style = self.style_numbering(story, path).is_some();
        if let Some(p) = self.para_mut(story, path) {
            p.props.numbering = from_style.then_some(NumRef { num_id: 0, ilvl: 0 });
        }
    }

    fn list_paragraph_id(&mut self) -> String {
        self.doc.ensure_builtin_style("List Paragraph")
    }

    /// Is `style` absent or the default paragraph style?
    fn is_normal(&self, style: &Option<String>) -> bool {
        match style {
            None => true,
            Some(s) => self.doc.styles.normal_id() == Some(s.as_str()),
        }
    }

    /// Make a paragraph an item of `num_id` at `ilvl` the way the list buttons do.
    fn make_item(&mut self, story: StoryId, path: &BlockPath, num_id: u32, ilvl: u8) {
        let lp = self.list_paragraph_id();
        let normal = self
            .doc
            .paragraph(story, path)
            .is_some_and(|p| self.is_normal(&p.props.style));
        if let Some(p) = self.para_mut(story, path) {
            p.props.numbering = Some(NumRef {
                num_id,
                ilvl: ilvl.min(8),
            });
            if normal {
                p.props.style = Some(lp);
            }
            p.props.ind_left = None;
            p.props.ind_hanging = None;
            p.props.ind_first_line = None;
        }
    }

    /// Enter on an empty item / removing a list (§6.4): no numbering, List Paragraph
    /// back to Normal, no direct indent.
    pub(crate) fn end_list_at(&mut self, story: StoryId, path: &BlockPath) {
        self.clear_numbering(story, path);
        let is_lp = self
            .doc
            .paragraph(story, path)
            .and_then(|p| p.props.style.clone())
            .is_some_and(|s| self.is_style_named(&s, &["list paragraph"]));
        if let Some(p) = self.para_mut(story, path) {
            if is_lp {
                p.props.style = None;
            }
            p.props.ind_left = None;
            p.props.ind_hanging = None;
            p.props.ind_first_line = None;
        }
    }

    /// First Backspace at the start of an item (§6.5): the number goes, the text stays
    /// at the level's indent.
    pub(crate) fn remove_number_at(&mut self, story: StoryId, path: &BlockPath) {
        let Some(n) = self.list_numbering(story, path) else {
            return;
        };
        let left = self
            .doc
            .numbering
            .level(n.num_id, n.ilvl)
            .and_then(|l| l.para.ind_left)
            .unwrap_or(720 * (n.ilvl as i32 + 1));
        self.clear_numbering(story, path);
        if let Some(p) = self.para_mut(story, path) {
            p.props.ind_left = Some(left);
            p.props.ind_first_line = Some(0);
            p.props.ind_hanging = None;
        }
    }

    /// Change the level of list items by `delta` (Tab / Shift+Tab, Increase Indent).
    pub(crate) fn shift_levels(&mut self, story: StoryId, paths: &[BlockPath], delta: i32) {
        for path in paths {
            let Some(n) = self.list_numbering(story, path) else {
                continue;
            };
            let ilvl = (n.ilvl as i32 + delta).clamp(0, 8) as u8;
            if ilvl != n.ilvl
                && let Some(p) = self.para_mut(story, path)
            {
                p.props.numbering = Some(NumRef {
                    num_id: n.num_id,
                    ilvl,
                });
            }
        }
    }

    /// The nearest list item before `path` in the story.
    fn previous_item(&self, story: StoryId, path: &BlockPath) -> Option<(BlockPath, NumRef)> {
        let st = self.story_of(story);
        let mut cur = path.clone();
        while let Some(prev) = st.prev_paragraph(&cur) {
            if let Some(n) = self.list_numbering(story, &prev) {
                return Some((prev, n));
            }
            cur = prev;
        }
        None
    }

    pub(crate) fn toggle_list_impl(&mut self, kind: ListKind) {
        self.sanitize_selection();
        let story = self.sel.focus.story;
        let paras = self.selected_paragraphs();
        if paras.is_empty() {
            return;
        }
        let all_kind = paras.iter().all(|p| {
            self.list_numbering(story, p)
                .and_then(|n| kind_of(&self.doc.numbering, n))
                == Some(kind)
        });
        let label = match kind {
            ListKind::Bullet => "Bullets",
            ListKind::Numbered => "Numbering",
        };
        self.repeatable(label, RepeatCmd::List(kind), |ed| {
            if all_kind {
                for p in &paras {
                    ed.end_list_at(story, p);
                }
                return;
            }
            // Continue the previous list of the same default format (§6.6).
            let reuse = ed
                .previous_item(story, &paras[0])
                .filter(|(_, n)| {
                    kind_of(&ed.doc.numbering, *n) == Some(kind)
                        && is_default_format(&ed.doc.numbering, n.num_id, kind)
                })
                .map(|(_, n)| n.num_id);
            let num_id = reuse.unwrap_or_else(|| {
                let numbering = Arc::make_mut(&mut ed.doc.numbering);
                match kind {
                    ListKind::Bullet => add_bullet_list(numbering),
                    ListKind::Numbered => add_numbered_list(numbering),
                }
            });
            for p in &paras {
                let ilvl = ed.list_numbering(story, p).map_or(0, |n| n.ilvl);
                ed.make_item(story, p, num_id, ilvl);
            }
        });
    }

    pub(crate) fn set_list_level_impl(&mut self, ilvl: u8) {
        self.sanitize_selection();
        let story = self.sel.focus.story;
        let ilvl = ilvl.min(8);
        let paras = self.selected_paragraphs();
        self.repeatable("List Level", RepeatCmd::ListLevel(ilvl), |ed| {
            for path in &paras {
                if let Some(n) = ed.list_numbering(story, path)
                    && let Some(p) = ed.para_mut(story, path)
                {
                    p.props.numbering = Some(NumRef {
                        num_id: n.num_id,
                        ilvl,
                    });
                }
            }
        });
    }

    /// Point this item and every later item of its list at `num_id`.
    fn renumber_from(&mut self, story: StoryId, path: &BlockPath, old: u32, num_id: u32) {
        let paths: Vec<BlockPath> = self
            .story_of(story)
            .paragraph_paths()
            .into_iter()
            .filter(|p| p >= path)
            .collect();
        for p in paths {
            if let Some(n) = self.list_numbering(story, &p)
                && n.num_id == old
                && let Some(para) = self.para_mut(story, &p)
            {
                para.props.numbering = Some(NumRef {
                    num_id,
                    ilvl: n.ilvl,
                });
            }
        }
    }

    pub(crate) fn restart_numbering_impl(&mut self, restart: bool) {
        self.sanitize_selection();
        let pos = self.sel.focus.clone();
        let story = pos.story;
        let Some(n) = self.list_numbering(story, &pos.path) else {
            return;
        };
        let label = if restart {
            "Restart Numbering"
        } else {
            "Continue Numbering"
        };
        self.command(label, |ed| {
            if restart {
                let Some(abs) = ed.doc.numbering.num(n.num_id).map(|x| x.abstract_id) else {
                    return;
                };
                let start = ed
                    .doc
                    .numbering
                    .level(n.num_id, n.ilvl)
                    .and_then(|l| l.start)
                    .unwrap_or(1);
                let numbering = Arc::make_mut(&mut ed.doc.numbering);
                let id = numbering.next_num_id();
                numbering.nums.push(Num {
                    id,
                    abstract_id: abs,
                    overrides: vec![LevelOverride {
                        ilvl: n.ilvl,
                        start_override: Some(start),
                        level: None,
                    }],
                    extra: Vec::new(),
                });
                ed.renumber_from(story, &pos.path, n.num_id, id);
            } else {
                let kind = kind_of(&ed.doc.numbering, n);
                let mut cur = pos.path.clone();
                let mut target = None;
                while let Some((prev, pn)) = ed.previous_item(story, &cur) {
                    if pn.num_id != n.num_id && kind_of(&ed.doc.numbering, pn) == kind {
                        target = Some(pn.num_id);
                        break;
                    }
                    cur = prev;
                }
                if let Some(t) = target {
                    ed.renumber_from(story, &pos.path, n.num_id, t);
                }
            }
        });
    }

    pub(crate) fn current_numbering_impl(&self) -> Option<NumRef> {
        let pos = self.clamp_pos(&self.sel.focus);
        self.list_numbering(pos.story, &pos.path)
    }

    /// The counter value level 0 of `num_id`'s list reached at `upto` (inclusive).
    fn list_value_at(&self, story: StoryId, upto: &BlockPath, num_id: u32) -> Option<u32> {
        let st = self.story_of(story);
        let mut counters = ListCounters::new();
        for p in st.paragraph_paths() {
            if p > *upto {
                break;
            }
            if let Some(n) = self.list_numbering(story, &p) {
                counters.next_label(&self.doc.numbering, n.num_id, n.ilvl);
            }
        }
        let abs = self.doc.numbering.abstract_for_num(num_id)?.id;
        counters.counters.get(&abs).and_then(|c| c[0])
    }

    /// Apply an AutoFormat list trigger to a paragraph (its trigger text already gone).
    pub(crate) fn apply_autoformat_list(
        &mut self,
        story: StoryId,
        path: &BlockPath,
        t: &ListTrigger,
    ) {
        // Reuse the previous non-empty paragraph's list when the format matches and the
        // typed value continues it.
        let st = self.story_of(story);
        let mut prev = st.prev_paragraph(path);
        while let Some(p) = prev.clone() {
            if st.paragraph(&p).is_some_and(|q| !q.is_empty()) {
                break;
            }
            prev = st.prev_paragraph(&p);
        }
        let reuse = prev.and_then(|p| {
            let n = self.list_numbering(story, &p)?;
            if !matches_trigger(&self.doc.numbering, n.num_id, t) {
                return None;
            }
            match t {
                ListTrigger::Bullet { .. } => Some(n.num_id),
                ListTrigger::Number { start, .. } => {
                    let v = self.list_value_at(story, &p, n.num_id)?;
                    (v + 1 == *start).then_some(n.num_id)
                }
            }
        });
        let num_id = match reuse {
            Some(id) => id,
            None => {
                let numbering = Arc::make_mut(&mut self.doc.numbering);
                let id = match t {
                    ListTrigger::Bullet { .. } => add_bullet_list(numbering),
                    ListTrigger::Number { .. } => add_numbered_list(numbering),
                };
                let abs = numbering.num(id).map(|n| n.abstract_id);
                if let Some(a) = numbering.abstracts.iter_mut().find(|a| Some(a.id) == abs)
                    && let Some(l0) = a.levels.iter_mut().find(|l| l.ilvl == 0)
                {
                    match t {
                        ListTrigger::Bullet { text, font } => {
                            l0.text = text.clone();
                            l0.run.fonts = font.as_ref().map(|f| FontSpec {
                                ascii: Some(f.clone()),
                                h_ansi: Some(f.clone()),
                                hint: Some("default".into()),
                                ..FontSpec::default()
                            });
                        }
                        ListTrigger::Number { fmt, text, start } => {
                            l0.num_fmt = fmt.clone();
                            l0.text = text.clone();
                            l0.start = Some(*start);
                        }
                    }
                }
                id
            }
        };
        self.make_item(story, path, num_id, 0);
    }
}
