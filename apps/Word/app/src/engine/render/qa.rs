//! Visual QA without a GPU: lay out a document and write each page as a PNG through the
//! renderer's CPU path (the same display list the screen draws).
//!
//! The host can expose this as a command-line flag, e.g.
//! `AxentraWord --qa-render <file.docx|sample> <out-dir> [--zoom 1.5] [--marks]`, calling
//! [`qa_render_file`].

use std::path::{Path, PathBuf};
use std::sync::Arc;

use aw_layout::{LayoutOptions, Layouter};
use aw_model::testing::{self, ListKind};
use aw_model::{
    Block, CH_LINE_BREAK, CH_OBJECT, CH_PAGE_BREAK, CH_TAB, ColorRef, Document, FontSpec,
    Highlight, InlineImage, InlineObject, Paragraph, RunProps, SectionStart, Shading, Underline,
    UnderlineStyle, VertAlign,
};
use aw_text::FontSystem;

use super::{CpuRenderOptions, DimMode, MARK_COLOR, PageRenderer};
use crate::engine::render::scene::PX_PER_PT_100;

/// What [`qa_render_file`] draws.
#[derive(Clone, Debug, PartialEq)]
pub struct QaRenderOptions {
    /// 1.0 = 100 % (96 px per inch).
    pub zoom: f32,
    /// Formatting marks (layout emits them and the renderer draws them).
    pub show_marks: bool,
    pub dark_page: bool,
    /// Fade the header/footer as while editing the body.
    pub dim_header_footer: bool,
    /// First page (0-based) and how many pages at most.
    pub first_page: usize,
    pub max_pages: usize,
}

impl Default for QaRenderOptions {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            show_marks: false,
            dark_page: false,
            dim_header_footer: false,
            first_page: 0,
            max_pages: 50,
        }
    }
}

/// Render `input` (a .docx, a text file, or the word `sample` for [`sample_document`])
/// to `out_dir/page-NNN.png`. Returns the files written. A file is read the way a
/// window opens it ([`crate::engine::files::read_document`]: by extension, then by
/// content; text in the encoding it is in), so the pages are the ones the window shows.
pub fn qa_render_file(
    input: &Path,
    out_dir: &Path,
    opts: &QaRenderOptions,
) -> Result<Vec<PathBuf>, String> {
    let doc = qa_document(input)?;
    let fonts = Arc::new(FontSystem::new());
    qa_render_document(&doc, &fonts, out_dir, opts)
}

/// The document [`qa_render_file`] draws for `input`.
pub fn qa_document(input: &Path) -> Result<Document, String> {
    if input.as_os_str() == "sample" {
        return Ok(sample_document());
    }
    crate::engine::files::read_document(input)
        .map(|o| o.doc)
        .map_err(|e| format!("{}: {e}", input.display()))
}

/// Lay out `doc` and write its pages as PNGs into `out_dir`.
pub fn qa_render_document(
    doc: &Document,
    fonts: &Arc<FontSystem>,
    out_dir: &Path,
    opts: &QaRenderOptions,
) -> Result<Vec<PathBuf>, String> {
    std::fs::create_dir_all(out_dir).map_err(|e| format!("{}: {e}", out_dir.display()))?;
    let layout = Layouter::new().layout(
        doc,
        fonts,
        &LayoutOptions {
            show_marks: opts.show_marks,
            show_hidden_text: false,
        },
    );
    let mut renderer = PageRenderer::new(fonts.clone());
    renderer.set_document_sections(doc);
    let zoom = if opts.zoom.is_finite() {
        opts.zoom.clamp(0.1, 5.0)
    } else {
        1.0
    };
    let cpu = CpuRenderOptions {
        show_marks: opts.show_marks,
        marks: super::MarkSet::default(),
        dim: if opts.dim_header_footer {
            DimMode::HeaderFooter
        } else {
            DimMode::None
        },
        mark_color: MARK_COLOR,
        dark_page: opts.dark_page,
    };
    let mut written = Vec::new();
    for page in layout
        .pages
        .iter()
        .skip(opts.first_page)
        .take(opts.max_pages)
    {
        let (rgba, w, h) =
            renderer.render_page_cpu_with(page, &doc.images, zoom * PX_PER_PT_100, &cpu);
        if w == 0 || h == 0 {
            continue;
        }
        let path = out_dir.join(format!("page-{:03}.png", page.index + 1));
        image::save_buffer(&path, &rgba, w, h, image::ExtendedColorType::Rgba8)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        written.push(path);
    }
    Ok(written)
}

fn run(f: impl FnOnce(&mut RunProps)) -> RunProps {
    let mut p = RunProps::default();
    f(&mut p);
    p
}

fn underline(style: UnderlineStyle) -> RunProps {
    run(|p| p.underline = Some(Underline { style, color: None }))
}

/// A two-page sample exercising what the renderer draws: headings, emphasis, every
/// underline style, colours, highlight, shading, super/subscript, tabs, breaks, a list, a
/// table with shaded cells, a picture, an unsupported picture, other fonts, synthetic bold
/// and italic, and a section break.
pub fn sample_document() -> Document {
    let mut blocks: Vec<Block> = Vec::new();
    let mut styles: Vec<(usize, &str)> = Vec::new();
    let push = |blocks: &mut Vec<Block>, p: Paragraph| {
        blocks.push(Block::Paragraph(p));
        blocks.len() - 1
    };
    let i = push(&mut blocks, testing::para("Axentra Word render check"));
    styles.push((i, "Title"));
    let i = push(&mut blocks, testing::para("Text and emphasis"));
    styles.push((i, "Heading 1"));
    push(
        &mut blocks,
        testing::para_with_runs(&[
            (
                "The quick brown fox jumps over the lazy dog. ",
                RunProps::default(),
            ),
            ("Bold", testing::bold()),
            (", ", RunProps::default()),
            ("italic", testing::italic()),
            (", ", RunProps::default()),
            (
                "bold italic",
                run(|p| {
                    p.bold = Some(true);
                    p.italic = Some(true);
                }),
            ),
            (", ", RunProps::default()),
            ("strike", run(|p| p.strike = Some(true))),
            (", ", RunProps::default()),
            ("double strike", run(|p| p.dstrike = Some(true))),
            (", ", RunProps::default()),
            ("red", run(|p| p.color = Some(ColorRef::rgb(0xC00000)))),
            (", ", RunProps::default()),
            (
                "highlighted",
                run(|p| p.highlight = Some(Highlight::Yellow)),
            ),
            (", ", RunProps::default()),
            ("shaded", run(|p| p.shading = Some(Shading::fill(0xD9D9D9)))),
            (", E = mc", RunProps::default()),
            ("2", run(|p| p.vert_align = Some(VertAlign::Superscript))),
            (" and H", RunProps::default()),
            ("2", run(|p| p.vert_align = Some(VertAlign::Subscript))),
            ("O.", RunProps::default()),
        ]),
    );
    push(
        &mut blocks,
        testing::para_with_runs(&[
            ("single", underline(UnderlineStyle::Single)),
            ("  ", RunProps::default()),
            ("double", underline(UnderlineStyle::Double)),
            ("  ", RunProps::default()),
            ("thick", underline(UnderlineStyle::Thick)),
            ("  ", RunProps::default()),
            ("dotted", underline(UnderlineStyle::Dotted)),
            ("  ", RunProps::default()),
            ("dashed", underline(UnderlineStyle::Dash)),
            ("  ", RunProps::default()),
            ("dot-dash", underline(UnderlineStyle::DotDash)),
            ("  ", RunProps::default()),
            ("wave", underline(UnderlineStyle::Wave)),
        ]),
    );
    let tabbed = format!("Name:{CH_TAB}Axentra{CH_TAB}Word{CH_LINE_BREAK}Line break above.");
    push(&mut blocks, testing::para(&tabbed));
    let mut shaded = testing::para("A shaded paragraph with a light blue background fill.");
    shaded.props.shading = Some(Shading::fill(0xDEEAF6));
    push(&mut blocks, shaded);
    let face = |name: &str, text: &str| {
        let name = name.to_owned();
        (
            text.to_owned(),
            run(move |p| p.fonts = Some(FontSpec::family(&name))),
        )
    };
    let samples = [
        face("Times New Roman", "Times New Roman (Liberation Serif). "),
        face("Arial", "Arial (Liberation Sans). "),
        face("Courier New", "Courier New. "),
        face("Cambria", "Cambria (Caladea). "),
        (
            "Calibri Light bold is synthetic. ".to_owned(),
            run(|p| {
                p.fonts = Some(FontSpec::family("Calibri Light"));
                p.bold = Some(true);
            }),
        ),
        ("Big 24 pt".to_owned(), run(|p| p.size = Some(48))),
    ];
    let refs: Vec<(&str, RunProps)> = samples
        .iter()
        .map(|(t, p)| (t.as_str(), p.clone()))
        .collect();
    push(&mut blocks, testing::para_with_runs(&refs));

    let i = push(&mut blocks, testing::para("Lists and tables"));
    styles.push((i, "Heading 1"));
    let list_start = blocks.len();
    for t in [
        "First bullet item",
        "Second bullet item",
        "Third bullet item",
    ] {
        push(&mut blocks, testing::para(t));
    }
    let mut header_cells = Vec::new();
    for t in ["Column A", "Column B", "Column C"] {
        let mut c = testing::cell(vec![Block::Paragraph(testing::para_with_runs(&[(
            t,
            testing::bold(),
        )]))]);
        c.props.shading = Some(Shading::fill(0xD9E2F3));
        header_cells.push(c);
    }
    let body_row = |a: &str, b: &str, c: &str| {
        vec![
            testing::cell(vec![Block::Paragraph(testing::para(a))]),
            testing::cell(vec![Block::Paragraph(testing::para(b))]),
            testing::cell(vec![Block::Paragraph(testing::para(c))]),
        ]
    };
    blocks.push(Block::Table(testing::table(vec![
        header_cells,
        body_row("1", "Alpha", "Left"),
        body_row("2", "Beta", "Centre"),
    ])));
    push(&mut blocks, testing::para(""));

    let i = push(&mut blocks, testing::para("Pictures"));
    styles.push((i, "Heading 1"));
    let picture_para = blocks.len();
    push(
        &mut blocks,
        testing::para_with_runs(&[
            ("A picture ", RunProps::default()),
            (&CH_OBJECT.to_string(), RunProps::default()),
            (" and an EMF placeholder ", RunProps::default()),
            (&CH_OBJECT.to_string(), RunProps::default()),
            (".", RunProps::default()),
        ]),
    );
    let mut page_break = testing::para(&format!("End of page one.{CH_PAGE_BREAK}"));
    page_break.normalize();
    push(&mut blocks, page_break);
    push(
        &mut blocks,
        testing::para(
            "Second page. The section ends with this paragraph; the next section starts on a new page.",
        ),
    );
    let section_end = blocks.len() - 1;
    push(
        &mut blocks,
        testing::para("Third page, after the section break."),
    );

    let mut doc = testing::doc_with_blocks(blocks);
    for (i, s) in styles {
        testing::apply_style(&mut doc, i, s);
    }
    doc = testing::with_list(
        doc,
        ListKind::Bullet,
        &[(list_start, 0), (list_start + 1, 0), (list_start + 2, 1)],
    );
    // Pictures: a generated PNG and bytes we cannot draw (EMF).
    let png = sample_png(160, 100);
    let store = Arc::make_mut(&mut doc.images);
    let pic = store.add(png.into(), "png");
    let emf = store.add(
        b"\x01\x00\x00\x00\x6c\x00\x00\x00 EMF placeholder"
            .to_vec()
            .into(),
        "emf",
    );
    {
        let p = testing::body_paragraph_mut(&mut doc, picture_para);
        for (id, w_in, h_in) in [(pic, 1.6, 1.0), (emf, 1.0, 0.6)] {
            p.objects.push(InlineObject::Image(InlineImage {
                image: id,
                cx: (w_in * 914_400.0) as i64,
                cy: (h_in * 914_400.0) as i64,
                name: "Picture".into(),
                descr: None,
                original: None,
            }));
        }
    }
    // Section break (next page) after the second page's paragraph.
    let mut sect = doc.final_section.clone();
    sect.start = SectionStart::NextPage;
    testing::body_paragraph_mut(&mut doc, section_end)
        .props
        .section = Some(Box::new(sect));
    doc.final_section.start = SectionStart::NextPage;
    doc
}

fn sample_png(w: u32, h: u32) -> Vec<u8> {
    let mut img = image::RgbaImage::new(w, h);
    for (x, y, p) in img.enumerate_pixels_mut() {
        let fx = x as f32 / w as f32;
        let fy = y as f32 / h as f32;
        let sky = [
            (70.0 + 120.0 * fy) as u8,
            (130.0 + 90.0 * fy) as u8,
            (220.0 - 20.0 * fy) as u8,
        ];
        let hill = fy > 0.65 - 0.2 * (fx * 6.0).sin().abs() * (1.0 - fx);
        let c = if hill { [60, 140, 70] } else { sky };
        *p = image::Rgba([c[0], c[1], c[2], 255]);
    }
    let mut out = Vec::new();
    let _ = image::DynamicImage::ImageRgba8(img)
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png);
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn text_files_are_read_the_way_the_window_reads_them() {
        let dir = crate::test_support::temp_dir("qa-text");
        // Windows-1252, not lossy UTF-8.
        let p = dir.join("w1252.txt");
        std::fs::write(&p, b"caf\xe9 na\xefve \x93quoted\x94 \x80\n").unwrap();
        assert_eq!(
            super::qa_document(&p).unwrap().plain_text(),
            "caf\u{e9} na\u{ef}ve \u{201c}quoted\u{201d} \u{20ac}\n"
        );
        // UTF-16 with a BOM, and a name without a text extension (found by content).
        let p = dir.join("NOTES");
        let mut le: Vec<u8> = vec![0xFF, 0xFE];
        le.extend(
            "h\u{e9}llo\r\nw\u{f6}rld\r\n"
                .encode_utf16()
                .flat_map(u16::to_le_bytes),
        );
        std::fs::write(&p, &le).unwrap();
        assert_eq!(
            super::qa_document(&p).unwrap().plain_text(),
            "h\u{e9}llo\nw\u{f6}rld\n"
        );
        assert!(super::qa_document(&dir.join("missing.txt")).is_err());
    }
}
