//! Editable Office exports; all document analysis and packaging run in Rust.
use crate::{
    document::{atomic_write, Document},
    exports::tick,
};
use anyhow::{ensure, Context, Result};
use mupdf::{drawing::DrawingItem, Rect, TextPageFlags, TextWord};
use std::{
    collections::BTreeMap,
    io::{Cursor, Read, Write},
    path::Path,
};
use zip::{write::SimpleFileOptions, ZipArchive, ZipWriter};
const MAX_BYTES: usize = 512 * 1024 * 1024;
/// Cap on any one member read from an Office template; the largest bundled part is ~430 KiB.
const MAX_TEMPLATE_PART: u64 = 16 * 1024 * 1024;
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const REL_PACKAGE: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const XML: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>";
const PRESENTATION: &[u8] = include_bytes!("../assets/office/presentation.pptx");
const WORD: &[u8] = include_bytes!("../assets/office/document.docx");
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OfficeFormat {
    Word,
    Excel { one_sheet: bool },
    PowerPoint { dpi: u32 },
}
fn escaped(s: &str) -> String {
    s.chars()
        .filter(|&c| {
            c == '\t' || c == '\n' || c == '\r' || (c >= ' ' && c != '\u{fffe}' && c != '\u{ffff}')
        })
        .collect::<String>()
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}
fn rels(items: &[(String, String, String)]) -> String {
    let mut xml = format!("{XML}<Relationships xmlns=\"{REL_PACKAGE}\">");
    for (id, kind, path) in items {
        xml.push_str(&format!(
            "<Relationship Id=\"{}\" Type=\"{REL}/{}\" Target=\"{}\"/>",
            escaped(id),
            escaped(kind),
            escaped(path)
        ));
    }
    xml.push_str("</Relationships>");
    xml
}
/// Reads one ZIP member, stopping one byte past `limit` so a member that inflates
/// beyond the cap (whatever size its header declares) is refused without being expanded.
fn read_part(part: impl Read, limit: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    part.take(limit.saturating_add(1)).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= limit,
        "ZIP member exceeds {} MiB",
        limit / (1024 * 1024)
    );
    Ok(bytes)
}
struct Package {
    parts: BTreeMap<String, Vec<u8>>,
    bytes: usize,
}
impl Package {
    fn new() -> Self {
        Self {
            parts: BTreeMap::new(),
            bytes: 0,
        }
    }
    fn template(bytes: &[u8]) -> Result<Self> {
        let mut archive = ZipArchive::new(Cursor::new(bytes))?;
        let mut out = Self::new();
        for i in 0..archive.len() {
            let f = archive.by_index(i)?;
            let name = f.name()?.into_owned();
            let bytes = read_part(f, MAX_TEMPLATE_PART)
                .with_context(|| format!("Office template part {name}"))?;
            out.put(&name, bytes)?;
        }
        Ok(out)
    }
    fn put(&mut self, name: &str, bytes: impl AsRef<[u8]>) -> Result<()> {
        let bytes = bytes.as_ref();
        let old = self.parts.get(name).map_or(0, Vec::len);
        ensure!(
            self.bytes - old + bytes.len() <= MAX_BYTES,
            "Office export exceeds 512 MiB"
        );
        self.bytes = self.bytes - old + bytes.len();
        self.parts.insert(name.into(), bytes.to_vec());
        Ok(())
    }
    fn text(&self, name: &str) -> Result<String> {
        Ok(String::from_utf8(
            self.parts
                .get(name)
                .context("Missing Office template part")?
                .clone(),
        )?)
    }
    fn write(self, path: &Path, doc: &Document) -> Result<()> {
        let mut bytes = Cursor::new(Vec::new());
        {
            let mut zip = ZipWriter::new(&mut bytes);
            for (name, content) in self.parts {
                zip.start_file(
                    name,
                    SimpleFileOptions::default()
                        .compression_method(zip::CompressionMethod::Deflated),
                )?;
                zip.write_all(&content)?;
            }
            zip.finish()?;
        }
        ensure!(
            bytes.get_ref().len() <= MAX_BYTES,
            "Office export exceeds 512 MiB"
        );
        doc.validate_export_path(path)?;
        atomic_write(path, &bytes.into_inner())
    }
    fn add_types(&mut self, items: &[(String, String)], png: bool) -> Result<()> {
        let mut types = self.text("[Content_Types].xml")?;
        let mut additions = String::new();
        if png && !types.contains("Extension=\"png\"") {
            additions.push_str("<Default Extension=\"png\" ContentType=\"image/png\"/>");
        }
        for (name, content) in items {
            if !types.contains(&format!("PartName=\"/{name}\"")) {
                additions.push_str(&format!(
                    "<Override PartName=\"/{name}\" ContentType=\"{content}\"/>"
                ));
            }
        }
        types = types.replace("</Types>", &format!("{additions}</Types>"));
        self.put("[Content_Types].xml", types)
    }
}
#[derive(Clone, Debug)]
struct Table {
    bounds: Rect,
    xs: Vec<f32>,
    ys: Vec<f32>,
    cells: Vec<Vec<String>>,
}
fn inside(rect: Rect, x: f32, y: f32) -> bool {
    x >= rect.x0 - 1. && x <= rect.x1 + 1. && y >= rect.y0 - 1. && y <= rect.y1 + 1.
}
fn center(r: Rect) -> (f32, f32) {
    ((r.x0 + r.x1) / 2., (r.y0 + r.y1) / 2.)
}
fn unique(mut values: Vec<f32>) -> Vec<f32> {
    values.sort_by(f32::total_cmp);
    values.dedup_by(|a, b| (*a - *b).abs() < 1.);
    values
}
fn words_text(words: &[&TextWord]) -> String {
    let mut words = words.to_vec();
    words.sort_by(|a, b| {
        a.bounds
            .y0
            .total_cmp(&b.bounds.y0)
            .then(a.bounds.x0.total_cmp(&b.bounds.x0))
    });
    let mut text = String::new();
    let mut last: Option<Rect> = None;
    for word in words {
        if let Some(r) = last {
            text.push(
                if (center(r).1 - center(word.bounds).1).abs() > r.height() * 0.7 {
                    '\n'
                } else {
                    ' '
                },
            );
        }
        text.push_str(&word.text);
        last = Some(word.bounds);
    }
    text
}
fn tables(page: &mupdf::pdf::PdfPage, words: &[TextWord]) -> Result<Vec<Table>> {
    // Detect fully ruled grids. Partial/merged/borderless layouts use the word
    // fallback below rather than inventing a complete table boundary.
    let mut edges = Vec::<Rect>::new();
    fn push(edges: &mut Vec<Rect>, x0: f32, y0: f32, x1: f32, y1: f32) {
        if [x0, y0, x1, y1].iter().all(|v| v.is_finite())
            && ((x1 - x0).abs() < 0.5 || (y1 - y0).abs() < 0.5)
        {
            edges.push(Rect::new(x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)));
        }
    }
    for drawing in page.drawings()? {
        if drawing.color.is_none() {
            continue;
        }
        for item in drawing.items {
            match item {
                DrawingItem::Line(a, b) => push(&mut edges, a.x, a.y, b.x, b.y),
                DrawingItem::Rect { rect: r, .. } => {
                    push(&mut edges, r.x0, r.y0, r.x1, r.y0);
                    push(&mut edges, r.x1, r.y0, r.x1, r.y1);
                    push(&mut edges, r.x1, r.y1, r.x0, r.y1);
                    push(&mut edges, r.x0, r.y1, r.x0, r.y0);
                }
                _ => (),
            }
        }
        if edges.len() > 2048 {
            return Ok(Vec::new());
        }
    }
    let mut groups: Vec<Vec<Rect>> = Vec::new();
    while let Some(edge) = edges.pop() {
        let mut group = vec![edge];
        let mut cursor = 0;
        while cursor < group.len() {
            let a = group[cursor];
            let mut i = 0;
            while i < edges.len() {
                let b = edges[i];
                if a.x0 <= b.x1 + 1. && b.x0 <= a.x1 + 1. && a.y0 <= b.y1 + 1. && b.y0 <= a.y1 + 1.
                {
                    group.push(edges.swap_remove(i));
                } else {
                    i += 1;
                }
            }
            cursor += 1;
        }
        groups.push(group);
    }
    let mut result = Vec::new();
    for group in groups {
        let xs = unique(
            group
                .iter()
                .filter(|r| r.width() < 0.5)
                .map(|r| r.x0)
                .collect(),
        );
        let ys = unique(
            group
                .iter()
                .filter(|r| r.height() < 0.5)
                .map(|r| r.y0)
                .collect(),
        );
        if xs.len() < 3 || ys.len() < 3 || xs.len() * ys.len() > 10_000 {
            continue;
        }
        let bounds = Rect::new(xs[0], ys[0], *xs.last().unwrap(), *ys.last().unwrap());
        let covers = |horizontal: bool, axis: f32, lo: f32, hi: f32| {
            let mut segments = group
                .iter()
                .filter(|r| {
                    if horizontal {
                        r.height() < 0.5 && (r.y0 - axis).abs() < 1.
                    } else {
                        r.width() < 0.5 && (r.x0 - axis).abs() < 1.
                    }
                })
                .map(|r| {
                    if horizontal {
                        (r.x0, r.x1)
                    } else {
                        (r.y0, r.y1)
                    }
                })
                .collect::<Vec<_>>();
            segments.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut end = lo;
            for (a, b) in segments {
                if a > end + 1. {
                    return false;
                }
                end = end.max(b);
            }
            end >= hi - 1.
        };
        if !xs.iter().all(|x| covers(false, *x, bounds.y0, bounds.y1))
            || !ys.iter().all(|y| covers(true, *y, bounds.x0, bounds.x1))
        {
            continue;
        }
        let mut cells = Vec::new();
        for y in ys.windows(2) {
            let mut row = Vec::new();
            for x in xs.windows(2) {
                let content = words
                    .iter()
                    .filter(|w| {
                        let (cx, cy) = center(w.bounds);
                        cx >= x[0] && cx < x[1] && cy >= y[0] && cy < y[1]
                    })
                    .collect::<Vec<_>>();
                row.push(words_text(&content));
            }
            cells.push(row);
        }
        if cells.iter().flatten().any(|c| !c.is_empty()) {
            result.push(Table {
                bounds,
                xs,
                ys,
                cells,
            });
        }
    }
    result.sort_by(|a, b| a.bounds.y0.total_cmp(&b.bounds.y0));
    Ok(result)
}
fn rows(words: &[TextWord]) -> Vec<Vec<String>> {
    let mut ordered = words.iter().collect::<Vec<_>>();
    ordered.sort_by(|a, b| {
        center(a.bounds)
            .1
            .total_cmp(&center(b.bounds).1)
            .then(a.bounds.x0.total_cmp(&b.bounds.x0))
    });
    let mut lines: Vec<Vec<&TextWord>> = Vec::new();
    for word in ordered {
        if let Some(row) = lines.last_mut() {
            let first = row[0];
            if (center(first.bounds).1 - center(word.bounds).1).abs()
                <= first.bounds.height().min(word.bounds.height()) * 0.45
            {
                row.push(word);
                continue;
            }
        }
        lines.push(vec![word]);
    }
    lines
        .into_iter()
        .map(|mut row| {
            row.sort_by(|a, b| a.bounds.x0.total_cmp(&b.bounds.x0));
            let avg = row
                .iter()
                .map(|w| w.bounds.width() / w.text.chars().count().max(1) as f32)
                .sum::<f32>()
                / row.len() as f32;
            let mut cells = vec![String::new()];
            let mut right = None;
            for word in row {
                if right.is_some_and(|x| word.bounds.x0 - x > avg * 2.5) {
                    cells.push(String::new());
                }
                let cell = cells.last_mut().unwrap();
                if !cell.is_empty() {
                    cell.push(' ');
                }
                cell.push_str(&word.text);
                right = Some(word.bounds.x1);
            }
            cells
        })
        .collect()
}
fn col_name(mut col: usize) -> String {
    let mut s = String::new();
    loop {
        s.insert(0, (b'A' + (col % 26) as u8) as char);
        if col < 26 {
            break;
        }
        col = col / 26 - 1;
    }
    s
}
/// A cell becomes a number only when it is unambiguous: an optional minus,
/// digits with commas used strictly as thousands separators (1,234,567), and
/// an optional decimal point. "3,5" or "1,2,3" stay text instead of turning
/// into 35 or 123.
fn numeric(text: &str) -> Option<String> {
    let value = text.trim();
    let unsigned = value.strip_prefix('-').unwrap_or(value);
    let (int, fraction) = match unsigned.split_once('.') {
        Some((int, fraction)) => (int, fraction),
        None => (unsigned, ""),
    };
    if !fraction.chars().all(|c| c.is_ascii_digit())
        || !int.chars().all(|c| c.is_ascii_digit() || c == ',')
    {
        return None;
    }
    if int.contains(',') {
        let mut groups = int.split(',');
        let first = groups.next().unwrap_or_default();
        if first.is_empty() || first.len() > 3 || !groups.all(|g| g.len() == 3) {
            return None;
        }
    }
    let digits = int.chars().chain(fraction.chars()).filter(char::is_ascii_digit).count();
    let plain = value.replace(',', "");
    if digits > 15 || digits == 0 || plain.parse::<f64>().ok().is_none_or(|n| !n.is_finite()) {
        None
    } else {
        Some(plain)
    }
}
impl Document {
    pub fn export_office(
        &self,
        pages: &[usize],
        format: OfficeFormat,
        target: &Path,
        mut progress: impl FnMut(usize, usize) -> bool,
    ) -> Result<()> {
        self.export_selection(pages)?;
        self.validate_export_path(target)?;
        let package = match format {
            OfficeFormat::PowerPoint { dpi } => self.powerpoint(pages, dpi, &mut progress)?,
            OfficeFormat::Excel { one_sheet } => self.excel(pages, one_sheet, &mut progress)?,
            OfficeFormat::Word => self.word(pages, &mut progress)?,
        };
        tick(&mut progress, pages.len(), pages.len())?;
        package.write(target, self)
    }
    fn powerpoint(
        &self,
        pages: &[usize],
        dpi: u32,
        progress: &mut impl FnMut(usize, usize) -> bool,
    ) -> Result<Package> {
        ensure!(
            (36..=1200).contains(&dpi),
            "Resolution must be between 36 and 1200 dpi"
        );
        let mut package = Package::template(PRESENTATION)?;
        let size = self.page_bounds(pages[0])?;
        let w = (size.width() * 12700.).round() as u64;
        let h = (size.height() * 12700.).round() as u64;
        ensure!(
            w > 0 && h > 0 && w <= 51206400 && h <= 51206400,
            "PowerPoint supports slide sizes up to 56 inches"
        );
        let mut ids = String::new();
        let mut relationships = vec![
            (
                "rId1".into(),
                "slideMaster".into(),
                "slideMasters/slideMaster1.xml".into(),
            ),
            (
                "rId2".into(),
                "notesMaster".into(),
                "notesMasters/notesMaster1.xml".into(),
            ),
        ];
        let mut types = Vec::new();
        let notes_template = package.text("ppt/notesSlides/notesSlide1.xml")?;
        for (position, &index) in pages.iter().enumerate() {
            tick(progress, position, pages.len())?;
            let n = position + 1;
            ids.push_str(&format!(
                "<p:sldId id=\"{}\" r:id=\"rId{}\"/>",
                256 + position,
                position + 3
            ));
            relationships.push((
                format!("rId{}", position + 3),
                "slide".into(),
                format!("slides/slide{n}.xml"),
            ));
            let image = self.render_page(index, dpi as f32 / 72.)?;
            package.put(&format!("ppt/media/image{n}.png"), image)?;
            let slide = format!(
                r#"{XML}<p:sld xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="{REL}" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/><a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr><p:pic><p:nvPicPr><p:cNvPr id="2" name="PDF page {}"/><p:cNvPicPr><a:picLocks noChangeAspect="1"/></p:cNvPicPr><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed="rId3"/><a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{w}" cy="{h}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr></p:pic></p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>"#,
                index + 1
            );
            package.put(&format!("ppt/slides/slide{n}.xml"), slide)?;
            package.put(
                &format!("ppt/slides/_rels/slide{n}.xml.rels"),
                rels(&[
                    (
                        "rId1".into(),
                        "slideLayout".into(),
                        "../slideLayouts/slideLayout7.xml".into(),
                    ),
                    (
                        "rId2".into(),
                        "notesSlide".into(),
                        format!("../notesSlides/notesSlide{n}.xml"),
                    ),
                    (
                        "rId3".into(),
                        "image".into(),
                        format!("../media/image{n}.png"),
                    ),
                ]),
            )?;
            package.put(
                &format!("ppt/notesSlides/notesSlide{n}.xml"),
                notes_template.replace("Axentra notes placeholder", &escaped(&self.text(index)?)),
            )?;
            package.put(
                &format!("ppt/notesSlides/_rels/notesSlide{n}.xml.rels"),
                rels(&[
                    (
                        "rId1".into(),
                        "notesMaster".into(),
                        "../notesMasters/notesMaster1.xml".into(),
                    ),
                    (
                        "rId2".into(),
                        "slide".into(),
                        format!("../slides/slide{n}.xml"),
                    ),
                ]),
            )?;
            types.push((
                format!("ppt/slides/slide{n}.xml"),
                "application/vnd.openxmlformats-officedocument.presentationml.slide+xml".into(),
            ));
            types.push((
                format!("ppt/notesSlides/notesSlide{n}.xml"),
                "application/vnd.openxmlformats-officedocument.presentationml.notesSlide+xml"
                    .into(),
            ));
        }
        package.put("ppt/presentation.xml",format!(r#"{XML}<p:presentation xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="{REL}" xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main"><p:sldMasterIdLst><p:sldMasterId id="2147483648" r:id="rId1"/></p:sldMasterIdLst><p:notesMasterIdLst><p:notesMasterId r:id="rId2"/></p:notesMasterIdLst><p:sldIdLst>{ids}</p:sldIdLst><p:sldSz cx="{w}" cy="{h}"/><p:notesSz cx="6858000" cy="9144000"/></p:presentation>"#))?;
        package.put("ppt/_rels/presentation.xml.rels", rels(&relationships))?;
        package.add_types(&types, true)?;
        Ok(package)
    }
    fn excel(
        &self,
        pages: &[usize],
        one_sheet: bool,
        progress: &mut impl FnMut(usize, usize) -> bool,
    ) -> Result<Package> {
        let mut sheets: Vec<(String, Vec<Vec<String>>)> = Vec::new();
        let mut all = Vec::new();
        let analysis = Self::from_bytes(&self.snapshot()?, Some(self.password()))?;
        for (position, &index) in pages.iter().enumerate() {
            tick(progress, position, pages.len())?;
            let mut page = analysis.inner.load_pdf_page(self.check_page(index)?)?;
            page.set_rotation(0)?;
            let words = page.to_text_page(TextPageFlags::empty())?.words();
            ensure!(words.len() <= 1_000_000, "Page has too much text to export");
            let found = tables(&page, &words)?;
            let blocks = if found.is_empty() {
                vec![rows(&words)]
            } else {
                found.into_iter().map(|t| t.cells).collect::<Vec<_>>()
            };
            let count = blocks.len();
            for (number, rows) in blocks.into_iter().enumerate() {
                if rows.is_empty() {
                    continue;
                }
                if one_sheet {
                    if !all.is_empty() {
                        all.push(Vec::new());
                    }
                    all.extend(rows);
                } else {
                    sheets.push((
                        format!(
                            "Page {}{}",
                            index + 1,
                            if count > 1 {
                                format!(" T{}", number + 1)
                            } else {
                                String::new()
                            }
                        ),
                        rows,
                    ));
                }
            }
        }
        if one_sheet {
            sheets.push(("Tables".into(), all));
        }
        if sheets.is_empty() {
            sheets.push(("Empty".into(), Vec::new()));
        }
        let mut package = Package::new();
        let mut names = String::new();
        let mut relationships = Vec::new();
        let mut types = String::new();
        for (position, (name, rows)) in sheets.iter().enumerate() {
            let n = position + 1;
            ensure!(rows.len() <= 1_048_576, "Excel sheet exceeds its row limit");
            let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
            ensure!(cols <= 16_384, "Excel sheet exceeds its column limit");
            names.push_str(&format!(
                "<sheet name=\"{}\" sheetId=\"{n}\" r:id=\"rId{n}\"/>",
                escaped(name)
            ));
            relationships.push((
                format!("rId{n}"),
                "worksheet".into(),
                format!("worksheets/sheet{n}.xml"),
            ));
            types.push_str(&format!("<Override PartName=\"/xl/worksheets/sheet{n}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>"));
            let mut body = String::new();
            let mut columns = String::new();
            for c in 0..cols {
                let width = (rows
                    .iter()
                    .filter_map(|row| row.get(c))
                    .map(|s| s.chars().count())
                    .max()
                    .unwrap_or(8)
                    + 2)
                .clamp(8, 60);
                columns.push_str(&format!(
                    "<col min=\"{}\" max=\"{}\" width=\"{width}\" customWidth=\"1\"/>",
                    c + 1,
                    c + 1
                ));
            }
            for (r, row) in rows.iter().enumerate() {
                body.push_str(&format!("<row r=\"{}\">", r + 1));
                for (c, text) in row.iter().enumerate() {
                    ensure!(
                        text.chars().count() <= 32_767,
                        "Cell text exceeds Excel's 32,767 character limit"
                    );
                    let reference = format!("{}{}", col_name(c), r + 1);
                    if let Some(number) = numeric(text) {
                        body.push_str(&format!("<c r=\"{reference}\" t=\"n\"><v>{number}</v></c>"));
                    } else {
                        body.push_str(&format!("<c r=\"{reference}\" t=\"inlineStr\"><is><t xml:space=\"preserve\">{}</t></is></c>",escaped(text)));
                    }
                }
                body.push_str("</row>");
                ensure!(
                    body.len() <= MAX_BYTES,
                    "Worksheet exceeds export size limit"
                );
            }
            package.put(&format!("xl/worksheets/sheet{n}.xml"),format!("{XML}<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><cols>{columns}</cols><sheetData>{body}</sheetData></worksheet>"))?;
        }
        package.put(
            "_rels/.rels",
            rels(&[(
                "rId1".into(),
                "officeDocument".into(),
                "xl/workbook.xml".into(),
            )]),
        )?;
        package.put("xl/_rels/workbook.xml.rels", rels(&relationships))?;
        package.put("xl/workbook.xml",format!("{XML}<workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"{REL}\"><sheets>{names}</sheets></workbook>"))?;
        package.put("[Content_Types].xml",format!("{XML}<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/>{types}</Types>"))?;
        Ok(package)
    }
}
fn section(width: f32, height: f32) -> String {
    format!("<w:sectPr><w:type w:val=\"nextPage\"/><w:pgSz w:w=\"{}\" w:h=\"{}\"/><w:pgMar w:top=\"0\" w:right=\"0\" w:bottom=\"0\" w:left=\"0\" w:header=\"0\" w:footer=\"0\" w:gutter=\"0\"/></w:sectPr>",(width*20.).round() as u32,(height*20.).round() as u32)
}
fn plain_run(text: &str, size: f32) -> String {
    format!(
        "<w:r><w:rPr><w:rFonts w:ascii=\"Arial\" w:hAnsi=\"Arial\"/><w:sz w:val=\"{}\"/></w:rPr><w:t xml:space=\"preserve\">{}</w:t></w:r>",
        (size * 2.).round().clamp(2., 3276.) as u32,
        escaped(text)
    )
}
impl Document {
    fn word(
        &self,
        pages: &[usize],
        progress: &mut impl FnMut(usize, usize) -> bool,
    ) -> Result<Package> {
        let mut package = Package::template(WORD)?;
        let mut body = String::new();
        let mut relationships = package.text("word/_rels/document.xml.rels")?;
        let mut image_no = 0;
        let analysis = Self::from_bytes(&self.snapshot()?, Some(self.password()))?;
        for (position, &index) in pages.iter().enumerate() {
            tick(progress, position, pages.len())?;
            let mut page = analysis.inner.load_pdf_page(self.check_page(index)?)?;
            page.set_rotation(0)?;
            let bounds = page.bounds()?;
            ensure!(
                bounds.width() <= 1584. && bounds.height() <= 1584.,
                "Word supports page sizes up to 22 inches"
            );
            let text = page.to_text_page(
                TextPageFlags::PRESERVE_IMAGES | TextPageFlags::PRESERVE_WHITESPACE,
            )?;
            let words = text.words();
            ensure!(words.len() <= 1_000_000, "Page has too much text to export");
            let found = tables(&page, &words)?;
            let mut items: Vec<(Rect, String)> = Vec::new();
            for table in &found {
                let width = (table.bounds.width() * 20.).round() as u32;
                let mut xml=format!("<w:tbl><w:tblPr><w:tblW w:w=\"{width}\" w:type=\"dxa\"/><w:tblInd w:w=\"{}\" w:type=\"dxa\"/><w:tblBorders>",((table.bounds.x0+4.)*20.).max(0.).round() as u32);
                for edge in ["top", "left", "bottom", "right", "insideH", "insideV"] {
                    xml.push_str(&format!(
                        "<w:{edge} w:val=\"single\" w:sz=\"4\" w:color=\"000000\"/>"
                    ));
                }
                xml.push_str("</w:tblBorders><w:tblCellMar><w:top w:w=\"0\" w:type=\"dxa\"/><w:left w:w=\"80\" w:type=\"dxa\"/><w:bottom w:w=\"0\" w:type=\"dxa\"/><w:right w:w=\"80\" w:type=\"dxa\"/></w:tblCellMar><w:tblLayout w:type=\"fixed\"/></w:tblPr><w:tblGrid>");
                for x in table.xs.windows(2) {
                    xml.push_str(&format!(
                        "<w:gridCol w:w=\"{}\"/>",
                        ((x[1] - x[0]) * 20.).round() as u32
                    ));
                }
                xml.push_str("</w:tblGrid>");
                for (r, row) in table.cells.iter().enumerate() {
                    xml.push_str(&format!(
                        "<w:tr><w:trPr><w:trHeight w:val=\"{}\" w:hRule=\"atLeast\"/></w:trPr>",
                        ((table.ys[r + 1] - table.ys[r]) * 20.).round() as u32
                    ));
                    for (c, cell) in row.iter().enumerate() {
                        xml.push_str(&format!(
                            "<w:tc><w:tcPr><w:tcW w:w=\"{}\" w:type=\"dxa\"/><w:vAlign w:val=\"center\"/></w:tcPr>",
                            ((table.xs[c + 1] - table.xs[c]) * 20.).round() as u32
                        ));
                        for line in cell.split('\n') {
                            xml.push_str(&format!(
                                "<w:p><w:pPr><w:spacing w:after=\"0\"/></w:pPr>{}</w:p>",
                                plain_run(line, 11.)
                            ));
                        }
                        xml.push_str("</w:tc>");
                    }
                    xml.push_str("</w:tr>");
                }
                xml.push_str("</w:tbl>");
                items.push((table.bounds, xml));
            }
            for block in text.blocks() {
                if let Some(image) = block.image() {
                    ensure!(
                        u64::from(image.width()) * u64::from(image.height()) <= 32_000_000,
                        "Embedded image exceeds 32 megapixels"
                    );
                    let mut png = Vec::new();
                    image.to_png_buffer()?.read_to_end(&mut png)?;
                    image_no += 1;
                    package.put(&format!("word/media/image{image_no}.png"), png)?;
                    relationships=relationships.replace("</Relationships>",&format!("<Relationship Id=\"axentraImage{image_no}\" Type=\"{REL}/image\" Target=\"media/image{image_no}.png\"/></Relationships>"));
                    let r = block.bounds();
                    let w = (r.width() * 12700.).round().max(1.) as u64;
                    let h = (r.height() * 12700.).round().max(1.) as u64;
                    items.push((r,format!(r#"<w:p><w:pPr><w:spacing w:before="0" w:after="0"/><w:ind w:left="{}"/></w:pPr><w:r><w:drawing><wp:inline distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{w}" cy="{h}"/><wp:docPr id="{image_no}" name="PDF image {image_no}"/><a:graphic xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:nvPicPr><pic:cNvPr id="{image_no}" name="Image {image_no}"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="axentraImage{image_no}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{w}" cy="{h}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"#,(r.x0*20.).max(0.).round() as u32)));
                }
                for line in block.lines() {
                    let rect = line.bounds();
                    let (cx, cy) = center(rect);
                    if found.iter().any(|table| inside(table.bounds, cx, cy)) {
                        continue;
                    }
                    let mut runs = String::new();
                    let mut current = String::new();
                    let mut style = String::new();
                    for ch in line.chars() {
                        let Some(value) = ch.char() else {
                            continue;
                        };
                        let font = ch.font();
                        let font = font.as_ref().map(|f| f.name()).unwrap_or("Arial");
                        let font = font.split_once('+').map_or(font, |(_, name)| name);
                        let family = if font.starts_with("Helvetica") {
                            "Arial"
                        } else if font.starts_with("Times") {
                            "Times New Roman"
                        } else if font.starts_with("Courier") {
                            "Courier New"
                        } else {
                            font
                        };
                        let bold = ch.flags().contains(mupdf::TextCharFlags::BOLD)
                            || font.to_ascii_lowercase().contains("bold");
                        let italic = font.to_ascii_lowercase().contains("italic")
                            || font.to_ascii_lowercase().contains("oblique");
                        let next=format!("<w:rFonts w:ascii=\"{}\" w:hAnsi=\"{}\" w:eastAsia=\"{}\"/><w:sz w:val=\"{}\"/><w:color w:val=\"{:06X}\"/>{}{}",escaped(family),escaped(family),escaped(family),(ch.size()*2.).round().clamp(2.,3276.) as u32,ch.argb()&0xffffff,if bold{"<w:b/>"}else{""},if italic{"<w:i/>"}else{""});
                        if next != style && !current.is_empty() {
                            runs.push_str(&format!("<w:r><w:rPr>{style}</w:rPr><w:t xml:space=\"preserve\">{}</w:t></w:r>",escaped(&current)));
                            current.clear();
                        }
                        style = next;
                        current.push(value);
                    }
                    if !current.is_empty() {
                        runs.push_str(&format!(
                            "<w:r><w:rPr>{style}</w:rPr><w:t xml:space=\"preserve\">{}</w:t></w:r>",
                            escaped(&current)
                        ));
                    }
                    if !runs.is_empty() {
                        items.push((rect,format!("<w:p><w:pPr><w:spacing w:before=\"0\" w:after=\"0\" w:line=\"{}\" w:lineRule=\"exact\"/><w:ind w:left=\"{}\"/></w:pPr>{runs}</w:p>",(rect.height()*20.).max(20.).round() as u32,(rect.x0*20.).max(0.).round() as u32)));
                    }
                }
            }
            items.sort_by(|a, b| a.0.y0.total_cmp(&b.0.y0).then(a.0.x0.total_cmp(&b.0.x0)));
            let mut bottom = 0.;
            for (rect, xml) in items {
                let gap = (rect.y0 - bottom).max(0.);
                if gap > 1. {
                    body.push_str(&format!("<w:p><w:pPr><w:spacing w:before=\"0\" w:after=\"0\" w:line=\"{}\" w:lineRule=\"exact\"/></w:pPr><w:r><w:rPr><w:sz w:val=\"2\"/></w:rPr><w:t></w:t></w:r></w:p>",(gap*20.).round() as u32));
                }
                body.push_str(&xml);
                bottom = bottom.max(rect.y1);
            }
            let section = section(bounds.width(), bounds.height());
            if position + 1 == pages.len() {
                body.push_str(&section);
            } else {
                body.push_str(&format!("<w:p><w:pPr><w:spacing w:before=\"0\" w:after=\"0\" w:line=\"1\" w:lineRule=\"exact\"/>{section}</w:pPr></w:p>"));
            }
            ensure!(
                body.len() <= MAX_BYTES,
                "Word document exceeds export limit"
            );
        }
        package.put("word/document.xml",format!("{XML}<w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" xmlns:r=\"{REL}\" xmlns:wp=\"http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing\"><w:body>{body}</w:body></w:document>"))?;
        package.put("word/_rels/document.xml.rels", relationships)?;
        package.add_types(&[], image_no > 0)?;
        Ok(package)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn numbers_use_commas_only_as_thousands_separators() {
        assert_eq!(numeric("1,234,567.5").as_deref(), Some("1234567.5"));
        assert_eq!(numeric(" -42 ").as_deref(), Some("-42"));
        assert_eq!(numeric("0.25").as_deref(), Some("0.25"));
        assert_eq!(numeric("999").as_deref(), Some("999"));
        for text in ["3,5", "1,2,3", "12,34", ",123", "1,234.5,6", "1.2.3", "--1", "-", "", "1,0000", "1e5"] {
            assert_eq!(numeric(text), None, "{text:?} must stay text");
        }
    }
    use crate::{
        exports::Cancelled,
        security::{SecurityMethod, SecuritySettings},
    };
    use mupdf::pdf::Permission;
    use std::fs;
    const FIXTURE: &[u8] = include_bytes!("../../tests/fixtures/office/export-table.pdf");
    fn xml(path: &Path, part: &str) -> Result<String> {
        let mut zip = ZipArchive::new(fs::File::open(path)?)?;
        let bytes = read_part(zip.by_name(part)?, MAX_BYTES as u64)?;
        Ok(String::from_utf8(bytes)?)
    }
    fn check_xml(path: &Path) -> Result<()> {
        let mut zip = ZipArchive::new(fs::File::open(path)?)?;
        for i in 0..zip.len() {
            let file = zip.by_index(i)?;
            let name = file.name()?.into_owned();
            if name.ends_with(".xml") || name.ends_with(".rels") {
                let text = String::from_utf8(read_part(file, MAX_BYTES as u64)?)?;
                roxmltree::Document::parse(&text)
                    .with_context(|| format!("Invalid XML in {name}"))?;
            }
        }
        Ok(())
    }
    fn deflated_template(part_len: usize) -> Result<Vec<u8>> {
        let mut bytes = Cursor::new(Vec::new());
        {
            let mut zip = ZipWriter::new(&mut bytes);
            zip.start_file(
                "word/big.xml",
                SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
            )?;
            let chunk = vec![b' '; 1024 * 1024];
            let mut left = part_len;
            while left > 0 {
                let n = left.min(chunk.len());
                zip.write_all(&chunk[..n])?;
                left -= n;
            }
            zip.finish()?;
        }
        Ok(bytes.into_inner())
    }
    #[test]
    fn office_template_parts_are_size_limited_while_reading() -> Result<()> {
        const CAP: usize = 16 * 1024 * 1024;
        assert_eq!(CAP as u64, MAX_TEMPLATE_PART);
        // A tiny deflated member that inflates one byte past the cap is refused.
        let bomb = deflated_template(CAP + 1)?;
        assert!(bomb.len() < 256 * 1024, "fixture should be small on disk");
        let error = match Package::template(&bomb) {
            Ok(_) => anyhow::bail!("oversized template part was accepted"),
            Err(error) => format!("{error:#}"),
        };
        assert!(error.contains("exceeds"), "{error}");
        // A member exactly at the cap still loads, as do the bundled templates.
        let at_cap = Package::template(&deflated_template(CAP)?)?;
        assert_eq!(at_cap.parts["word/big.xml"].len(), CAP);
        Package::template(WORD)?;
        Package::template(PRESENTATION)?;
        Ok(())
    }
    #[test]
    fn office_exports_retain_editable_tables_numbers_images_and_notes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut doc = Document::from_bytes(FIXTURE, None)?;
        doc.rotate_page(0, 90)?;
        let before = doc.snapshot()?;
        for (format, name) in [
            (OfficeFormat::Word, "report.docx"),
            (OfficeFormat::Excel { one_sheet: false }, "report.xlsx"),
            (OfficeFormat::PowerPoint { dpi: 72 }, "report.pptx"),
        ] {
            doc.export_office(&[0, 1], format, &dir.path().join(name), |_, _| true)?;
            check_xml(&dir.path().join(name))?;
        }
        let word = xml(&dir.path().join("report.docx"), "word/document.xml")?;
        assert!(
            word.contains("Quarterly")
                && word.contains("<w:tbl>")
                && word.contains("1,350")
                && word.contains("w:drawing")
        );
        let sheet = xml(&dir.path().join("report.xlsx"), "xl/worksheets/sheet1.xml")?;
        assert!(
            sheet.contains("<v>1350</v>")
                && sheet.contains("North")
                && !sheet.contains("Quarterly")
        );
        let sheet = xml(&dir.path().join("report.xlsx"), "xl/worksheets/sheet2.xml")?;
        assert!(sheet.contains("=1+1") && !sheet.contains("<f>"));
        assert!(
            sheet.contains("01234567890123456789") && !sheet.contains("<v>01234567890123456789")
        );
        let notes = xml(
            &dir.path().join("report.pptx"),
            "ppt/notesSlides/notesSlide2.xml",
        )?;
        assert!(notes.contains("Second page body &amp; &lt;literal&gt;"));
        doc.export_office(
            &[1],
            OfficeFormat::PowerPoint { dpi: 72 },
            &dir.path().join("selected.pptx"),
            |_, _| true,
        )?;
        assert!(!xml(
            &dir.path().join("selected.pptx"),
            "ppt/notesSlides/notesSlide1.xml"
        )?
        .contains("Quarterly"));
        assert_eq!(&*before, &*doc.snapshot()?);
        Ok(())
    }
    #[test]
    fn office_exports_unicode_single_sheet_and_empty_pages() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let doc = Document::from_plain_text("Résumé 文書 & <literal>")?;
        for (format, name) in [
            (OfficeFormat::Word, "unicode.docx"),
            (OfficeFormat::Excel { one_sheet: true }, "unicode.xlsx"),
            (OfficeFormat::PowerPoint { dpi: 36 }, "unicode.pptx"),
        ] {
            doc.export_office(&[0], format, &dir.path().join(name), |_, _| true)?;
            check_xml(&dir.path().join(name))?;
        }
        assert!(xml(&dir.path().join("unicode.docx"), "word/document.xml")?.contains("文書"));
        assert!(
            xml(&dir.path().join("unicode.xlsx"), "xl/worksheets/sheet1.xml")?.contains("文書")
        );
        assert!(xml(
            &dir.path().join("unicode.pptx"),
            "ppt/notesSlides/notesSlide1.xml"
        )?
        .contains("文書"));
        let doc = Document::from_bytes(FIXTURE, None)?;
        let path = dir.path().join("single.xlsx");
        doc.export_office(
            &[0, 1],
            OfficeFormat::Excel { one_sheet: true },
            &path,
            |_, _| true,
        )?;
        let sheet = xml(&path, "xl/worksheets/sheet1.xml")?;
        assert!(sheet.contains("North") && sheet.contains("Second"));
        let blank = Document::blank()?;
        blank.export_office(
            &[0],
            OfficeFormat::Excel { one_sheet: false },
            &path,
            |_, _| true,
        )?;
        assert!(xml(&path, "xl/workbook.xml")?.contains("name=\"Empty\""));
        Ok(())
    }
    #[test]
    fn office_exports_cancel_restrict_and_protect_originals() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut doc = Document::from_bytes(FIXTURE, None)?;
        let source = dir.path().join("source.pdf");
        doc.save(&source)?;
        let before = fs::read(&source)?;
        let target = dir.path().join("existing.office");
        for format in [
            OfficeFormat::Word,
            OfficeFormat::Excel { one_sheet: false },
            OfficeFormat::PowerPoint { dpi: 72 },
        ] {
            fs::write(&target, b"original")?;
            assert!(doc
                .export_office(&[0, 1], format, &target, |done, _| done < 1)
                .unwrap_err()
                .is::<Cancelled>());
            assert_eq!(fs::read(&target)?, b"original");
            assert!(doc
                .export_office(&[0], format, &source, |_, _| true)
                .is_err());
            assert!(doc
                .export_office(&[0, 0], format, &target, |_, _| true)
                .is_err());
        }
        assert_eq!(fs::read(&source)?, before);
        doc.set_security(&SecuritySettings {
            method: SecurityMethod::Aes256,
            open_password: zeroize::Zeroizing::new("reader".into()),
            permissions_password: zeroize::Zeroizing::new("owner".into()),
            permissions: Permission::PRINT,
        })?;
        let restricted = Document::from_bytes(&doc.snapshot()?, Some("reader"))?;
        for format in [
            OfficeFormat::Word,
            OfficeFormat::Excel { one_sheet: false },
            OfficeFormat::PowerPoint { dpi: 72 },
        ] {
            assert!(restricted
                .export_office(&[0], format, &target, |_, _| true)
                .is_err());
        }
        assert_eq!(fs::read(&target)?, b"original");
        Ok(())
    }
    #[test]
    #[ignore = "Requires native LibreOffice Writer, Calc and Impress"]
    fn office_exports_open_in_libreoffice() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let doc = Document::from_bytes(FIXTURE, None)?;
        for (format, name, needle) in [
            (OfficeFormat::Word, "report.docx", "Quarterly"),
            (
                OfficeFormat::Excel { one_sheet: false },
                "report.xlsx",
                "North",
            ),
            (OfficeFormat::PowerPoint { dpi: 72 }, "report.pptx", ""),
        ] {
            let path = dir.path().join(name);
            doc.export_office(&[0, 1], format, &path, |_, _| true)?;
            let imported = Document::from_office_file(&path, || true)?;
            assert!(imported.page_count()? >= 2);
            if !needle.is_empty() {
                assert!(
                    (0..imported.page_count()?).any(|i| imported.text(i).unwrap().contains(needle)),
                    "Missing {needle} in {name}"
                );
            } else {
                assert_eq!(imported.page_count()?, 2);
                assert!(!imported.render_page(0, 1.)?.is_empty());
            }
        }
        Ok(())
    }
}
