//! Table styles applied to cells: which conditional regions (`w:tblStylePr`) a cell is
//! in, given the table's `w:tblLook`, and the shading and borders the style gives it.
//! Run and paragraph properties of the regions are layered in `resolve.rs`.

use crate::doc::{Block, Document, Story, Table};
use crate::props::{Border, Shading, TableBorders, TableProps};
use crate::style::{CondSet, StyleKind, TableCond, TableStyleProps};

/// `w:tblLook`: the Table Style Options of one table (which regions of its style show).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TableLook {
    pub first_row: bool,
    pub last_row: bool,
    pub first_column: bool,
    pub last_column: bool,
    pub banded_rows: bool,
    pub banded_columns: bool,
}

impl Default for TableLook {
    /// Word's default for a new table (`w:val="04A0"`): header row, first column and
    /// banded rows.
    fn default() -> Self {
        Self {
            first_row: true,
            last_row: false,
            first_column: true,
            last_column: false,
            banded_rows: true,
            banded_columns: false,
        }
    }
}

impl TableLook {
    /// The options of a table: the explicit attributes, else the legacy hex `w:val`,
    /// else Word's defaults.
    pub fn of(props: &TableProps) -> Self {
        let mut look = TableLook::default();
        let Some(attrs) = props.look.as_ref() else {
            return look;
        };
        let get = |name: &str| {
            attrs
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.as_str())
        };
        let bits = get("w:val").and_then(|v| u32::from_str_radix(v.trim(), 16).ok());
        let flag = |name: &str, mask: u32, default: bool| -> bool {
            if let Some(v) = get(name) {
                return matches!(v.trim(), "1" | "true" | "on");
            }
            bits.map_or(default, |b| b & mask != 0)
        };
        look.first_row = flag("w:firstRow", 0x0020, look.first_row);
        look.last_row = flag("w:lastRow", 0x0040, look.last_row);
        look.first_column = flag("w:firstColumn", 0x0080, look.first_column);
        look.last_column = flag("w:lastColumn", 0x0100, look.last_column);
        look.banded_rows = !flag("w:noHBand", 0x0200, !look.banded_rows);
        look.banded_columns = !flag("w:noVBand", 0x0400, !look.banded_columns);
        look
    }
}

/// What a table style gives one cell.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CellStyle {
    /// The regions the cell is in (always including [`TableCond::WholeTable`] when the
    /// table has a style).
    pub conds: CondSet,
    /// Shading from the style's cell properties and its regions, the last one wins.
    pub shading: Option<Shading>,
    /// Borders the style's regions give the cell's edges `[top, right, bottom, left]`;
    /// a `nil`/`none` border removes the edge.
    pub edges: [Option<Border>; 4],
}

/// Which edges of a cell lie on the outside of a region: `[top, right, bottom, left]`.
type RegionEdges = [bool; 4];

/// `w:tblStyleRowBandSize` / `w:tblStyleColBandSize` of table properties (kept verbatim
/// with the properties the model doesn't read).
fn band_size(props: &TableProps, rows: bool) -> Option<u32> {
    let name = if rows {
        "tblStyleRowBandSize"
    } else {
        "tblStyleColBandSize"
    };
    props.extra.iter().find_map(|x| {
        let xml = x.xml.trim_start();
        let rest = xml.strip_prefix('<')?;
        let tag_end = rest.find(|c: char| c.is_whitespace() || c == '/' || c == '>')?;
        let tag = &rest[..tag_end];
        if tag.rsplit(':').next()? != name {
            return None;
        }
        let v = rest.split("val=").nth(1)?;
        let v = v.trim_start_matches(['"', '\'']);
        let end = v.find(['"', '\''])?;
        v[..end].trim().parse::<u32>().ok().filter(|n| *n > 0)
    })
}

/// Border of a region edge from a region's `tcBorders`: the outer edges take `top` ...
/// `left`, the edges inside the region `inside_h` / `inside_v`.
fn region_border(b: &TableBorders, side: usize, outer: bool) -> Option<&Border> {
    match (side, outer) {
        (0, true) => b.top.as_ref(),
        (1, true) => b.right.as_ref(),
        (2, true) => b.bottom.as_ref(),
        (3, true) => b.left.as_ref(),
        (0 | 2, false) => b.inside_h.as_ref(),
        _ => b.inside_v.as_ref(),
    }
}

impl Document {
    /// The table style in effect for `table`: its own (when that names a table style of
    /// this document), else the default table style.
    pub fn table_style_of<'a>(&'a self, table: &'a Table) -> Option<&'a str> {
        let sheet = &self.styles;
        if let Some(id) = table.props.style.as_deref()
            && sheet.get(id).is_some_and(|s| s.kind == StyleKind::Table)
        {
            return Some(id);
        }
        sheet.default_of(StyleKind::Table).map(|s| s.id.as_str())
    }

    /// The table-style properties of `style_id` and the styles it is based on, root
    /// first.
    fn table_style_layers(&self, style_id: Option<&str>) -> Vec<&TableStyleProps> {
        let Some(id) = style_id else {
            return Vec::new();
        };
        let mut chain = self.styles.chain(id);
        chain.reverse();
        chain
            .into_iter()
            .filter(|s| s.kind == StyleKind::Table)
            .filter_map(|s| s.table.as_ref())
            .collect()
    }

    /// The regions of `table`'s style the cell at (`row`, `cell`) is in, with the edges
    /// of each region the cell lies on.
    fn cell_regions(
        &self,
        table: &Table,
        row: usize,
        cell: usize,
    ) -> Vec<(TableCond, RegionEdges)> {
        let style = self.table_style_of(table);
        if style.is_none() {
            return Vec::new();
        }
        let layers = self.table_style_layers(style);
        let size = |rows: bool| {
            layers
                .iter()
                .rev()
                .find_map(|l| band_size(&l.table, rows))
                .unwrap_or(1) as usize
        };
        let (row_band, col_band) = (size(true), size(false));
        let look = TableLook::of(&table.props);
        let n_rows = table.rows.len();
        let n_cells = table.rows.get(row).map_or(0, |r| r.cells.len());
        let (last_row, last_cell) = (row + 1 == n_rows, cell + 1 == n_cells);
        let first_row = row == 0;
        let first_cell = cell == 0;
        let mut out = vec![(
            TableCond::WholeTable,
            [first_row, last_cell, last_row, first_cell],
        )];
        // Banded columns, then banded rows: the header column/row and the total
        // column/row they are next to are not counted as bands.
        let band = |i: usize, n: usize, skip_first: bool, skip_last: bool, size: usize| {
            let start = usize::from(skip_first);
            let end = if skip_last { n.saturating_sub(1) } else { n };
            if i < start || i >= end {
                return None;
            }
            let k = i - start;
            let first = k.is_multiple_of(size);
            let last = k % size == size - 1 || i + 1 == end;
            Some(((k / size).is_multiple_of(2), first, last))
        };
        if look.banded_columns
            && let Some((odd, first, last)) =
                band(cell, n_cells, look.first_column, look.last_column, col_band)
        {
            let kind = if odd {
                TableCond::Band1Vert
            } else {
                TableCond::Band2Vert
            };
            out.push((kind, [first_row, last, last_row, first]));
        }
        if look.banded_rows
            && let Some((odd, first, last)) =
                band(row, n_rows, look.first_row, look.last_row, row_band)
        {
            let kind = if odd {
                TableCond::Band1Horz
            } else {
                TableCond::Band2Horz
            };
            out.push((kind, [first, last_cell, last, first_cell]));
        }
        if look.first_column && first_cell {
            out.push((TableCond::FirstCol, [first_row, true, last_row, true]));
        }
        if look.last_column && last_cell {
            out.push((TableCond::LastCol, [first_row, true, last_row, true]));
        }
        if look.first_row && first_row {
            out.push((TableCond::FirstRow, [true, last_cell, true, first_cell]));
        }
        if look.last_row && last_row && n_rows > 1 {
            out.push((TableCond::LastRow, [true, last_cell, true, first_cell]));
        }
        let corner = [true; 4];
        if look.first_row && first_row && look.last_column && last_cell {
            out.push((TableCond::NeCell, corner));
        }
        if look.first_row && first_row && look.first_column && first_cell {
            out.push((TableCond::NwCell, corner));
        }
        if look.last_row && last_row && n_rows > 1 && look.last_column && last_cell {
            out.push((TableCond::SeCell, corner));
        }
        if look.last_row && last_row && n_rows > 1 && look.first_column && first_cell {
            out.push((TableCond::SwCell, corner));
        }
        out.sort_by_key(|(k, _)| *k);
        out
    }

    /// The conditional regions of its table style the cell at (`row`, `cell`) of `table`
    /// is in (empty when the table has no style).
    pub fn table_cell_conds(&self, table: &Table, row: usize, cell: usize) -> CondSet {
        self.cell_regions(table, row, cell)
            .into_iter()
            .map(|(k, _)| k)
            .collect()
    }

    /// What `table`'s style gives the cell at (`row`, `cell`): its regions, shading
    /// (the style's cell shading, then each region's) and edge borders (each region's
    /// `tcBorders` on the edges of the region the cell lies on).
    pub fn table_cell_style(&self, table: &Table, row: usize, cell: usize) -> CellStyle {
        let regions = self.cell_regions(table, row, cell);
        let mut out = CellStyle {
            conds: regions.iter().map(|(k, _)| *k).collect(),
            ..CellStyle::default()
        };
        if regions.is_empty() {
            return out;
        }
        let layers = self.table_style_layers(self.table_style_of(table));
        let mut apply = |cell: &crate::props::CellProps, edges: RegionEdges| {
            if let Some(s) = &cell.shading {
                out.shading = Some(s.clone());
            }
            if let Some(b) = &cell.borders {
                for (side, outer) in edges.into_iter().enumerate() {
                    if let Some(border) = region_border(b, side, outer) {
                        out.edges[side] = Some(border.clone());
                    }
                }
            }
        };
        let whole = regions[0].1;
        for l in &layers {
            apply(&l.cell, whole);
        }
        for (kind, edges) in &regions {
            for l in &layers {
                if let Some(f) = l.cond_format(*kind) {
                    apply(&f.cell, *edges);
                }
            }
        }
        out
    }

    /// Give every table that names a style this document does not define (or that is
    /// not a table style) a valid one, as Word never writes a dangling `w:tblStyle`: a
    /// built-in table style is added (Grid Table 4 - Accent 1 ...), any other reference
    /// is dropped, so the table falls back to the default table style as it was shown.
    /// Tables kept as verbatim XML (inside a text box's `w:txbxContent`, in other
    /// drawings and in comments.xml) are repaired the same way, in their XML. Returns the
    /// number of tables changed.
    ///
    /// aw-docx calls this when it reads a file, so what the window shows, prints and
    /// exports is what Save writes, and again on write for documents built elsewhere.
    pub fn repair_table_style_refs(&mut self) -> usize {
        if !self.has_dangling_table_styles() {
            return 0;
        }
        let mut fixes: Vec<(String, Option<String>)> = Vec::new();
        let mut missing: Vec<String> = Vec::new();
        let mut note = |id: &str, doc: &Document| {
            if !doc.is_table_style(id) && !missing.iter().any(|m| m == id) {
                missing.push(id.to_owned());
            }
        };
        for_each_table(self, &mut |t| {
            if let Some(id) = t.props.style.as_deref() {
                note(id, self);
            }
        });
        for_each_opaque(self, &mut |x| {
            for r in tbl_style_refs(&x.xml, &w_prefixes(&x.ns)) {
                note(&r.value, self);
            }
        });
        for p in self.package.parts.iter().filter(|p| holds_tables(p)) {
            if let Ok(xml) = std::str::from_utf8(&p.data) {
                for r in tbl_style_refs(xml, &root_w_prefixes(xml)) {
                    note(&r.value, self);
                }
            }
        }
        for id in missing {
            let builtin = builtin_table_style_for(&id).map(|b| self.ensure_builtin_style(&b));
            fixes.push((id, builtin));
        }
        let mut changed = 0;
        let mut fix = |story: &mut Story| {
            fix_story(story, &fixes, &mut changed);
            fix_story_xml(story, &fixes, &mut changed);
        };
        fix(&mut self.body);
        for hf in &mut self.headers_footers {
            fix(&mut hf.story);
        }
        for n in self.footnotes.iter_mut().chain(self.endnotes.iter_mut()) {
            fix(&mut n.story);
        }
        let parts: Vec<(usize, String)> = self
            .package
            .parts
            .iter()
            .enumerate()
            .filter(|(_, p)| holds_tables(p))
            .filter_map(|(i, p)| {
                let xml = std::str::from_utf8(&p.data).ok()?;
                let (out, n) = fix_xml(xml, &root_w_prefixes(xml), &fixes);
                changed += n;
                (n > 0).then_some((i, out))
            })
            .collect();
        if !parts.is_empty() {
            let package = std::sync::Arc::make_mut(&mut self.package);
            for (i, xml) in parts {
                package.parts[i].data = std::sync::Arc::from(xml.into_bytes());
            }
        }
        changed
    }

    /// True when some table names a style that is not a table style of this document
    /// (also a table kept as verbatim XML, see [`Self::repair_table_style_refs`]).
    pub fn has_dangling_table_styles(&self) -> bool {
        let mut found = false;
        for_each_table(self, &mut |t| {
            found |= t
                .props
                .style
                .as_deref()
                .is_some_and(|id| !self.is_table_style(id));
        });
        if found {
            return true;
        }
        for_each_opaque(self, &mut |x| {
            found = found
                || tbl_style_refs(&x.xml, &w_prefixes(&x.ns))
                    .iter()
                    .any(|r| !self.is_table_style(&r.value));
        });
        found
            || self
                .package
                .parts
                .iter()
                .filter(|p| holds_tables(p))
                .filter_map(|p| std::str::from_utf8(&p.data).ok())
                .any(|xml| {
                    tbl_style_refs(xml, &root_w_prefixes(xml))
                        .iter()
                        .any(|r| !self.is_table_style(&r.value))
                })
    }

    fn is_table_style(&self, id: &str) -> bool {
        self.styles
            .get(id)
            .is_some_and(|s| s.kind == StyleKind::Table)
    }
}

/// The built-in table style a missing style `id` stands for: the built-in with that id
/// or name, or the gallery style whose id `id` is without its hyphens (Axentra Word
/// 0.1.0 wrote "GridTable4Accent1" for Grid Table 4 - Accent 1, whose id is
/// "GridTable4-Accent1"), so a table saved by it keeps the style picked for it.
fn builtin_table_style_for(id: &str) -> Option<String> {
    if crate::template::builtin_style(id).is_some_and(|s| s.kind == StyleKind::Table) {
        return Some(id.to_owned());
    }
    let squash = |s: &str| -> String { s.chars().filter(char::is_ascii_alphanumeric).collect() };
    let want = squash(id);
    crate::template::BUILTIN_TABLE_STYLES
        .iter()
        .find(|(b, _)| squash(b).eq_ignore_ascii_case(&want))
        .map(|(b, _)| (*b).to_owned())
}

fn for_each_table(doc: &Document, f: &mut dyn FnMut(&Table)) {
    fn walk(blocks: &mut dyn Iterator<Item = &Block>, f: &mut dyn FnMut(&Table)) {
        for b in blocks {
            if let Block::Table(t) = b {
                f(t);
                for r in &t.rows {
                    for c in &r.cells {
                        walk(&mut c.blocks.iter(), f);
                    }
                }
            }
        }
    }
    let mut stories: Vec<&Story> = vec![&doc.body];
    stories.extend(doc.headers_footers.iter().map(|h| &h.story));
    stories.extend(
        doc.footnotes
            .iter()
            .chain(doc.endnotes.iter())
            .map(|n| &n.story),
    );
    for s in stories {
        walk(&mut s.blocks.iter().map(|b| &**b), f);
    }
}

fn fix_story(story: &mut Story, fixes: &[(String, Option<String>)], changed: &mut usize) {
    fn fix_table(t: &mut Table, fixes: &[(String, Option<String>)], changed: &mut usize) {
        if let Some(id) = t.props.style.as_deref()
            && let Some((_, to)) = fixes.iter().find(|(from, _)| from == id)
        {
            t.props.style = to.clone();
            *changed += 1;
        }
        for r in &mut t.rows {
            for c in &mut r.cells {
                for b in &mut c.blocks {
                    if let Block::Table(inner) = b {
                        fix_table(inner, fixes, changed);
                    }
                }
            }
        }
    }
    let needs = |b: &Block| -> bool {
        fn has(b: &Block, fixes: &[(String, Option<String>)]) -> bool {
            match b {
                Block::Table(t) => {
                    t.props
                        .style
                        .as_deref()
                        .is_some_and(|id| fixes.iter().any(|(f, _)| f == id))
                        || t.rows.iter().any(|r| {
                            r.cells
                                .iter()
                                .any(|c| c.blocks.iter().any(|b| has(b, fixes)))
                        })
                }
                _ => false,
            }
        }
        has(b, fixes)
    };
    for b in &mut story.blocks {
        if needs(b)
            && let Block::Table(t) = std::sync::Arc::make_mut(b)
        {
            fix_table(t, fixes, changed);
        }
    }
}

// ---------------------------------------------------------------------------------------
// Tables kept as verbatim XML
// ---------------------------------------------------------------------------------------

/// The WordprocessingML namespace (transitional and strict).
const W_URIS: [&str; 2] = [
    crate::template::W_NS,
    "http://purl.oclc.org/ooxml/wordprocessingml/main",
];

/// A passthrough part whose XML may hold tables with a `w:tblStyle` (comments.xml).
fn holds_tables(p: &crate::doc::PassthroughPart) -> bool {
    p.content_type.ends_with("wordprocessingml.comments+xml")
}

/// The prefixes of the WordprocessingML namespace in a fragment's scope ("w" when the
/// fragment does not say).
fn w_prefixes(ns: &[(String, String)]) -> Vec<String> {
    let mut out: Vec<String> = ns
        .iter()
        .filter(|(_, uri)| W_URIS.contains(&uri.as_str()))
        .map(|(p, _)| p.clone())
        .collect();
    if !ns.iter().any(|(p, _)| p == "w") && !out.iter().any(|p| p == "w") {
        out.push("w".to_owned());
    }
    out
}

/// The prefixes a part declares for the WordprocessingML namespace (`xmlns:w="..."`).
fn root_w_prefixes(xml: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = xml;
    while let Some(i) = rest.find("xmlns:") {
        rest = &rest[i + 6..];
        let Some(eq) = rest.find('=') else { break };
        let prefix = rest[..eq].trim();
        let value = rest[eq + 1..].trim_start();
        let Some(q) = value.chars().next().filter(|c| *c == '"' || *c == '\'') else {
            continue;
        };
        if let Some(end) = value[1..].find(q)
            && W_URIS.contains(&&value[1..1 + end])
            && !out.iter().any(|p| p == prefix)
        {
            out.push(prefix.to_owned());
        }
    }
    if out.is_empty() {
        out.push("w".to_owned());
    }
    out
}

/// One `<w:tblStyle w:val="..."/>` element of an XML fragment.
#[derive(Debug, PartialEq, Eq)]
struct TblStyleRef {
    /// The whole element.
    element: std::ops::Range<usize>,
    /// The attribute value as written (between the quotes).
    raw_value: std::ops::Range<usize>,
    /// The value with entities decoded.
    value: String,
}

/// The `w:tblStyle` elements of `xml` (with `prefixes` the WordprocessingML prefixes).
fn tbl_style_refs(xml: &str, prefixes: &[String]) -> Vec<TblStyleRef> {
    let mut out = Vec::new();
    if !xml.contains("tblStyle") {
        return out;
    }
    for prefix in prefixes {
        let open = format!("<{prefix}:tblStyle");
        let val_attr = format!("{prefix}:val");
        let mut from = 0;
        while let Some(i) = xml[from..].find(&open) {
            let start = from + i;
            let after = start + open.len();
            from = after;
            // Not w:tblStylePr, w:tblStyleRowBandSize ...
            if !xml[after..]
                .chars()
                .next()
                .is_some_and(|c| c.is_whitespace() || c == '/' || c == '>')
            {
                continue;
            }
            let Some(gt) = xml[after..].find('>') else {
                break;
            };
            let tag_end = after + gt + 1;
            let tag = &xml[after..tag_end];
            let element_end = if tag.ends_with("/>") {
                tag_end
            } else {
                let close = format!("</{prefix}:tblStyle>");
                match xml[tag_end..].find(&close) {
                    Some(c) => tag_end + c + close.len(),
                    None => continue,
                }
            };
            let Some(raw_value) = attr_value(tag, &val_attr) else {
                continue;
            };
            let raw_value = after + raw_value.start..after + raw_value.end;
            let value = unescape(&xml[raw_value.clone()]);
            out.push(TblStyleRef {
                element: start..element_end,
                raw_value,
                value,
            });
        }
    }
    out.sort_by_key(|r| r.element.start);
    out
}

/// Where the value of attribute `name` is in a start tag's text (after the element name).
fn attr_value(tag: &str, name: &str) -> Option<std::ops::Range<usize>> {
    let mut from = 0;
    while let Some(i) = tag[from..].find(name) {
        let at = from + i;
        from = at + name.len();
        let before_ok = tag[..at]
            .chars()
            .next_back()
            .is_some_and(char::is_whitespace);
        let rest = tag[from..].trim_start();
        if !before_ok || !rest.starts_with('=') {
            continue;
        }
        let rest = rest[1..].trim_start();
        let q = rest.chars().next().filter(|c| *c == '"' || *c == '\'')?;
        let vstart = tag.len() - rest.len() + 1;
        let vend = vstart + tag[vstart..].find(q)?;
        return Some(vstart..vend);
    }
    None
}

fn unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_owned();
    }
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// `xml` with every `w:tblStyle` naming a style in `fixes` repaired: given the built-in
/// style's id, or left out. Returns the new XML and the number of elements changed.
fn fix_xml(xml: &str, prefixes: &[String], fixes: &[(String, Option<String>)]) -> (String, usize) {
    let refs = tbl_style_refs(xml, prefixes);
    let mut out = String::with_capacity(xml.len());
    let (mut at, mut n) = (0usize, 0usize);
    for r in refs {
        let Some((_, to)) = fixes.iter().find(|(from, _)| *from == r.value) else {
            continue;
        };
        if r.element.start < at {
            continue;
        }
        match to {
            Some(id) => {
                out.push_str(&xml[at..r.raw_value.start]);
                out.push_str(&escape(id));
                at = r.raw_value.end;
            }
            None => {
                out.push_str(&xml[at..r.element.start]);
                at = r.element.end;
            }
        }
        n += 1;
    }
    out.push_str(&xml[at..]);
    (out, n)
}

/// Every verbatim block and inline object of every story (where text boxes are).
fn for_each_opaque(doc: &Document, f: &mut dyn FnMut(&crate::opaque::OpaqueXml)) {
    fn walk(b: &Block, f: &mut dyn FnMut(&crate::opaque::OpaqueXml)) {
        match b {
            Block::Opaque(x) => f(x),
            Block::Paragraph(p) => {
                for o in &p.objects {
                    if let crate::doc::InlineObject::Opaque { xml, .. } = o {
                        f(xml);
                    }
                }
            }
            Block::Table(t) => {
                for r in &t.rows {
                    for c in &r.cells {
                        for b in &c.blocks {
                            walk(b, f);
                        }
                    }
                }
            }
        }
    }
    let mut stories: Vec<&Story> = vec![&doc.body];
    stories.extend(doc.headers_footers.iter().map(|h| &h.story));
    stories.extend(
        doc.footnotes
            .iter()
            .chain(doc.endnotes.iter())
            .map(|n| &n.story),
    );
    for s in stories {
        for b in &s.blocks {
            walk(b, f);
        }
    }
}

/// [`fix_xml`] for the verbatim XML of `story`'s blocks (copy-on-write: only blocks
/// that change are copied).
fn fix_story_xml(story: &mut Story, fixes: &[(String, Option<String>)], changed: &mut usize) {
    fn fix(x: &mut crate::opaque::OpaqueXml, fixes: &[(String, Option<String>)]) -> usize {
        let (out, n) = fix_xml(&x.xml, &w_prefixes(&x.ns), fixes);
        if n > 0 {
            x.xml = out;
        }
        n
    }
    fn needs(b: &Block, fixes: &[(String, Option<String>)]) -> bool {
        let hit = |x: &crate::opaque::OpaqueXml| {
            tbl_style_refs(&x.xml, &w_prefixes(&x.ns))
                .iter()
                .any(|r| fixes.iter().any(|(f, _)| *f == r.value))
        };
        match b {
            Block::Opaque(x) => hit(x),
            Block::Paragraph(p) => p
                .objects
                .iter()
                .any(|o| matches!(o, crate::doc::InlineObject::Opaque { xml, .. } if hit(xml))),
            Block::Table(t) => t.rows.iter().any(|r| {
                r.cells
                    .iter()
                    .any(|c| c.blocks.iter().any(|b| needs(b, fixes)))
            }),
        }
    }
    fn walk(b: &mut Block, fixes: &[(String, Option<String>)], changed: &mut usize) {
        match b {
            Block::Opaque(x) => *changed += fix(x, fixes),
            Block::Paragraph(p) => {
                for o in &mut p.objects {
                    if let crate::doc::InlineObject::Opaque { xml, .. } = o {
                        *changed += fix(xml, fixes);
                    }
                }
            }
            Block::Table(t) => {
                for r in &mut t.rows {
                    for c in &mut r.cells {
                        for b in &mut c.blocks {
                            if needs(b, fixes) {
                                walk(b, fixes, changed);
                            }
                        }
                    }
                }
            }
        }
    }
    for b in &mut story.blocks {
        if needs(b, fixes) {
            walk(std::sync::Arc::make_mut(b), fixes, changed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::ColorRef;
    use crate::props::{ParaProps, RunProps};
    use crate::template::{BUILTIN_TABLE_STYLES, builtin_style};
    use crate::testing::*;

    /// A 4 x 3 table with Word's default Table Style Options, styled `name`.
    fn styled_table_doc(name: &str) -> (Document, String) {
        let mut doc = doc_with_blocks(vec![text_table(&[
            &["h1", "h2", "h3"],
            &["a1", "a2", "a3"],
            &["b1", "b2", "b3"],
            &["c1", "c2", "c3"],
        ])]);
        let id = doc.ensure_builtin_style(name);
        if let Some(Block::Table(t)) = doc.body.blocks.first_mut().map(std::sync::Arc::make_mut) {
            t.props.style = Some(id.clone());
        }
        (doc, id)
    }

    fn first_table(doc: &Document) -> &Table {
        match &*doc.body.blocks[0] {
            Block::Table(t) => t,
            _ => panic!("table"),
        }
    }

    #[test]
    fn every_gallery_style_is_a_full_table_style() {
        let doc = doc_with_paragraphs(&["x"]);
        for (id, ui) in BUILTIN_TABLE_STYLES {
            let s = builtin_style(id).unwrap_or_else(|| panic!("no definition for {id}"));
            assert_eq!(s.id, id);
            assert_eq!(s.kind, StyleKind::Table, "{id}");
            assert_eq!(s.display_name(), ui, "{id}");
            assert_eq!(builtin_style(ui).map(|s| s.id), Some(id.to_owned()));
            let t = s.table.as_ref().expect("table properties");
            assert!(t.table.borders.is_some(), "{id} has borders");
            // The cached colours are what the default theme gives (Word writes both).
            let colors = t.cond.iter().flat_map(|c| {
                c.cell
                    .shading
                    .iter()
                    .map(|s| s.fill)
                    .chain(c.run.color)
                    .chain(c.cell.borders.iter().flat_map(|b| {
                        [&b.top, &b.left, &b.bottom, &b.right]
                            .into_iter()
                            .flatten()
                            .map(|b| b.color)
                    }))
                    .collect::<Vec<ColorRef>>()
            });
            let base = t.table.borders.iter().flat_map(|b| {
                [&b.top, &b.left, &b.bottom, &b.right]
                    .into_iter()
                    .flatten()
                    .map(|b| b.color)
            });
            for c in colors.chain(base) {
                if let (crate::color::ColorVal::Rgb(cached), Some(_)) = (c.val, c.theme) {
                    assert_eq!(
                        doc.color_rgb(&c),
                        Some(cached),
                        "{id}: cached {cached:06X} for {:?}",
                        c.theme
                    );
                }
            }
        }
        assert!(
            builtin_style("TableGrid")
                .unwrap()
                .table
                .unwrap()
                .cond
                .is_empty()
        );
    }

    #[test]
    fn table_look_reads_attributes_hex_and_defaults() {
        let mut props = TableProps::default();
        assert_eq!(TableLook::of(&props), TableLook::default());
        props.look = Some(vec![("w:val".into(), "0260".into())]);
        let l = TableLook::of(&props);
        assert!(l.first_row && l.last_row && !l.first_column && !l.last_column);
        assert!(!l.banded_rows && l.banded_columns);
        props.look = Some(vec![
            ("w:val".into(), "04A0".into()),
            ("w:firstRow".into(), "0".into()),
            ("w:noHBand".into(), "1".into()),
        ]);
        let l = TableLook::of(&props);
        assert!(!l.first_row && l.first_column && !l.banded_rows && !l.banded_columns);
    }

    #[test]
    fn cells_get_the_header_band_and_corner_regions() {
        let (doc, _) = styled_table_doc("Grid Table 4 - Accent 1");
        let t = first_table(&doc);
        let set = |r, c| doc.table_cell_conds(t, r, c);
        use TableCond::*;
        assert_eq!(
            set(0, 0).iter().collect::<Vec<_>>(),
            vec![WholeTable, FirstCol, FirstRow, NwCell]
        );
        assert_eq!(
            set(0, 1).iter().collect::<Vec<_>>(),
            vec![WholeTable, FirstRow]
        );
        // Banding starts below the header row.
        assert_eq!(
            set(1, 1).iter().collect::<Vec<_>>(),
            vec![WholeTable, Band1Horz]
        );
        assert_eq!(
            set(2, 2).iter().collect::<Vec<_>>(),
            vec![WholeTable, Band2Horz]
        );
        assert!(set(3, 1).contains(Band1Horz));
        assert!(!set(3, 1).contains(LastRow), "Total Row is off by default");
        // Without a style a table has no regions.
        let plain = doc_with_blocks(vec![text_table(&[&["x"]])]);
        let mut t2 = first_table(&plain).clone();
        t2.props.style = None;
        let mut no_default = plain.clone();
        std::sync::Arc::make_mut(&mut no_default.styles)
            .styles
            .retain(|s| s.kind != StyleKind::Table);
        assert!(no_default.table_cell_conds(&t2, 0, 0).is_empty());
    }

    #[test]
    fn grid_table_4_header_and_bands_are_formatted() {
        let (doc, id) = styled_table_doc("GridTable4-Accent1");
        assert_eq!(id, "GridTable4-Accent1");
        let t = first_table(&doc);
        let fill = |r, c| {
            doc.table_cell_style(t, r, c)
                .shading
                .and_then(|s| doc.shading_rgb(&s))
        };
        assert_eq!(fill(0, 1), Some(0x156082), "dark blue header");
        assert_eq!(fill(1, 1), Some(0xC1E4F5), "first band");
        assert_eq!(fill(2, 1), None, "second band is white");
        // The header has no lines between its cells; its outer edges are dark blue.
        let header = doc.table_cell_style(t, 0, 1);
        assert_eq!(
            header.edges[3].as_ref().map(|b| b.style.as_str()),
            Some("nil")
        );
        assert_eq!(
            header.edges[1].as_ref().map(|b| b.style.as_str()),
            Some("nil")
        );
        let top = header.edges[0].as_ref().unwrap();
        assert_eq!(doc.color_rgb(&top.color), Some(0x156082));
        let first = doc.table_cell_style(t, 0, 0);
        assert_eq!(
            first.edges[3].as_ref().map(|b| b.style.as_str()),
            Some("single")
        );
        // Header text is bold and white; body text is neither.
        let conds = doc.table_cell_conds(t, 0, 1);
        let rr = doc.resolve_run_in(None, &RunProps::default(), Some(&id), conds);
        assert!(rr.bold);
        assert_eq!(rr.color, Some(0xFFFFFF));
        let body = doc.resolve_run_in(
            None,
            &RunProps::default(),
            Some(&id),
            doc.table_cell_conds(t, 1, 1),
        );
        assert!(!body.bold && body.color.is_none());
        // The style's paragraph spacing: no space after, single line spacing.
        let rp = doc.resolve_para_in(&ParaProps::default(), Some(&id), conds);
        assert_eq!((rp.space_after, rp.line), (0, 240));
        // Header Row off: the first row is an ordinary band.
        let mut t2 = t.clone();
        t2.props.look = Some(vec![("w:firstRow".into(), "0".into())]);
        assert!(
            doc.table_cell_conds(&t2, 0, 1)
                .contains(TableCond::Band1Horz)
        );
        assert!(
            !doc.resolve_run_in(
                None,
                &RunProps::default(),
                Some(&id),
                doc.table_cell_conds(&t2, 0, 1)
            )
            .bold
        );
    }

    #[test]
    fn dangling_table_style_references_are_repaired() {
        let mut doc = doc_with_blocks(vec![
            text_table(&[&["a"]]),
            text_table(&[&["b"]]),
            Block::Paragraph(para("end")),
        ]);
        let set_style = |doc: &mut Document, i: usize, id: &str| {
            if let Block::Table(t) = std::sync::Arc::make_mut(&mut doc.body.blocks[i]) {
                t.props.style = Some(id.to_owned());
            }
        };
        set_style(&mut doc, 0, "ListTable3-Accent2");
        set_style(&mut doc, 1, "NoSuchStyle");
        assert!(doc.has_dangling_table_styles());
        assert_eq!(doc.repair_table_style_refs(), 2);
        assert!(!doc.has_dangling_table_styles());
        let style = |i: usize| match &*doc.body.blocks[i] {
            Block::Table(t) => t.props.style.clone(),
            _ => None,
        };
        assert_eq!(style(0).as_deref(), Some("ListTable3-Accent2"));
        assert!(doc.styles.get("ListTable3-Accent2").is_some());
        assert_eq!(style(1), None, "an unknown style is dropped");
        assert_eq!(doc.repair_table_style_refs(), 0);
    }

    #[test]
    fn style_ids_written_by_axentra_word_0_1_0_keep_their_style() {
        // 0.1.0 dropped the hyphen of the gallery picks' ids; such a table gets the
        // built-in it names instead of losing its style.
        let mut doc = doc_with_blocks(vec![
            text_table(&[&["a"]]),
            text_table(&[&["b"]]),
            text_table(&[&["c"]]),
            text_table(&[&["d"]]),
            Block::Paragraph(para("end")),
        ]);
        for (i, id) in [
            "GridTable4Accent1",
            "GridTable5DarkAccent1",
            "ListTable3Accent2",
            "GridTable4-Accent1",
        ]
        .into_iter()
        .enumerate()
        {
            if let Block::Table(t) = std::sync::Arc::make_mut(&mut doc.body.blocks[i]) {
                t.props.style = Some(id.to_owned());
            }
        }
        assert_eq!(doc.repair_table_style_refs(), 4);
        let style = |i: usize| match &*doc.body.blocks[i] {
            Block::Table(t) => t.props.style.clone(),
            _ => None,
        };
        assert_eq!(style(0).as_deref(), Some("GridTable4-Accent1"));
        assert_eq!(style(1).as_deref(), Some("GridTable5Dark-Accent1"));
        assert_eq!(style(2).as_deref(), Some("ListTable3-Accent2"));
        assert_eq!(style(3).as_deref(), Some("GridTable4-Accent1"));
        for id in [
            "GridTable4-Accent1",
            "GridTable5Dark-Accent1",
            "ListTable3-Accent2",
        ] {
            let s = doc.styles.get(id).expect("definition added");
            assert_eq!(s.kind, StyleKind::Table);
        }
        assert!(!doc.has_dangling_table_styles());
    }

    /// A paragraph holding a VML text box (kept verbatim) whose table names `ids`.
    fn text_box_para(ids: &[&str]) -> crate::doc::Paragraph {
        let tables: String = ids
            .iter()
            .map(|id| {
                format!(
                    "<w:tbl><w:tblPr><w:tblStyle w:val=\"{id}\"/><w:tblStylePr w:type=\"x\"/>\
                     <w:tblW w:w=\"0\" w:type=\"auto\"/></w:tblPr><w:tr><w:tc><w:p/></w:tc></w:tr></w:tbl>"
                )
            })
            .collect();
        let mut p = para("box \u{FFFC}");
        p.objects.push(crate::doc::InlineObject::Opaque {
            xml: crate::opaque::OpaqueXml {
                xml: format!(
                    "<w:pict><v:shape><v:textbox><w:txbxContent>{tables}<w:p/></w:txbxContent></v:textbox></v:shape></w:pict>"
                ),
                ns: vec![
                    ("w".into(), crate::template::W_NS.into()),
                    ("v".into(), "urn:schemas-microsoft-com:vml".into()),
                ],
                after: None,
                rel_ids: Vec::new(),
            },
            fallback_image: None,
            anchored: false,
            drawing: Default::default(),
        });
        p.check().expect("a valid paragraph");
        p
    }

    fn opaque_xml(doc: &Document) -> String {
        let p = doc.body.blocks[0].as_paragraph().expect("paragraph");
        match &p.objects[0] {
            crate::doc::InlineObject::Opaque { xml, .. } => xml.xml.clone(),
            _ => panic!("not opaque"),
        }
    }

    #[test]
    fn tables_in_text_boxes_and_comments_are_repaired_too() {
        let mut doc = doc_with_blocks(vec![
            Block::Paragraph(text_box_para(&[
                "GridTable4Accent1",
                "TxbxMissingStyle",
                "TableNormal",
            ])),
            Block::Paragraph(para("end")),
        ]);
        let comments = format!(
            "<?xml version=\"1.0\"?><x:comments xmlns:x=\"{}\"><x:comment x:id=\"0\"><x:tbl><x:tblPr>\
             <x:tblStyle x:val=\"ListTable3Accent2\"/></x:tblPr></x:tbl></x:comment></x:comments>",
            crate::template::W_NS
        );
        std::sync::Arc::make_mut(&mut doc.package)
            .parts
            .push(crate::doc::PassthroughPart {
                name: "word/comments.xml".into(),
                content_type:
                    "application/vnd.openxmlformats-officedocument.wordprocessingml.comments+xml"
                        .into(),
                data: std::sync::Arc::from(comments.into_bytes()),
            });
        assert!(doc.has_dangling_table_styles());
        let before = doc.body.blocks[1].clone();
        assert_eq!(doc.repair_table_style_refs(), 3);
        assert!(!doc.has_dangling_table_styles());
        let xml = opaque_xml(&doc);
        assert!(
            xml.contains("<w:tblStyle w:val=\"GridTable4-Accent1\"/><w:tblStylePr"),
            "{xml}"
        );
        assert!(!xml.contains("TxbxMissingStyle"), "dropped: {xml}");
        assert!(xml.contains("w:val=\"TableNormal\""), "defined: kept");
        assert_eq!(xml.matches("<w:tblStylePr").count(), 3, "{xml}");
        assert!(doc.styles.get("GridTable4-Accent1").is_some());
        let part = std::str::from_utf8(&doc.package.parts[0].data).unwrap();
        assert!(
            part.contains("<x:tblStyle x:val=\"ListTable3-Accent2\"/>"),
            "{part}"
        );
        assert!(doc.styles.get("ListTable3-Accent2").is_some());
        assert!(
            std::sync::Arc::ptr_eq(&before, &doc.body.blocks[1]),
            "untouched blocks are not copied"
        );
        assert_eq!(doc.repair_table_style_refs(), 0);
    }

    #[test]
    fn tbl_style_elements_are_found_exactly() {
        let w = vec!["w".to_owned()];
        let xml = "<w:tblStyleRowBandSize w:val=\"1\"/><w:tblStyle  w:val='A&amp;B' />\
                   <w:tblStyle w:val=\"C\"></w:tblStyle><w:tblStylePr w:val=\"D\"/>";
        let refs = tbl_style_refs(xml, &w);
        let values: Vec<&str> = refs.iter().map(|r| r.value.as_str()).collect();
        assert_eq!(values, ["A&B", "C"]);
        let fixes = vec![
            ("A&B".to_owned(), Some("E-1".to_owned())),
            ("C".to_owned(), None),
        ];
        let (out, n) = fix_xml(xml, &w, &fixes);
        assert_eq!(n, 2);
        assert_eq!(
            out,
            "<w:tblStyleRowBandSize w:val=\"1\"/><w:tblStyle  w:val='E-1' /><w:tblStylePr w:val=\"D\"/>"
        );
        assert_eq!(
            root_w_prefixes(&format!(
                "<r xmlns:a=\"x\" xmlns:ns0='{}'>",
                crate::template::W_NS
            )),
            ["ns0"]
        );
    }
}
