//! The workbook: sheets of sparse cells, a shared style table and undo history.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::{eval, format, formula};

pub const MAX_ROWS: u32 = 1_048_576;
pub const MAX_COLS: u32 = 16_384;
const UNDO_LIMIT: usize = 200;

#[derive(Clone, Debug, PartialEq, Default)]
pub enum Value {
    #[default]
    Empty,
    Num(f64),
    Str(String),
    Bool(bool),
    Err(ErrKind),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ErrKind {
    Null,
    Div0,
    Value,
    Ref,
    Name,
    Num,
    Na,
    /// A circular reference (Excel reports these with a warning instead of a value).
    Circ,
}

impl ErrKind {
    pub fn text(self) -> &'static str {
        match self {
            Self::Null => "#NULL!",
            Self::Div0 => "#DIV/0!",
            Self::Value => "#VALUE!",
            Self::Ref => "#REF!",
            Self::Name => "#NAME?",
            Self::Num => "#NUM!",
            Self::Na => "#N/A",
            Self::Circ => "#CIRC!",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        [Self::Null, Self::Div0, Self::Value, Self::Ref, Self::Name, Self::Num, Self::Na, Self::Circ]
            .into_iter()
            .find(|e| e.text().eq_ignore_ascii_case(s))
    }
}

/// An inclusive block of cells, sent to the page as [r1, c1, r2, c2].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(from = "[u32; 4]", into = "[u32; 4]")]
pub struct Rect {
    pub r1: u32,
    pub c1: u32,
    pub r2: u32,
    pub c2: u32,
}

impl From<[u32; 4]> for Rect {
    fn from(a: [u32; 4]) -> Self {
        Rect::new(a[0], a[1], a[2], a[3])
    }
}
impl From<Rect> for [u32; 4] {
    fn from(r: Rect) -> Self {
        [r.r1, r.c1, r.r2, r.c2]
    }
}

impl Rect {
    pub fn new(r1: u32, c1: u32, r2: u32, c2: u32) -> Self {
        Rect {
            r1: r1.min(r2).min(MAX_ROWS - 1),
            c1: c1.min(c2).min(MAX_COLS - 1),
            r2: r1.max(r2).min(MAX_ROWS - 1),
            c2: c1.max(c2).min(MAX_COLS - 1),
        }
    }
    pub fn cell(r: u32, c: u32) -> Self {
        Rect::new(r, c, r, c)
    }
    pub fn contains(&self, r: u32, c: u32) -> bool {
        (self.r1..=self.r2).contains(&r) && (self.c1..=self.c2).contains(&c)
    }
    pub fn height(&self) -> u32 {
        self.r2 - self.r1 + 1
    }
    pub fn width(&self) -> u32 {
        self.c2 - self.c1 + 1
    }
    pub fn area(&self) -> u64 {
        self.height() as u64 * self.width() as u64
    }
    pub fn intersects(&self, o: &Rect) -> bool {
        self.r1 <= o.r2 && o.r1 <= self.r2 && self.c1 <= o.c2 && o.c1 <= self.c2
    }
}

fn is_false(b: &bool) -> bool {
    !*b
}
fn is_zero(n: &u8) -> bool {
    *n == 0
}

/// How a cell looks. Field names are short because every style is sent to the page.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct Style {
    #[serde(rename = "b", skip_serializing_if = "is_false")]
    pub bold: bool,
    #[serde(rename = "i", skip_serializing_if = "is_false")]
    pub italic: bool,
    #[serde(rename = "u", skip_serializing_if = "is_false")]
    pub underline: bool,
    #[serde(rename = "s", skip_serializing_if = "is_false")]
    pub strike: bool,
    #[serde(rename = "w", skip_serializing_if = "is_false")]
    pub wrap: bool,
    /// Points; 0 is the default (11).
    #[serde(skip_serializing_if = "is_zero")]
    pub size: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fill: Option<u32>,
    /// "", "left", "center" or "right" ("" aligns by value type).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub align: String,
    /// "", "top" or "center" ("" is the bottom).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub valign: String,
    /// Number format code; "" is General.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub fmt: String,
    /// Thin borders: 1 left, 2 top, 4 right, 8 bottom.
    #[serde(skip_serializing_if = "is_zero")]
    pub border: u8,
    /// Font family from the file, kept so saving doesn't change it.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub font: String,
}

#[derive(Debug)]
pub struct Formula {
    /// None when the text came from a file and couldn't be parsed.
    pub expr: Option<formula::Expr>,
    /// False when it uses a function this engine can't calculate; the saved value is kept.
    pub supported: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Cell {
    /// What was typed: formulas start with "=".
    pub input: String,
    pub value: Value,
    pub style: u32,
    pub formula: Option<Arc<Formula>>,
}

impl Cell {
    pub fn is_formula(&self) -> bool {
        self.formula.is_some()
    }
    fn is_vacant(&self) -> bool {
        self.input.is_empty() && self.style == 0
    }
}

#[derive(Clone, Debug, Default)]
pub struct Sheet {
    pub name: String,
    pub cells: BTreeMap<(u32, u32), Cell>,
    /// Custom widths/heights in pixels; 0 hides the column or row.
    pub cols: BTreeMap<u32, f32>,
    pub rows: BTreeMap<u32, f32>,
    /// Frozen rows and columns.
    pub freeze: (u32, u32),
    pub merges: Vec<Rect>,
    pub gridlines: bool,
}

impl Sheet {
    pub fn new(name: &str) -> Self {
        Sheet { name: name.into(), gridlines: true, ..Default::default() }
    }
    /// One past the last used row and column.
    pub fn extent(&self) -> (u32, u32) {
        let rows = self.cells.keys().next_back().map(|k| k.0 + 1).unwrap_or(0);
        let cols = self.cells.keys().map(|k| k.1 + 1).max().unwrap_or(0);
        (rows, cols)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum FileKind {
    Xlsx,
    Csv,
    Tsv,
}

#[derive(Clone)]
pub struct SheetMeta {
    cols: BTreeMap<u32, f32>,
    rows: BTreeMap<u32, f32>,
    freeze: (u32, u32),
    merges: Vec<Rect>,
    gridlines: bool,
}

pub enum Undo {
    Cells { label: String, sheet: usize, cells: Vec<((u32, u32), Option<Cell>)> },
    Meta { label: String, sheet: usize, meta: SheetMeta },
    Book { label: String, sheets: Vec<Sheet>, active: usize },
}

impl Undo {
    pub fn label(&self) -> &str {
        match self {
            Undo::Cells { label, .. } | Undo::Meta { label, .. } | Undo::Book { label, .. } => label,
        }
    }
}

/// Records each touched cell once, before its first change, for one undo step.
pub struct Tx {
    pub sheet: usize,
    seen: HashSet<(u32, u32)>,
    cells: Vec<((u32, u32), Option<Cell>)>,
}

pub struct Workbook {
    pub sheets: Vec<Sheet>,
    pub active: usize,
    pub styles: Vec<Style>,
    style_ids: HashMap<Style, u32>,
    pub path: Option<PathBuf>,
    pub kind: FileKind,
    pub dirty: bool,
    /// Parts of the opened file that saving would drop (charts, macros…).
    pub lossy: Vec<String>,
    pub undo: Vec<Undo>,
    pub redo: Vec<Undo>,
}

impl Default for Workbook {
    fn default() -> Self {
        Self::new()
    }
}

impl Workbook {
    pub fn new() -> Self {
        let mut book = Workbook {
            sheets: vec![Sheet::new("Sheet1")],
            active: 0,
            styles: Vec::new(),
            style_ids: HashMap::new(),
            path: None,
            kind: FileKind::Xlsx,
            dirty: false,
            lossy: Vec::new(),
            undo: Vec::new(),
            redo: Vec::new(),
        };
        book.style_id(Style::default());
        book
    }

    /// A workbook with no sheets yet, for file readers.
    pub fn empty() -> Self {
        let mut b = Self::new();
        b.sheets.clear();
        b
    }

    pub fn is_pristine(&self) -> bool {
        self.path.is_none() && !self.dirty && self.sheets.len() == 1 && self.sheets[0].cells.is_empty()
    }

    pub fn title(&self) -> String {
        self.path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Book1".into())
    }

    pub fn style_id(&mut self, s: Style) -> u32 {
        if let Some(id) = self.style_ids.get(&s) {
            return *id;
        }
        let id = self.styles.len() as u32;
        self.styles.push(s.clone());
        self.style_ids.insert(s, id);
        id
    }

    pub fn style(&self, id: u32) -> &Style {
        self.styles.get(id as usize).unwrap_or(&self.styles[0])
    }

    pub fn sheet_index(&self, name: &str) -> Option<usize> {
        self.sheets.iter().position(|s| s.name.eq_ignore_ascii_case(name))
    }

    pub fn display(&self, cell: &Cell) -> String {
        format::format_value(&cell.value, &self.style(cell.style).fmt)
    }

    pub fn unique_sheet_name(&self, base: &str) -> String {
        if self.sheet_index(base).is_none() {
            return base.to_string();
        }
        (2..).map(|n| format!("{base} ({n})")).find(|n| self.sheet_index(n).is_none()).unwrap()
    }

    pub fn next_sheet_name(&self) -> String {
        (1..).map(|n| format!("Sheet{n}")).find(|n| self.sheet_index(n).is_none()).unwrap()
    }

    // ------------------------------------------------------------ undo

    pub fn begin(&self, sheet: usize) -> Tx {
        Tx { sheet, seen: HashSet::new(), cells: Vec::new() }
    }

    pub fn touch(&self, tx: &mut Tx, r: u32, c: u32) {
        if tx.seen.insert((r, c)) {
            tx.cells.push(((r, c), self.sheets[tx.sheet].cells.get(&(r, c)).cloned()));
        }
    }

    pub fn commit(&mut self, tx: Tx, label: &str) -> bool {
        if tx.cells.is_empty() {
            return false;
        }
        self.push_undo(Undo::Cells { label: label.into(), sheet: tx.sheet, cells: tx.cells });
        true
    }

    fn push_undo(&mut self, u: Undo) {
        self.undo.push(u);
        if self.undo.len() > UNDO_LIMIT {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.dirty = true;
    }

    /// Saves every sheet before an operation that may rewrite formulas anywhere.
    pub fn snapshot(&mut self, label: &str) {
        let u = Undo::Book { label: label.into(), sheets: self.sheets.clone(), active: self.active };
        self.push_undo(u);
    }

    pub fn snapshot_meta(&mut self, sheet: usize, label: &str) {
        let s = &self.sheets[sheet];
        let meta = SheetMeta { cols: s.cols.clone(), rows: s.rows.clone(), freeze: s.freeze, merges: s.merges.clone(), gridlines: s.gridlines };
        self.push_undo(Undo::Meta { label: label.into(), sheet, meta });
    }

    fn apply(&mut self, u: Undo) -> Undo {
        match u {
            Undo::Cells { label, sheet, cells } => {
                let mut inverse = Vec::with_capacity(cells.len());
                let map = &mut self.sheets[sheet].cells;
                for (k, old) in cells {
                    inverse.push((k, map.remove(&k)));
                    if let Some(c) = old {
                        map.insert(k, c);
                    }
                }
                self.active = sheet;
                Undo::Cells { label, sheet, cells: inverse }
            }
            Undo::Meta { label, sheet, meta } => {
                let s = &mut self.sheets[sheet];
                let cur = SheetMeta {
                    cols: std::mem::replace(&mut s.cols, meta.cols),
                    rows: std::mem::replace(&mut s.rows, meta.rows),
                    freeze: std::mem::replace(&mut s.freeze, meta.freeze),
                    merges: std::mem::replace(&mut s.merges, meta.merges),
                    gridlines: std::mem::replace(&mut s.gridlines, meta.gridlines),
                };
                self.active = sheet;
                Undo::Meta { label, sheet, meta: cur }
            }
            Undo::Book { label, sheets, active } => {
                let cur = std::mem::replace(&mut self.sheets, sheets);
                let was = self.active;
                self.active = active.min(self.sheets.len() - 1);
                Undo::Book { label, sheets: cur, active: was }
            }
        }
    }

    pub fn undo_step(&mut self) -> Option<bool> {
        let u = self.undo.pop()?;
        let book = matches!(u, Undo::Book { .. });
        let inv = self.apply(u);
        self.redo.push(inv);
        self.dirty = true;
        Some(book)
    }

    pub fn redo_step(&mut self) -> Option<bool> {
        let u = self.redo.pop()?;
        let book = matches!(u, Undo::Book { .. });
        let inv = self.apply(u);
        self.undo.push(inv);
        self.dirty = true;
        Some(book)
    }

    // ------------------------------------------------------------ cells

    pub fn put(&mut self, sheet: usize, r: u32, c: u32, cell: Option<Cell>) {
        let map = &mut self.sheets[sheet].cells;
        match cell {
            Some(cell) if !cell.is_vacant() => {
                map.insert((r, c), cell);
            }
            _ => {
                map.remove(&(r, c));
            }
        }
    }

    pub fn cell_style(&self, sheet: usize, r: u32, c: u32) -> u32 {
        self.sheets[sheet].cells.get(&(r, c)).map(|c| c.style).unwrap_or(0)
    }

    /// The cell for typed text, keeping the cell's style. Numbers typed as 45% or $12
    /// pick up a matching format when the cell is still General.
    pub fn make_cell(&mut self, input: &str, style: u32) -> Result<Cell, String> {
        let input = input.trim_end_matches(['\r', '\n']);
        if self.style(style).fmt == "@" && !input.is_empty() {
            // Cells formatted as Text keep exactly what was typed, formulas included.
            return Ok(Cell { input: input.to_string(), value: Value::Str(input.to_string()), style, formula: None });
        }
        if input.len() > 1 && input.starts_with('=') {
            let body = formula::normalize(&input[1..]);
            let expr = formula::parse(&body).map_err(|e| format!("There's a problem with this formula: {e}."))?;
            let supported = eval::supported(&expr);
            return Ok(Cell {
                input: format!("={body}"),
                value: if supported { Value::Empty } else { Value::Err(ErrKind::Name) },
                style,
                formula: Some(Arc::new(Formula { expr: Some(expr), supported })),
            });
        }
        let parsed = format::parse_literal(input);
        let mut style = style;
        if let Some(fmt) = parsed.fmt {
            if self.style(style).fmt.is_empty() {
                let mut s = self.style(style).clone();
                s.fmt = fmt.to_string();
                style = self.style_id(s);
            }
        }
        Ok(Cell { input: input.to_string(), value: parsed.value, style, formula: None })
    }

    /// A formula read from a file: its saved value stays when it can't be recalculated here.
    pub fn file_formula(&mut self, body: &str, cached: Value, style: u32) -> Cell {
        let body = formula::from_file(body);
        let (expr, supported) = match formula::parse(&body) {
            Ok(e) => {
                let s = eval::supported(&e);
                (Some(e), s)
            }
            Err(_) => (None, false),
        };
        Cell { input: format!("={body}"), value: cached, style, formula: Some(Arc::new(Formula { expr, supported })) }
    }

    pub fn set_input(&mut self, tx: &mut Tx, r: u32, c: u32, input: &str) -> Result<(), String> {
        let style = self.cell_style(tx.sheet, r, c);
        let cell = self.make_cell(input, style)?;
        self.touch(tx, r, c);
        self.put(tx.sheet, r, c, Some(cell));
        Ok(())
    }

    /// Rewrites every formula in the workbook with `f(text, sheet name)`.
    pub fn rewrite_formulas(&mut self, mut f: impl FnMut(&str, &str) -> String) {
        for si in 0..self.sheets.len() {
            let name = self.sheets[si].name.clone();
            let keys: Vec<(u32, u32)> = self.sheets[si].cells.iter().filter(|(_, c)| c.is_formula()).map(|(k, _)| *k).collect();
            for k in keys {
                let old = self.sheets[si].cells[&k].input.clone();
                let new = format!("={}", f(&old[1..], &name));
                if new != old {
                    let cell = self.sheets[si].cells.get_mut(&k).unwrap();
                    let expr = formula::parse(&new[1..]).ok();
                    let supported = expr.as_ref().is_some_and(eval::supported);
                    cell.input = new;
                    cell.formula = Some(Arc::new(Formula { expr, supported }));
                }
            }
        }
    }
}

/// A value as text a cell could hold again (for Paste Values and sorting).
pub fn value_input(v: &Value) -> String {
    match v {
        Value::Empty => String::new(),
        Value::Num(n) => format!("{n}"),
        Value::Str(s) => {
            let parsed = format::parse_literal(s);
            if matches!(parsed.value, Value::Str(_)) && !s.starts_with('=') && !s.starts_with('\'') {
                s.clone()
            } else {
                format!("'{s}")
            }
        }
        Value::Bool(b) => if *b { "TRUE" } else { "FALSE" }.into(),
        Value::Err(e) => e.text().into(),
    }
}
