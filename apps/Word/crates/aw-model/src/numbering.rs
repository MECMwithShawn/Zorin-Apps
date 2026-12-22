//! Lists (`word/numbering.xml`) and list-label computation.

use crate::opaque::OpaqueXml;
use crate::props::{Justify, ParaProps, RunProps};

/// ST_NumberFormat (the values we render; others kept as `Other`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum NumFmt {
    Decimal,
    DecimalZero,
    UpperRoman,
    LowerRoman,
    UpperLetter,
    LowerLetter,
    Ordinal,
    CardinalText,
    OrdinalText,
    Bullet,
    None,
    Other(String),
}

impl NumFmt {
    pub fn from_ooxml(s: &str) -> Self {
        match s {
            "decimal" => Self::Decimal,
            "decimalZero" => Self::DecimalZero,
            "upperRoman" => Self::UpperRoman,
            "lowerRoman" => Self::LowerRoman,
            "upperLetter" => Self::UpperLetter,
            "lowerLetter" => Self::LowerLetter,
            "ordinal" => Self::Ordinal,
            "cardinalText" => Self::CardinalText,
            "ordinalText" => Self::OrdinalText,
            "bullet" => Self::Bullet,
            "none" => Self::None,
            other => Self::Other(other.to_owned()),
        }
    }

    pub fn as_ooxml(&self) -> &str {
        match self {
            Self::Decimal => "decimal",
            Self::DecimalZero => "decimalZero",
            Self::UpperRoman => "upperRoman",
            Self::LowerRoman => "lowerRoman",
            Self::UpperLetter => "upperLetter",
            Self::LowerLetter => "lowerLetter",
            Self::Ordinal => "ordinal",
            Self::CardinalText => "cardinalText",
            Self::OrdinalText => "ordinalText",
            Self::Bullet => "bullet",
            Self::None => "none",
            Self::Other(s) => s,
        }
    }
}

/// `w:suff`: what follows the label.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum LevelSuffix {
    #[default]
    Tab,
    Space,
    Nothing,
}

/// One `w:lvl`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Level {
    pub ilvl: u8,
    pub start: Option<u32>,
    pub num_fmt: NumFmt,
    /// `w:lvlRestart`: restart after this (1-based) level; `Some(0)` = never restart.
    pub restart: Option<u8>,
    /// `w:pStyle` linked to this level.
    pub p_style: Option<String>,
    /// `w:isLgl`: legal numbering (all levels decimal).
    pub is_legal: bool,
    pub suffix: LevelSuffix,
    /// `w:lvlText`, e.g. "%1." or "\u{F0B7}".
    pub text: String,
    /// `w:lvlPicBulletId`.
    pub pic_bullet_id: Option<u32>,
    pub jc: Justify,
    /// Level indents and tabs (`w:pPr`); these beat paragraph-style indents.
    pub para: ParaProps,
    /// Label formatting (`w:rPr`), e.g. Symbol font for bullets.
    pub run: RunProps,
    pub extra: Vec<OpaqueXml>,
}

/// One `w:abstractNum`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct AbstractNum {
    pub id: u32,
    pub nsid: Option<String>,
    /// "hybridMultilevel" / "multilevel" / "singleLevel".
    pub multi_level_type: Option<String>,
    pub tmpl: Option<String>,
    pub name: Option<String>,
    pub style_link: Option<String>,
    pub num_style_link: Option<String>,
    pub levels: Vec<Level>,
    pub extra: Vec<OpaqueXml>,
}

impl AbstractNum {
    pub fn level(&self, ilvl: u8) -> Option<&Level> {
        self.levels.iter().find(|l| l.ilvl == ilvl)
    }
}

/// `w:lvlOverride`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct LevelOverride {
    pub ilvl: u8,
    pub start_override: Option<u32>,
    pub level: Option<Level>,
}

/// One `w:num` (what paragraphs reference through `w:numId`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Num {
    pub id: u32,
    pub abstract_id: u32,
    pub overrides: Vec<LevelOverride>,
    pub extra: Vec<OpaqueXml>,
}

/// The whole `numbering.xml`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct Numbering {
    pub abstracts: Vec<AbstractNum>,
    pub nums: Vec<Num>,
    /// `w:numPicBullet` and other unknown children, verbatim.
    pub extra: Vec<OpaqueXml>,
}

/// Most `numStyleLink` hops [`Numbering::resolve_abstract`] follows. Word links an
/// abstractNum to a list style's definition in one hop; longer chains only come from
/// damaged or crafted files.
const MAX_STYLE_LINK_HOPS: usize = 8;

// The lookups below use the numbering's index when property resolution has built one on
// this thread (see `crate::lookup`), and search linearly otherwise, with the same results.
impl Numbering {
    pub fn num(&self, num_id: u32) -> Option<&Num> {
        match crate::lookup::numbering(self) {
            Some(ix) => self.nums.get(*ix.nums.get(&num_id)?),
            None => self.nums.iter().find(|n| n.id == num_id),
        }
    }

    pub fn abstract_num(&self, id: u32) -> Option<&AbstractNum> {
        match crate::lookup::numbering(self) {
            Some(ix) => self.abstracts.get(*ix.abstracts.get(&id)?),
            None => self.abstracts.iter().find(|a| a.id == id),
        }
    }

    /// The effective level definition for (num, ilvl), honouring `lvlOverride/lvl` and
    /// following an abstractNum's `numStyleLink` to the definition that carries the levels.
    pub fn level(&self, num_id: u32, ilvl: u8) -> Option<&Level> {
        let num = self.num(num_id)?;
        if let Some(l) = self.override_of(num, ilvl).and_then(|o| o.level.as_ref()) {
            return Some(l);
        }
        self.level_of(self.resolve_abstract(num.abstract_id)?, ilvl)
            // A linked definition without this level: use the num's own abstractNum.
            .or_else(|| self.level_of(self.abstract_num(num.abstract_id)?, ilvl))
    }

    /// The first `w:lvlOverride` of `num` (one of this numbering's nums) for `ilvl`.
    pub(crate) fn override_of<'a>(&'a self, num: &'a Num, ilvl: u8) -> Option<&'a LevelOverride> {
        if let Some(ix) = crate::lookup::numbering(self)
            && let Some(i) = crate::lookup::position_in(&self.nums, num)
        {
            return num.overrides.get(*ix.overrides.get(&(i, ilvl))?);
        }
        num.overrides.iter().find(|o| o.ilvl == ilvl)
    }

    /// [`AbstractNum::level`] for one of this numbering's abstractNums.
    pub(crate) fn level_of<'a>(&'a self, abs: &'a AbstractNum, ilvl: u8) -> Option<&'a Level> {
        if let Some(ix) = crate::lookup::numbering(self)
            && let Some(i) = crate::lookup::position_in(&self.abstracts, abs)
        {
            return abs.levels.get(*ix.levels.get(&(i, ilvl))?);
        }
        abs.level(ilvl)
    }

    /// The abstractNum that defines the levels for `abstract_id`: an abstractNum with
    /// `w:numStyleLink="X"` defers to the abstractNum with `w:styleLink="X"` (the list
    /// style's definition is authoritative, even when the linking abstractNum repeats
    /// levels). Chains are followed for up to 8 hops; cycles, dangling links and longer
    /// chains resolve to the last abstractNum reached.
    pub fn resolve_abstract(&self, abstract_id: u32) -> Option<&AbstractNum> {
        if let Some(ix) = crate::lookup::numbering(self) {
            let start = *ix.abstracts.get(&abstract_id)?;
            return self.abstracts.get(*ix.resolved.get(start)?);
        }
        let start = self.abstracts.iter().position(|a| a.id == abstract_id)?;
        let end = self.follow_style_links(start, |cur| {
            let link = cur.num_style_link.as_deref()?;
            self.abstracts
                .iter()
                .position(|a| a.id != cur.id && a.style_link.as_deref() == Some(link))
        });
        self.abstracts.get(end)
    }

    /// The `numStyleLink` chain from the abstractNum at `start`, as positions: `next`
    /// gives the first abstractNum, other than the one passed, whose `w:styleLink` that
    /// one's `w:numStyleLink` names. Returns where the chain ends (see
    /// [`Numbering::resolve_abstract`]).
    pub(crate) fn follow_style_links(
        &self,
        start: usize,
        next: impl Fn(&AbstractNum) -> Option<usize>,
    ) -> usize {
        let mut cur = start;
        let mut visited = vec![self.abstracts[start].id];
        for _ in 0..MAX_STYLE_LINK_HOPS {
            let a = &self.abstracts[cur];
            if a.num_style_link.is_none() {
                break;
            }
            match next(a) {
                Some(p) if !visited.contains(&self.abstracts[p].id) => {
                    visited.push(self.abstracts[p].id);
                    cur = p;
                }
                _ => break,
            }
        }
        cur
    }

    /// The abstractNum whose counters a num shares (after `numStyleLink` resolution).
    pub fn abstract_for_num(&self, num_id: u32) -> Option<&AbstractNum> {
        self.resolve_abstract(self.num(num_id)?.abstract_id)
    }

    /// Next free `w:abstractNumId`.
    ///
    /// Normally one more than the largest id in use; when a file uses ids up to
    /// `u32::MAX`, the smallest unused id is returned instead (never a duplicate, never
    /// an overflow).
    pub fn next_abstract_id(&self) -> u32 {
        next_free_id(self.abstracts.iter().map(|a| a.id), 0)
    }

    /// Next free `w:numId` (at least 1, because 0 means "no numbering"; same overflow
    /// rule as [`Numbering::next_abstract_id`]).
    pub fn next_num_id(&self) -> u32 {
        next_free_id(self.nums.iter().map(|n| n.id), 1)
    }
}

/// `max + 1` of `ids` (or `min` when empty); the smallest free id `>= min` when that
/// would overflow.
fn next_free_id(ids: impl Iterator<Item = u32> + Clone, min: u32) -> u32 {
    match ids.clone().max() {
        None => min,
        Some(max) => match max.checked_add(1) {
            Some(next) => next.max(min),
            None => {
                let used: std::collections::HashSet<u32> = ids.collect();
                (min..=u32::MAX).find(|i| !used.contains(i)).unwrap_or(min)
            }
        },
    }
}

/// A computed list label for one paragraph.
#[derive(Clone, Debug, PartialEq)]
pub struct ListLabel {
    /// Text to draw, after %N substitution and bullet-code mapping is NOT applied
    /// (layout maps Symbol/Wingdings private-use characters to Unicode).
    pub text: String,
    /// Label run formatting from the level (merged over the paragraph mark's props by layout).
    pub run: RunProps,
    pub suffix: LevelSuffix,
    pub jc: Justify,
}

/// Walks paragraphs in document order and produces labels.
///
/// Word semantics (research/docx-format.md, editing-behaviours.md): counters are shared per
/// abstractNum; a num's `startOverride` restarts its level the first time that num is used;
/// deeper levels reset when a shallower level advances (subject to `lvlRestart`).
/// Implemented in `resolve.rs` companion code (see `ListCounters::next_label`).
///
/// Use one `ListCounters` per story (body, each header/footer, each note), walking its
/// paragraphs in document order, including paragraphs inside tables.
#[derive(Clone, Debug, Default)]
pub struct ListCounters {
    /// abstractNumId -> current counter per level (index = ilvl, 9 levels).
    pub counters: std::collections::HashMap<u32, [Option<u32>; 9]>,
    /// nums whose startOverride has already been applied.
    pub started_nums: std::collections::HashSet<u32>,
}

impl ListCounters {
    pub fn new() -> Self {
        Self::default()
    }

    /// Advance the counter for a paragraph numbered (num_id, ilvl) and return its label.
    /// Returns `None` when num_id is 0 or undefined, or ilvl is not 0..=8.
    ///
    /// `%1`..`%9` in `w:lvlText` become each referenced level's current value in that
    /// level's own `numFmt` (all decimal when the paragraph's level has `w:isLgl`);
    /// bullet levels return `w:lvlText` verbatim. A level with `numFmt none` still counts.
    pub fn next_label(
        &mut self,
        numbering: &Numbering,
        num_id: u32,
        ilvl: u8,
    ) -> Option<ListLabel> {
        crate::resolve::next_list_label(self, numbering, num_id, ilvl)
    }
}
