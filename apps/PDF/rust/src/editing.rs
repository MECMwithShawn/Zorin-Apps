//! Existing page text is removed only after a complete replacement has been
//! laid out. User redaction annotations remain pending and unchanged.
use crate::document::{Document, Operation};
use anyhow::{ensure, Context, Result};
use mupdf::{
    pdf::{PdfDocument, PdfObject, PdfRedactImageMethod, PdfRedactOptions},
    shape::{PdfColor, Shape, TextOptions},
    Font, Point, Rect, TextCharFlags, TextPageFlags,
};
use std::collections::BTreeMap;

pub const FONT_CHOICES: [(&str, &str); 8] = [
    ("Helvetica", "helv"),
    ("Helvetica Bold", "hebo"),
    ("Helvetica Italic", "heit"),
    ("Times", "tiro"),
    ("Times Bold", "tibo"),
    ("Times Italic", "tiit"),
    ("Courier", "cour"),
    ("Courier Bold", "cobo"),
];

#[derive(Clone, Debug, PartialEq)]
pub struct TextStyle {
    pub font: String,
    pub size: f32,
    pub color: u32,
    base: String,
}
#[derive(Clone, Debug, PartialEq)]
pub struct TextFrame {
    pub page: usize,
    pub rect: Rect,
    pub display_rect: Rect,
    pub text: String,
    pub style: TextStyle,
    pub editable: bool,
    styles: Vec<TextStyle>,
    glyphs: Vec<Rect>,
    baselines: Vec<f32>,
    rotation: i32,
}
impl TextFrame {
    pub fn line_pitch(&self) -> f32 {
        if self.baselines.len() > 1 {
            self.baselines[1] - self.baselines[0]
        } else {
            self.style.size * 1.2
        }
    }
}
#[derive(Default, Clone, Debug)]
pub struct TextFormat {
    pub font: Option<String>,
    pub size: Option<f32>,
    pub color: Option<u32>,
    /// 0 left, 1 center, 2 right, 3 justify; None retains the original left edge.
    pub alignment: Option<usize>,
}
fn union(a: Rect, b: Rect) -> Rect {
    Rect::new(
        a.x0.min(b.x0),
        a.y0.min(b.y0),
        a.x1.max(b.x1),
        a.y1.max(b.y1),
    )
}
fn overlaps(a: Rect, b: Rect) -> bool {
    a.x0 < b.x1 && a.x1 > b.x0 && a.y0 < b.y1 && a.y1 > b.y0
}
fn base_font(font: &Font) -> String {
    let name = font.name().to_lowercase();
    let mono = font.is_monospaced() || name.contains("courier") || name.contains("mono");
    let serif = !mono
        && (name.contains("times")
            || name.contains("roman")
            || (font.is_serif()
                && !["sans", "arial", "helvetica", "calibri", "segoe"]
                    .iter()
                    .any(|s| name.contains(s))));
    let bold = font.is_bold() || name.contains("bold");
    let italic = font.is_italic() || name.contains("italic") || name.contains("oblique");
    match (mono, serif, bold, italic) {
        (true, _, false, false) => "cour",
        (true, _, true, false) => "cobo",
        (true, _, false, true) => "coit",
        (true, _, true, true) => "cobi",
        (_, true, false, false) => "tiro",
        (_, true, true, false) => "tibo",
        (_, true, false, true) => "tiit",
        (_, true, true, true) => "tibi",
        (_, _, false, false) => "helv",
        (_, _, true, false) => "hebo",
        (_, _, false, true) => "heit",
        (_, _, true, true) => "hebi",
    }
    .into()
}
fn collect(doc: &PdfDocument, index: usize) -> Result<Vec<TextFrame>> {
    let mut page = doc.load_pdf_page(index as i32)?;
    let rotation = page.rotation()?;
    let display = page.ctm()?;
    page.set_rotation(0)?;
    let mut to_display = page
        .ctm()?
        .invert()
        .context("Invalid page transformation")?;
    to_display.concat(display);
    let text = page.to_text_page(TextPageFlags::empty())?;
    let mut frames = Vec::new();
    let mut total = 0usize;
    for block in text.blocks() {
        let start = frames.len();
        for line in block.lines() {
            let mut chars = String::new();
            let mut styles = Vec::new();
            let mut glyphs = Vec::new();
            let mut baseline = 0.;
            let mut editable = true;
            for ch in line.chars() {
                total += 1;
                ensure!(
                    total <= 500_000,
                    "This page has too much text to edit at once"
                );
                let c = ch.char().unwrap_or('\u{fffd}');
                let font = ch.font().context("This text has no font information")?;
                let quad = ch.quad();
                editable &= (quad.ur.y - quad.ul.y).abs() < 0.1
                    && quad.ur.x >= quad.ul.x
                    && ch.argb() >> 24 != 0
                    && c != '\u{fffd}'
                    && !c.is_control()
                    && !ch
                        .flags()
                        .intersects(TextCharFlags::UNICODE_IS_CID | TextCharFlags::UNICODE_IS_GID);
                if chars.is_empty() {
                    baseline = ch.origin().y;
                }
                chars.push(c);
                styles.push(TextStyle {
                    font: font.name().into(),
                    size: ch.size(),
                    color: ch.argb() & 0xffffff,
                    base: base_font(&font),
                });
                glyphs.push(Rect::new(
                    quad.ul.x.min(quad.ll.x),
                    quad.ul.y.min(quad.ur.y),
                    quad.ur.x.max(quad.lr.x),
                    quad.ll.y.max(quad.lr.y),
                ));
            }
            if chars.trim().is_empty() {
                continue;
            }
            let rect = line.bounds();
            let mut frame = TextFrame {
                page: index,
                rect,
                display_rect: rect.transform(&to_display),
                text: chars,
                style: styles[0].clone(),
                editable,
                styles,
                glyphs,
                baselines: vec![baseline],
                rotation,
            };
            // MuPDF can put several table cells in one block. Only join vertically
            // adjacent lines which overlap horizontally; columns stay independent.
            let previous = frames[start..].iter_mut().rev().find(|f: &&mut TextFrame| {
                f.editable
                    && frame.editable
                    && rect.y0 > f.rect.y0 + f.style.size * 0.4
                    && rect.y0 - f.rect.y1 < f.style.size * 0.9
                    && rect.x0 < f.rect.x1
                    && rect.x1 > f.rect.x0
            });
            if let Some(previous) = previous {
                previous.text.push('\n');
                previous
                    .styles
                    .push(previous.styles.last().unwrap().clone());
                previous.text.push_str(&frame.text);
                previous.styles.append(&mut frame.styles);
                previous.glyphs.append(&mut frame.glyphs);
                previous.baselines.push(baseline);
                previous.rect = union(previous.rect, rect);
                previous.display_rect = previous.rect.transform(&to_display);
            } else {
                frames.push(frame)
            }
        }
    }
    Ok(frames)
}

fn key(name: &str) -> String {
    name.rsplit('+')
        .next()
        .unwrap_or(name)
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect::<String>()
        .trim_end_matches("regular")
        .into()
}
fn canonical(name: &str) -> &str {
    match name {
        "helv" => "Helvetica",
        "hebo" => "Helvetica-Bold",
        "heit" => "Helvetica-Oblique",
        "hebi" => "Helvetica-BoldOblique",
        "tiro" => "Times-Roman",
        "tibo" => "Times-Bold",
        "tiit" => "Times-Italic",
        "tibi" => "Times-BoldItalic",
        "cour" => "Courier",
        "cobo" => "Courier-Bold",
        "coit" => "Courier-Oblique",
        "cobi" => "Courier-BoldOblique",
        _ => name,
    }
}
fn embedded_fonts(
    resources: PdfObject,
    depth: usize,
    found: &mut BTreeMap<String, Vec<u8>>,
    visited: &mut Vec<i32>,
) -> Result<()> {
    ensure!(depth < 32, "PDF font resources are nested too deeply");
    if let Some(fonts) = resources.get_dict("Font")? {
        for entry in fonts.dict_iter()? {
            let (_, font) = entry?;
            let name = font
                .get_dict("BaseFont")?
                .map(|v| v.as_name())
                .transpose()?
                .unwrap_or_default();
            let mut descendant = font;
            if let Some(children) = descendant.get_dict("DescendantFonts")? {
                if let Some(child) = children.get_array(0)? {
                    descendant = child
                }
            }
            let descendant_name = descendant
                .get_dict("BaseFont")?
                .map(|v| v.as_name())
                .transpose()?
                .unwrap_or_default();
            if let Some(descriptor) = descendant.get_dict("FontDescriptor")? {
                for field in ["FontFile2", "FontFile3", "FontFile"] {
                    if let Some(stream) = descriptor.get_dict(field)? {
                        let bytes = stream.read_stream()?;
                        ensure!(
                            bytes.len() <= 32 * 1024 * 1024,
                            "Embedded font exceeds the editing limit"
                        );
                        found.insert(
                            key(&String::from_utf8_lossy(&descendant_name)),
                            bytes.clone(),
                        );
                        found.insert(key(&String::from_utf8_lossy(&name)), bytes);
                        break;
                    }
                }
            }
        }
    }
    if let Some(objects) = resources.get_dict("XObject")? {
        for entry in objects.dict_iter()? {
            let (_, object) = entry?;
            let xref = object.as_indirect()?;
            if xref > 0 && visited.contains(&xref) {
                continue;
            }
            visited.push(xref);
            ensure!(visited.len() < 4096, "Too many font resource objects");
            if let Some(resources) = object.get_dict("Resources")? {
                embedded_fonts(resources, depth + 1, found, visited)?
            }
        }
    }
    Ok(())
}
struct Face {
    name: String,
    bytes: Option<Vec<u8>>,
    font: Font,
}
fn covers(font: &Font, text: &str) -> bool {
    text.chars()
        .filter(|c| !c.is_whitespace())
        .all(|c| font.encode_character(c as i32).is_ok_and(|g| g > 0))
}
fn faces(
    doc: &PdfDocument,
    frame: &TextFrame,
    text: &str,
    format: &TextFormat,
) -> Result<BTreeMap<String, Face>> {
    let mut embedded = BTreeMap::new();
    embedded_fonts(
        doc.load_pdf_page(frame.page as i32)?.resources()?,
        0,
        &mut embedded,
        &mut Vec::new(),
    )?;
    let mut out = BTreeMap::new();
    let mapped = map_styles(frame, text);
    for style in &frame.styles {
        if out.contains_key(&style.font) {
            continue;
        }
        let text: String = text
            .chars()
            .zip(&mapped)
            .filter(|(_, s)| s.font == style.font)
            .map(|(c, _)| c)
            .collect();
        let data = if format.font.is_none() {
            embedded.get(&key(&style.font))
        } else {
            None
        };
        let original = data
            .and_then(|bytes| Font::from_bytes(&style.font, bytes).ok())
            .filter(|font| covers(font, &text));
        let face = if let Some(font) = original {
            Face {
                name: format!("AxEdit{}", out.len()),
                bytes: data.cloned(),
                font,
            }
        } else {
            let name = format.font.as_deref().unwrap_or(&style.base);
            let font = Font::new(canonical(name))?;
            ensure!(text.chars().all(|c|c as u32<=255) && covers(&font,&text),"The original and selected standard fonts cannot display all of this text. Choose text supported by the embedded font.");
            Face {
                name: name.into(),
                bytes: None,
                font,
            }
        };
        out.insert(style.font.clone(), face);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    fn fixture(name: &str) -> Document {
        Document::open(
            &Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/editing")
                .join(name),
            None,
        )
        .unwrap()
    }
    fn frame(doc: &Document, page: usize, needle: &str) -> TextFrame {
        doc.text_frames(page)
            .unwrap()
            .into_iter()
            .find(|f| f.text.contains(needle))
            .unwrap()
    }
    fn marks(doc: &Document) -> Vec<String> {
        let mut out = Vec::new();
        for i in 0..doc.page_count().unwrap() {
            let p = doc.inner.load_pdf_page(i as i32).unwrap();
            if let Some(a) = p.object().get_dict("Annots").unwrap() {
                for a in a.array_iter().unwrap() {
                    let a = a.unwrap();
                    if a.get_dict("Subtype")
                        .unwrap()
                        .is_some_and(|v| v.as_name().unwrap() == b"Redact")
                    {
                        out.push(format!("{i}:{}", a.resolve().unwrap().unwrap()));
                    }
                }
            }
        }
        out
    }
    #[test]
    fn text_edit_preserves_pending_marks_and_unrelated_contents() {
        for filename in ["marked.pdf", "inline-mark.pdf"] {
            for page in 0..2 {
                let mut doc = fixture(filename);
                let before = doc.snapshot().unwrap();
                let pending = marks(&doc);
                let target = if page == 0 {
                    "Edit this"
                } else {
                    "Second page edit"
                };
                let selected = frame(&doc, page, target);
                doc.replace_text_frame(&selected, "Edited normally", &TextFormat::default())
                    .unwrap();
                assert_eq!(marks(&doc), pending);
                assert!(doc.text(page).unwrap().contains("Edited normally"));
                assert!(!doc.text(page).unwrap().contains(target));
                assert!(doc.text(0).unwrap().contains("AUDIT SECRET"));
                assert!(doc.text(1).unwrap().contains("Second page secret"));
                let p = doc.inner.load_pdf_page(0).unwrap();
                assert!(!p.images().unwrap().is_empty());
                assert!(!p.drawings().unwrap().is_empty());
                doc.undo().unwrap();
                assert_eq!(*doc.snapshot().unwrap(), *before);
                doc.redo().unwrap();
                assert_eq!(marks(&doc), pending);
                doc.apply_redactions().unwrap();
                assert!(!doc.text(0).unwrap().contains("AUDIT SECRET"));
            }
        }
    }
    #[test]
    fn text_edit_keeps_links_and_free_text_over_the_text() {
        use crate::document::Operation;
        use crate::links::LinkTarget;
        use mupdf::pdf::PdfAnnotationType;
        let mut doc = fixture("marked.pdf");
        let r = frame(&doc, 0, "Edit this").display_rect;
        doc.add_page_link(0, r, LinkTarget::Page(1)).unwrap();
        doc.edit("FreeText fixture", Operation::Annotate, |pdf| {
            let mut page = pdf.load_pdf_page(0)?;
            page.add_free_text_annotation(Rect::new(r.x0, r.y0, r.x1, r.y1), "Reviewer remark")?
                .update()?;
            Ok(())
        })
        .unwrap();
        let links = doc.page_links(0).unwrap().len();
        assert!(links >= 1);
        let pending = marks(&doc);
        let selected = frame(&doc, 0, "Edit this");
        doc.replace_text_frame(&selected, "Edited normally", &TextFormat::default())
            .unwrap();
        assert!(doc.text(0).unwrap().contains("Edited normally"));
        assert_eq!(doc.page_links(0).unwrap().len(), links);
        assert_eq!(marks(&doc), pending);
        let page = doc.inner.load_pdf_page(0).unwrap();
        assert!(page.annotations().any(|a| a.r#type().unwrap() == PdfAnnotationType::FreeText
            && a.contents().unwrap() == Some("Reviewer remark")));
    }
    #[test]
    fn text_fit_failure_stale_selection_and_cancellation_are_atomic() {
        let mut doc = fixture("tiny.pdf");
        let before = doc.snapshot().unwrap();
        let selected = frame(&doc, 0, "OLD");
        assert!(doc
            .replace_text_frame(
                &selected,
                &"too much text ".repeat(1000),
                &TextFormat::default()
            )
            .is_err());
        assert_eq!(*doc.snapshot().unwrap(), *before);
        assert!(doc.undo_label().is_none());
        assert!(doc
            .replace_text_frame(&selected, "unsupported 文", &TextFormat::default())
            .is_err());
        assert_eq!(*doc.snapshot().unwrap(), *before);
        doc.replace_text_frame(&selected, "NEW", &TextFormat::default())
            .unwrap();
        let after = doc.snapshot().unwrap();
        assert!(doc
            .replace_text_frame(&selected, "STALE", &TextFormat::default())
            .is_err());
        assert_eq!(*doc.snapshot().unwrap(), *after);
    }
    #[test]
    fn mixed_styles_rotated_crop_paragraph_and_table_cells() {
        let mut doc = fixture("mixed-rotated.pdf");
        let selected = frame(&doc, 0, "Mixed");
        doc.replace_text_frame(&selected, "Mixed bold new text", &TextFormat::default())
            .unwrap();
        assert_eq!(doc.inner.load_pdf_page(0).unwrap().rotation().unwrap(), 90);
        let result = frame(&doc, 0, "Mixed");
        let offset = result.text.find("bold").unwrap();
        assert_eq!(result.styles[offset].color, 0xcc0000);
        assert!(result.styles[offset].base.contains("bo"));
        let paragraph = frame(&doc, 0, "Paragraph");
        assert!(paragraph.text.contains("second line"));
        doc.replace_text_frame(
            &paragraph,
            "Changed first line\nsecond line here",
            &TextFormat::default(),
        )
        .unwrap();
        let mut table = Document::open(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/office/export-table.pdf"),
            None,
        )
        .unwrap();
        let selected = frame(&table, 0, "North");
        assert!(!selected.text.contains("1,200"));
        table
            .replace_text_frame(&selected, "West", &TextFormat::default())
            .unwrap();
        assert!(table.text(0).unwrap().contains("1,200"));
        assert!(table.text(0).unwrap().contains("West"));
    }
    #[test]
    fn text_delete_formatting_and_permissions() {
        let mut doc = fixture("marked.pdf");
        let selected = frame(&doc, 0, "Edit this");
        doc.replace_text_frame(&selected, "", &TextFormat::default())
            .unwrap();
        assert!(!doc.text(0).unwrap().contains("Edit this"));
        doc.undo().unwrap();
        doc.replace_text_frame(
            &selected,
            "New formatting",
            &TextFormat {
                font: Some("tibo".into()),
                size: Some(16.),
                color: Some(0x123456),
                alignment: Some(1),
            },
        )
        .unwrap();
        let result = frame(&doc, 0, "New formatting");
        assert_eq!(result.style.color, 0x123456);
        assert_eq!(result.style.base, "tibo");
        use crate::security::{SecurityMethod, SecuritySettings};
        use mupdf::pdf::Permission;
        let mut settings = SecuritySettings {
            method: SecurityMethod::Aes256,
            open_password: zeroize::Zeroizing::new("reader".into()),
            permissions_password: zeroize::Zeroizing::new("owner".into()),
            permissions: Permission::PRINT,
        };
        doc.set_security(&settings).unwrap();
        let mut reader = Document::from_bytes(&doc.snapshot().unwrap(), Some("reader")).unwrap();
        assert!(reader.text_frames(0).is_err());
        assert!(reader
            .replace_text_frame(&result, "Denied", &TextFormat::default())
            .is_err());
        settings.permissions = Permission::MODIFY;
        doc.set_security(&settings).unwrap();
        let mut editor = Document::from_bytes(&doc.snapshot().unwrap(), Some("reader")).unwrap();
        let selected = frame(&editor, 0, "New formatting");
        editor
            .replace_text_frame(&selected, "Allowed edit", &TextFormat::default())
            .unwrap();
        assert!(editor.text(0).is_err());
        assert!(frame(&editor, 0, "Allowed edit")
            .text
            .contains("Allowed edit"));
    }
    #[test]
    fn embedded_font_unicode_reuse_and_overlapping_redaction() {
        let mut doc = fixture("embedded-font.pdf");
        let selected = frame(&doc, 0, "Unicode");
        doc.replace_text_frame(&selected, "Changed résumé Ελληνικά", &TextFormat::default())
            .unwrap();
        assert!(
            doc.text(0).unwrap().contains("Changed résumé Ελληνικά"),
            "{:?}",
            doc.text(0).unwrap()
        );
        assert_eq!(frame(&doc, 0, "Changed").style.font, selected.style.font);
        let mut doc = fixture("marked.pdf");
        doc.mark_text("Edit this text", true).unwrap();
        let pending = marks(&doc);
        let selected = frame(&doc, 0, "Edit this text");
        doc.replace_text_frame(&selected, "CHANGED", &TextFormat::default())
            .unwrap();
        assert_eq!(marks(&doc), pending);
        assert!(doc.text(0).unwrap().contains("CHANGED"));
        doc.apply_redactions().unwrap();
        assert!(!doc.text(0).unwrap().contains("CHANGED"));
    }
}
// Bounded LCS keeps unchanged runs' font/colour, including after insertions.
fn map_styles(frame: &TextFrame, new: &str) -> Vec<TextStyle> {
    let old: Vec<_> = frame.text.chars().collect();
    let new: Vec<_> = new.chars().collect();
    let mut result = vec![frame.style.clone(); new.len()];
    if old.len().saturating_mul(new.len()) <= 1_000_000 {
        let width = new.len() + 1;
        let mut table = vec![0u32; (old.len() + 1) * width];
        for i in (0..old.len()).rev() {
            for j in (0..new.len()).rev() {
                table[i * width + j] = if old[i] == new[j] {
                    1 + table[(i + 1) * width + j + 1]
                } else {
                    table[(i + 1) * width + j].max(table[i * width + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while j < new.len() {
            if i < old.len() && old[i] == new[j] {
                result[j] = frame.styles[i].clone();
                i += 1;
                j += 1;
            } else if i < old.len() && table[(i + 1) * width + j] >= table[i * width + j + 1] {
                i += 1;
            } else {
                result[j] = frame.styles[i.saturating_sub(1).min(frame.styles.len() - 1)].clone();
                j += 1;
            }
        }
    } else {
        let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
        result[..prefix].clone_from_slice(&frame.styles[..prefix]);
        let suffix = old[prefix..]
            .iter()
            .rev()
            .zip(new[prefix..].iter().rev())
            .take_while(|(a, b)| a == b)
            .count();
        let n = result.len();
        result[n - suffix..].clone_from_slice(&frame.styles[frame.styles.len() - suffix..]);
    }
    result
}
struct Glyph {
    ch: char,
    style: TextStyle,
    point: Point,
}
fn layout(
    frame: &TextFrame,
    new: &str,
    format: &TextFormat,
    faces: &BTreeMap<String, Face>,
    bounds: Rect,
    others: &[TextFrame],
) -> Result<Vec<Glyph>> {
    let mut styles = map_styles(frame, new);
    for style in &mut styles {
        if let Some(size) = format.size {
            style.size = size
        }
        if let Some(color) = format.color {
            style.color = color
        }
    }
    let chars: Vec<_> = new.chars().collect();
    if chars.is_empty() {
        return Ok(Vec::new());
    }
    let alignment = format.alignment.unwrap_or(0);
    // Preserve the frame's horizontal anchor. Expansion is limited by neighbouring
    // text, so replacing a table cell cannot write into the next column.
    let mut left = frame.rect.x0;
    let mut right = bounds.x1 - 4.;
    for other in others {
        if other != frame
            && other.rect.x0 >= frame.rect.x1 - 0.1
            && overlaps(
                Rect::new(left, frame.rect.y0, right, frame.rect.y1),
                other.rect,
            )
        {
            right = right.min(other.rect.x0 - 2.)
        }
    }
    if alignment == 1 {
        let extra = (right - frame.rect.x1).min(left - bounds.x0 - 4.).max(0.);
        left -= extra;
        right = frame.rect.x1 + extra;
    }
    if alignment == 2 {
        right = frame.rect.x1;
        left = bounds.x0 + 4.;
        for other in others {
            if other != frame
                && other.rect.x1 <= frame.rect.x0
                && overlaps(
                    Rect::new(left, frame.rect.y0, right, frame.rect.y1),
                    other.rect,
                )
            {
                left = left.max(other.rect.x1 + 2.)
            }
        }
    }
    for attempt in 0..=40 {
        let scale = 1.0 - attempt as f32 * 0.02;
        if styles.iter().any(|s| s.size * scale < 4.) {
            break;
        }
        let mut lines: Vec<Vec<usize>> = vec![vec![]];
        let mut widths = vec![0.];
        for (i, &ch) in chars.iter().enumerate() {
            if ch == '\n' {
                lines.push(Vec::new());
                widths.push(0.);
                continue;
            }
            let style = &styles[i];
            let font = &faces[&style.font].font;
            let advance =
                font.advance_glyph(font.encode_character(ch as i32)?)? * style.size * scale;
            let last = lines.len() - 1;
            if widths[last] + advance > right - left && !lines[last].is_empty() {
                // Wrap at the last space where possible; retain every character.
                let split = lines[last]
                    .iter()
                    .rposition(|&j| chars[j] == ' ')
                    .map(|n| n + 1)
                    .unwrap_or(lines[last].len());
                let carry = lines[last].split_off(split);
                let carry_width = carry.iter().try_fold(0., |sum, &j| -> Result<f32> {
                    let s = &styles[j];
                    let f = &faces[&s.font].font;
                    Ok(sum
                        + f.advance_glyph(f.encode_character(chars[j] as i32)?)? * s.size * scale)
                })?;
                widths[last] -= carry_width;
                lines.push(carry);
                widths.push(carry_width);
            }
            let last = lines.len() - 1;
            lines[last].push(i);
            widths[last] += advance;
        }
        let mut result = Vec::new();
        let mut valid = true;
        let mut baseline = frame.baselines[0];
        let pitch = if frame.baselines.len() > 1 {
            (frame.baselines[1] - frame.baselines[0]).max(1.)
        } else {
            frame.style.size * 1.2
        };
        for (line_no, line) in lines.iter().enumerate() {
            if line_no > 0 {
                baseline += pitch.max(
                    line.iter()
                        .map(|&i| styles[i].size * scale * 1.2)
                        .fold(0., f32::max),
                );
            }
            let mut x = match alignment {
                1 => left + (right - left - widths[line_no]) / 2.,
                2 => right - widths[line_no],
                _ => left,
            };
            let spaces = line.iter().filter(|&&i| chars[i] == ' ').count();
            let extra = if alignment == 3 && line_no + 1 < lines.len() && spaces > 0 {
                (right - left - widths[line_no]).max(0.) / spaces as f32
            } else {
                0.
            };
            for &i in line {
                let mut style = styles[i].clone();
                style.size *= scale;
                let font = &faces[&style.font].font;
                let ch = chars[i];
                let advance = font.advance_glyph(font.encode_character(ch as i32)?)? * style.size;
                let rect = Rect::new(
                    x,
                    baseline - font.ascender() * style.size,
                    x + advance,
                    baseline - font.descender() * style.size,
                );
                valid &= rect.x0 >= bounds.x0
                    && rect.x1 <= bounds.x1
                    && rect.y0 >= bounds.y0
                    && rect.y1 <= bounds.y1
                    && rect.x1 <= right + 0.1
                    && !others.iter().any(|o| o != frame && overlaps(rect, o.rect));
                result.push(Glyph {
                    ch,
                    style,
                    point: Point::new(x, baseline),
                });
                x += advance + if ch == ' ' { extra } else { 0. };
            }
        }
        if valid {
            return Ok(result);
        }
    }
    anyhow::bail!("The text doesn't fit in the space available on the page. Shorten it or choose a smaller font size.")
}

impl Document {
    /// For editing only. Callers must prevent copy/cut/drag when Copy is denied.
    pub fn text_frames(&self, index: usize) -> Result<Vec<TextFrame>> {
        self.require(Operation::Modify)?;
        self.check_page(index)?;
        let clone = Self::from_bytes(&self.snapshot()?, Some(self.password()))?;
        collect(&clone.inner, index)
    }
    pub fn replace_text_frame(
        &mut self,
        frame: &TextFrame,
        text: &str,
        format: &TextFormat,
    ) -> Result<()> {
        self.require(Operation::Modify)?;
        ensure!(
            !self.has_signature(),
            "This signed document is open read-only"
        );
        ensure!(
            frame.editable,
            "This text needs OCR or rotated-text editing before it can be changed safely"
        );
        ensure!(
            text.len() <= 64 * 1024
                && !text
                    .chars()
                    .any(|c| c.is_control() && c != '\n' && c != '\t'),
            "Invalid or excessive replacement text"
        );
        ensure!(
            format
                .size
                .is_none_or(|s| s.is_finite() && (4.0..=144.0).contains(&s)),
            "Invalid font size"
        );
        ensure!(
            format.color.is_none_or(|c| c <= 0xffffff) && format.alignment.is_none_or(|a| a <= 3),
            "Invalid text format"
        );
        ensure!(
            format
                .font
                .as_deref()
                .is_none_or(|f| FONT_CHOICES.iter().any(|(_, code)| *code == f)),
            "Unknown font"
        );
        let text = text.replace('\t', "    ");
        let frames = self.text_frames(frame.page)?;
        ensure!(
            frames.contains(frame),
            "This text has changed. Select it again before editing."
        );
        if text == frame.text
            && format.font.is_none()
            && format.size.is_none()
            && format.color.is_none()
            && format.alignment.is_none()
        {
            return Ok(());
        }
        let analysis = Self::from_bytes(&self.snapshot()?, Some(self.password()))?;
        let mut page = analysis.inner.load_pdf_page(frame.page as i32)?;
        page.set_rotation(0)?;
        let faces = faces(&analysis.inner, frame, &text, format)?;
        let plan = layout(frame, &text, format, &faces, page.bounds()?, &frames)?;
        self.edit("Edit text", Operation::Modify, |doc| {
            let mut page = doc.load_pdf_page(frame.page as i32)?;
            page.set_rotation(0)?;
            // Change only Subtype temporarily, including inline /Annots dictionaries.
            // This is a private transactional candidate; any error discards it.
            // Pending redaction marks must not be applied here, and MuPDF's
            // redaction would delete any Link or FreeText annotation touching
            // the edited glyphs, so all three are lifted out of its reach.
            let mut lifted = Vec::new();
            if let Some(annots) = page.object().get_dict("Annots")? {
                for object in annots.array_iter()? {
                    let mut object = object?;
                    if let Some(subtype) = object.get_dict("Subtype")? {
                        let name = subtype.as_name()?;
                        if [&b"Redact"[..], b"Link", b"FreeText"].contains(&name.as_slice()) {
                            object.dict_put(
                                "Subtype",
                                PdfObject::new_name("AxentraLiftedAnnotation")?,
                            )?;
                            lifted.push((object, subtype));
                        }
                    }
                }
            }
            for rect in &frame.glyphs {
                if rect.width() > 0. && rect.height() > 0. {
                    let (x, y) = ((rect.x0 + rect.x1) / 2., (rect.y0 + rect.y1) / 2.);
                    page.add_redact_annotation(Rect::new(
                        x - rect.width() * 0.1,
                        y - rect.height() * 0.1,
                        x + rect.width() * 0.1,
                        y + rect.height() * 0.1,
                    ))?;
                }
            }
            page.apply_redactions_with_options(PdfRedactOptions {
                image_method: PdfRedactImageMethod::None,
                ..Default::default()
            })?;
            for (mut object, subtype) in lifted {
                object.dict_put("Subtype", subtype)?;
            }
            let mut shape = Shape::new(&mut page)?;
            for glyph in plan {
                let face = &faces[&glyph.style.font];
                let color = glyph.style.color;
                shape.insert_text(
                    glyph.point,
                    &glyph.ch.to_string(),
                    &TextOptions {
                        fontname: face.name.clone(),
                        fontfile: face.bytes.as_deref(),
                        simple: face.bytes.is_none(),
                        fontsize: glyph.style.size,
                        fill: Some(PdfColor::rgb(
                            ((color >> 16) & 255) as f32 / 255.,
                            ((color >> 8) & 255) as f32 / 255.,
                            (color & 255) as f32 / 255.,
                        )),
                        ..Default::default()
                    },
                )?;
            }
            shape.commit(doc, true)?;
            page.set_rotation(frame.rotation)?;
            Ok(())
        })
    }
}
