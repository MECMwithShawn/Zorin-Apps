//! Styles (`word/styles.xml`).

use crate::opaque::OpaqueXml;
use crate::props::{CellProps, ParaProps, RowProps, RunProps, TableProps};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StyleKind {
    Paragraph,
    Character,
    Table,
    Numbering,
}

/// Table-style properties: base tblPr/trPr/tcPr plus conditional formats.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct TableStyleProps {
    pub table: TableProps,
    pub row: RowProps,
    pub cell: CellProps,
    /// `w:tblStylePr` blocks (firstRow, lastRow, band1Horz, ...), verbatim as read; they
    /// are written back unchanged.
    pub conditional: Vec<OpaqueXml>,
    /// The same `w:tblStylePr` blocks read into properties, which layout renders. A
    /// style read from a file has both; a built-in style added in memory has only these,
    /// and the writer writes them when `conditional` is empty.
    pub cond: Vec<TableCondFormat>,
}

impl TableStyleProps {
    /// The conditional format for `kind`, if the style has one.
    pub fn cond_format(&self, kind: TableCond) -> Option<&TableCondFormat> {
        self.cond.iter().find(|c| c.kind == kind)
    }
}

/// A conditional region of a table style (`w:tblStylePr w:type`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TableCond {
    #[default]
    WholeTable,
    Band1Vert,
    Band2Vert,
    Band1Horz,
    Band2Horz,
    FirstCol,
    LastCol,
    FirstRow,
    LastRow,
    NeCell,
    NwCell,
    SeCell,
    SwCell,
}

impl TableCond {
    /// Every region in the order Word layers them: the whole table, banded columns,
    /// banded rows, first/last column, header/total row, then the corner cells (later
    /// regions win where they set the same property).
    pub const ALL: [TableCond; 13] = [
        TableCond::WholeTable,
        TableCond::Band1Vert,
        TableCond::Band2Vert,
        TableCond::Band1Horz,
        TableCond::Band2Horz,
        TableCond::FirstCol,
        TableCond::LastCol,
        TableCond::FirstRow,
        TableCond::LastRow,
        TableCond::NeCell,
        TableCond::NwCell,
        TableCond::SeCell,
        TableCond::SwCell,
    ];

    /// The `w:type` value.
    pub fn xml_name(self) -> &'static str {
        match self {
            TableCond::WholeTable => "wholeTable",
            TableCond::Band1Vert => "band1Vert",
            TableCond::Band2Vert => "band2Vert",
            TableCond::Band1Horz => "band1Horz",
            TableCond::Band2Horz => "band2Horz",
            TableCond::FirstCol => "firstCol",
            TableCond::LastCol => "lastCol",
            TableCond::FirstRow => "firstRow",
            TableCond::LastRow => "lastRow",
            TableCond::NeCell => "neCell",
            TableCond::NwCell => "nwCell",
            TableCond::SeCell => "seCell",
            TableCond::SwCell => "swCell",
        }
    }

    /// The region a `w:type` value names.
    pub fn from_xml(v: &str) -> Option<Self> {
        TableCond::ALL.into_iter().find(|c| c.xml_name() == v)
    }

    fn bit(self) -> u16 {
        1 << (self as u16)
    }
}

/// The conditional regions one table cell is in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct CondSet(pub u16);

impl CondSet {
    pub fn contains(self, c: TableCond) -> bool {
        self.0 & c.bit() != 0
    }

    pub fn insert(&mut self, c: TableCond) {
        self.0 |= c.bit();
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// The regions in the order Word layers them ([`TableCond::ALL`]).
    pub fn iter(self) -> impl Iterator<Item = TableCond> {
        TableCond::ALL
            .into_iter()
            .filter(move |c| self.contains(*c))
    }
}

impl FromIterator<TableCond> for CondSet {
    fn from_iter<I: IntoIterator<Item = TableCond>>(iter: I) -> Self {
        let mut s = CondSet::default();
        for c in iter {
            s.insert(c);
        }
        s
    }
}

/// One `w:tblStylePr`: the formatting a region of the table gets.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct TableCondFormat {
    pub kind: TableCond,
    pub para: ParaProps,
    pub run: RunProps,
    pub table: TableProps,
    pub row: RowProps,
    /// Cell properties; its `borders` use the region's edges (`top` is the region's top
    /// edge, `inside_h` the edges between its rows, and so on).
    pub cell: CellProps,
}

/// One `w:style`.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Style {
    /// `w:styleId` — what content refers to. Localised Word writes localised ids, so
    /// identify built-ins by `name` (lower-cased, e.g. "heading 1"), never by id.
    pub id: String,
    /// `w:name`, e.g. "heading 1", "Normal", "Title".
    pub name: String,
    pub kind: StyleKind,
    pub based_on: Option<String>,
    /// `w:next`: style applied to the paragraph created by Enter at the end.
    pub next: Option<String>,
    /// `w:link`: linked paragraph/character style.
    pub link: Option<String>,
    /// `w:default="1"`: default style of its kind.
    pub is_default: bool,
    pub ui_priority: Option<u32>,
    pub q_format: bool,
    pub semi_hidden: bool,
    pub unhide_when_used: bool,
    pub hidden: bool,
    pub locked: bool,
    pub custom: bool,
    pub aliases: Option<String>,
    pub para: ParaProps,
    pub run: RunProps,
    pub table: Option<TableStyleProps>,
    /// Unknown children (w:rsid, w:personal, ...), verbatim.
    pub extra: Vec<OpaqueXml>,
}

impl Style {
    pub fn new(id: &str, name: &str, kind: StyleKind) -> Self {
        Self {
            id: id.to_owned(),
            name: name.to_owned(),
            kind,
            based_on: None,
            next: None,
            link: None,
            is_default: false,
            ui_priority: None,
            q_format: false,
            semi_hidden: false,
            unhide_when_used: false,
            hidden: false,
            locked: false,
            custom: false,
            aliases: None,
            para: ParaProps::default(),
            run: RunProps::default(),
            table: None,
            extra: Vec::new(),
        }
    }

    /// Name as shown in the UI: built-in names are capitalised the way Word shows them
    /// ("heading 1" -> "Heading 1", "toc 2" -> "TOC 2", "annotation text" ->
    /// "Comment Text"); other names get their first letter capitalised.
    pub fn display_name(&self) -> String {
        if let Some(ui) = crate::template::builtin_ui_name(&self.name) {
            return ui.to_owned();
        }
        let mut c = self.name.chars();
        match c.next() {
            Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
            None => self.id.clone(),
        }
    }
}

/// The whole `styles.xml`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct StyleSheet {
    /// `w:docDefaults/w:rPrDefault/w:rPr`.
    pub default_run: RunProps,
    /// `w:docDefaults/w:pPrDefault/w:pPr`.
    pub default_para: ParaProps,
    pub styles: Vec<Style>,
    /// `w:latentStyles`, verbatim (Word writes ~370 entries; we never edit them).
    pub latent: Option<OpaqueXml>,
    /// Any other unknown children of `w:styles`.
    pub extra: Vec<OpaqueXml>,
}

// `get`, `by_name` and `default_of` use the sheet's index when property resolution has
// built one on this thread (see `crate::lookup`), and search linearly otherwise, with the
// same results.
impl StyleSheet {
    pub fn get(&self, id: &str) -> Option<&Style> {
        match crate::lookup::styles(self) {
            Some(ix) => self.styles.get(*ix.by_id.get(id)?),
            None => self.styles.iter().find(|s| s.id == id),
        }
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut Style> {
        self.styles.iter_mut().find(|s| s.id == id)
    }

    /// Find by `w:name`, case-insensitive (built-in names are lower case in files).
    pub fn by_name(&self, name: &str) -> Option<&Style> {
        match crate::lookup::styles(self) {
            Some(ix) => self
                .styles
                .get(*ix.by_name.get(&name.to_ascii_lowercase())?),
            None => self
                .styles
                .iter()
                .find(|s| s.name.eq_ignore_ascii_case(name)),
        }
    }

    /// The default style of a kind (`w:default="1"`), e.g. Normal for paragraphs.
    pub fn default_of(&self, kind: StyleKind) -> Option<&Style> {
        match crate::lookup::styles(self) {
            Some(ix) => self
                .styles
                .get(ix.defaults[crate::lookup::kind_slot(kind)]?),
            None => self.styles.iter().find(|s| s.kind == kind && s.is_default),
        }
    }

    /// Id of the default paragraph style ("Normal" in English files).
    pub fn normal_id(&self) -> Option<&str> {
        self.default_of(StyleKind::Paragraph).map(|s| s.id.as_str())
    }

    /// The `basedOn` chain starting at `id` (inclusive), guarded against cycles.
    pub fn chain(&self, id: &str) -> Vec<&Style> {
        let mut out: Vec<&Style> = Vec::new();
        let mut cur = self.get(id);
        while let Some(s) = cur {
            if out.iter().any(|o| o.id == s.id) || out.len() > 32 {
                break;
            }
            out.push(s);
            cur = s.based_on.as_deref().and_then(|b| self.get(b));
        }
        out
    }
}
