//! End-to-end checks of `export_pdf` with poppler-utils: page geometry, text extraction,
//! font embedding, painted positions, images, links, bookmarks, metadata and PDF/A.

mod common;

use std::sync::Arc;

use aw_layout::{HeadingEntry, Item, LineStyle, MarkKind, Rect};
use aw_model::{BlockPath, ImageId, Marker, MarkerKind, StoryId};
use aw_pdf::{PdfDateTime, PdfOptions, export_pdf};
use common::*;
use image::ImageFormat;

fn export(
    name: &str,
    layout: &aw_layout::LayoutDoc,
    doc: &aw_model::Document,
    opts: &PdfOptions,
) -> (Vec<u8>, std::path::PathBuf) {
    let bytes = export_pdf(layout, doc, fonts(), opts).unwrap_or_else(|e| panic!("{name}: {e}"));
    assert!(bytes.starts_with(b"%PDF-"), "{name}: not a PDF");
    let path = write_pdf(name, &bytes);
    (bytes, path)
}

/// `Page    N size: W x H pts` lines of `pdfinfo -f 1 -l N`.
fn page_sizes(info: &str) -> Vec<(f32, f32)> {
    info.lines()
        .filter(|l| l.starts_with("Page") && l.contains(" size:"))
        .map(|l| {
            let dims = l.split(" size:").nth(1).unwrap().trim();
            let mut it = dims.split_whitespace();
            let w: f32 = it.next().unwrap().parse().unwrap();
            it.next(); // "x"
            let h: f32 = it.next().unwrap().parse().unwrap();
            (w, h)
        })
        .collect()
}

fn info_field<'a>(info: &'a str, key: &str) -> Option<&'a str> {
    info.lines()
        .find_map(|l| l.strip_prefix(key)?.strip_prefix(':'))
        .map(str::trim)
}

#[test]
fn page_count_sizes_and_range() {
    let Some(f) = carlito() else { return };
    let pages = vec![
        letter(0, vec![glyphs(run(f, 11.0, "Page one", 72.0, 100.0))]),
        page(
            1,
            (792.0, 612.0),
            vec![glyphs(run(f, 11.0, "Page two", 72.0, 100.0))],
        ),
        page(
            2,
            (595.3, 841.9),
            vec![glyphs(run(f, 11.0, "Page three", 72.0, 100.0))],
        ),
    ];
    let layout = layout(pages);
    let (_, path) = export("pages", &layout, &doc(), &PdfOptions::default());
    let Some(info) = tool("pdfinfo", &["-f", "1", "-l", "3", s(&path)]) else {
        return;
    };
    assert_eq!(info_field(&info, "Pages"), Some("3"), "{info}");
    let sizes = page_sizes(&info);
    assert_eq!(sizes.len(), 3, "{info}");
    assert_eq!(sizes[0], (612.0, 792.0));
    assert!(info.contains("612 x 792 pts (letter)"), "{info}");
    assert_eq!(sizes[1], (792.0, 612.0));
    assert!(
        (sizes[2].0 - 595.3).abs() < 0.05 && (sizes[2].1 - 841.9).abs() < 0.05,
        "{sizes:?}"
    );

    // Pages 2-3 only (0-based inclusive 1..=2), and a range clamped to the last page.
    for (range, expect) in [
        ((1, 2), vec!["Page two", "Page three"]),
        ((2, 40), vec!["Page three"]),
    ] {
        let opts = PdfOptions {
            pages: Some(range),
            ..PdfOptions::default()
        };
        let (_, path) = export("pages-range", &layout, &doc(), &opts);
        let info = tool("pdfinfo", &[s(&path)]).unwrap();
        assert_eq!(
            info_field(&info, "Pages"),
            Some(expect.len().to_string().as_str())
        );
        let text = tool("pdftotext", &[s(&path), "-"]).unwrap();
        assert_eq!(lines(&text), expect);
    }

    // Invalid ranges are errors, not panics.
    for range in [(2, 1), (3, 3), (usize::MAX, usize::MAX)] {
        let opts = PdfOptions {
            pages: Some(range),
            ..PdfOptions::default()
        };
        assert!(
            export_pdf(&layout, &doc(), fonts(), &opts).is_err(),
            "{range:?}"
        );
    }
}

#[test]
fn text_extraction_order_and_positions() {
    let Some(f) = carlito() else { return };
    let Some(b) = face("Calibri", true, false, "Carlito") else {
        return;
    };
    let mut header = run(f, 11.0, "Header text", 72.0, 50.0);
    header.story = StoryId::HeaderFooter(aw_model::HfId(0));
    let mut footer = run(f, 11.0, "Footer 1", 72.0, 760.0);
    footer.story = StoryId::HeaderFooter(aw_model::HfId(1));
    let mut items = vec![glyphs(header)];
    items.push(glyphs(run(f, 11.0, "First line of the body.", 72.0, 100.0)));
    for r in line_of(
        &[(f, "Second "), (b, "line"), (f, " here.")],
        11.0,
        72.0,
        114.0,
    ) {
        items.push(glyphs(r));
    }
    items.push(glyphs(run(
        f,
        11.0,
        "Third line: café, naïve, Ünïcødé – “quotes”.",
        72.0,
        128.0,
    )));
    items.push(glyphs(footer));
    let layout = layout(vec![letter(0, items)]);
    let (_, path) = export("text", &layout, &doc(), &PdfOptions::default());
    let Some(text) = tool("pdftotext", &[s(&path), "-"]) else {
        return;
    };
    assert_eq!(
        lines(&text),
        vec![
            "Header text",
            "First line of the body.",
            "Second line here.",
            "Third line: café, naïve, Ünïcødé – “quotes”.",
            "Footer 1",
        ]
    );

    // Word boxes: x positions are exact and baselines sit inside the boxes (y down).
    let html = tool("pdftotext", &["-bbox", s(&path), "-"]).unwrap();
    let word = |w: &str| -> (f32, f32, f32, f32) {
        let line = html
            .lines()
            .find(|l| l.contains(&format!(">{w}</word>")))
            .unwrap_or_else(|| panic!("word {w} not found in {html}"));
        let attr = |name: &str| -> f32 {
            let i = line.find(&format!("{name}=\"")).unwrap() + name.len() + 2;
            line[i..].split('"').next().unwrap().parse().unwrap()
        };
        (attr("xMin"), attr("yMin"), attr("xMax"), attr("yMax"))
    };
    let first = word("First");
    assert!((first.0 - 72.0).abs() < 0.3, "{first:?}");
    assert!(first.1 < 100.0 && first.3 > 100.0, "{first:?}");
    // The bold run starts exactly where layout put it (after "Second ").
    let bold_x = 72.0 + width(&run(f, 11.0, "Second ", 0.0, 0.0));
    let second = word("Second");
    assert!((second.0 - 72.0).abs() < 0.3, "{second:?}");
    let xs: Vec<f32> = html
        .lines()
        .filter(|l| l.contains(">line</word>"))
        .map(|l| {
            let i = l.find("xMin=\"").unwrap() + 6;
            l[i..].split('"').next().unwrap().parse().unwrap()
        })
        .collect();
    assert!(
        xs.iter().any(|x| (x - bold_x).abs() < 0.3),
        "{xs:?} vs {bold_x}"
    );
    let footer = word("Footer");
    assert!(footer.1 < 760.0 && footer.3 > 760.0, "{footer:?}");
}

#[test]
fn fonts_are_embedded_subset_with_unicode() {
    let Some(f) = carlito() else { return };
    let Some(b) = face("Calibri", true, false, "Carlito") else {
        return;
    };
    let Some(serif) = face("Times New Roman", false, false, "Liberation Serif") else {
        return;
    };
    let Some(dejavu) = face("DejaVu Sans", false, false, "DejaVu Sans") else {
        return;
    };
    let mut synth_b = run(f, 11.0, "synthetic bold", 72.0, 160.0);
    synth_b.synthetic_bold = true;
    let mut synth_i = run(f, 11.0, "synthetic italic", 72.0, 180.0);
    synth_i.synthetic_italic = true;
    let mut items = vec![
        glyphs(run(f, 11.0, "Carlito regular", 72.0, 100.0)),
        glyphs(run(b, 11.0, "Carlito bold", 72.0, 115.0)),
        glyphs(run(serif, 12.0, "Liberation Serif", 72.0, 130.0)),
        glyphs(run(dejavu, 10.0, "DejaVu Sans ☃ →", 72.0, 145.0)),
        glyphs(synth_b),
        glyphs(synth_i),
    ];
    // Two FaceIds over one file (weight-suffixed family: bold is synthetic) share a font.
    let light = fonts().resolve("Calibri Light", false, false);
    let light_bold = fonts().resolve("Calibri Light", true, false);
    let shares_file = light != light_bold
        && fonts().face_data(light).0.as_ptr() == fonts().face_data(light_bold).0.as_ptr();
    if shares_file {
        items.push(glyphs(run(light, 11.0, "light", 72.0, 200.0)));
        let mut lb = run(light_bold, 11.0, "light bold", 72.0, 215.0);
        lb.synthetic_bold = true;
        items.push(glyphs(lb));
    }
    let layout = layout(vec![letter(0, items)]);
    let (_, path) = export("fonts", &layout, &doc(), &PdfOptions::default());
    let Some(out) = tool("pdffonts", &[s(&path)]) else {
        return;
    };
    let rows: Vec<&str> = out
        .lines()
        .skip(2)
        .filter(|l| !l.trim().is_empty())
        .collect();
    let expected = 4 + usize::from(shares_file);
    assert_eq!(rows.len(), expected, "{out}");
    for row in &rows {
        let cols: Vec<&str> = row.split_whitespace().collect();
        // name type... emb sub uni object ID
        let n = cols.len();
        assert_eq!(
            &cols[n - 5..n - 2],
            &["yes", "yes", "yes"],
            "emb/sub/uni in {row}"
        );
        assert!(cols[0].contains('+'), "subset tag in {row}");
    }
    let names = rows
        .iter()
        .map(|r| r.split_whitespace().next().unwrap())
        .collect::<Vec<_>>()
        .join(" ");
    for family in [
        "Carlito-Regular",
        "Carlito-Bold",
        "LiberationSerif",
        "DejaVuSans",
    ] {
        assert!(names.contains(family), "{family} missing from {names}");
    }
    let text = tool("pdftotext", &[s(&path), "-"]).unwrap();
    assert!(text.contains("DejaVu Sans ☃ →"), "{text}");
    assert!(
        text.contains("synthetic bold") && text.contains("synthetic italic"),
        "{text}"
    );
}

#[test]
fn synthetic_bold_and_italic_are_drawn() {
    let Some(f) = carlito() else { return };
    let text = "IIIIIIII";
    let regular = run(f, 40.0, text, 72.0, 100.0);
    let mut bold = run(f, 40.0, text, 72.0, 200.0);
    bold.synthetic_bold = true;
    let mut italic = run(f, 40.0, text, 72.0, 300.0);
    italic.synthetic_italic = true;
    let w = width(&regular) as u32 + 80;
    let layout = layout(vec![letter(
        0,
        vec![glyphs(regular), glyphs(bold), glyphs(italic)],
    )]);
    let (_, path) = export("synthetic", &layout, &doc(), &PdfOptions::default());
    let Some(img) = render(&path, 1, 72) else {
        return;
    };
    let band = |baseline: u32| dark_count(&img, 60, baseline - 32, 72 + w, baseline + 4);
    let (r, b) = (band(100), band(200));
    assert!(r > 200, "regular run is drawn ({r} px)");
    assert!(
        b as f32 > r as f32 * 1.12,
        "synthetic bold has more ink: {b} vs {r}"
    );

    // Shear: the top of the strokes moves right relative to the bottom.
    let shift = |baseline: u32| {
        let top = ink_mean_x(&img, 60, 72 + w, baseline - 24, baseline - 20).unwrap();
        let bottom = ink_mean_x(&img, 60, 72 + w, baseline - 4, baseline - 1).unwrap();
        top - bottom
    };
    let (rs, is) = (shift(100), shift(300));
    assert!(rs.abs() < 1.0, "regular is upright ({rs})");
    // 0.21 * ~20 pt between the bands.
    assert!(is > 2.5 && is < 6.0, "synthetic italic is sheared ({is})");
}

#[test]
fn fills_lines_and_marks_at_exact_positions() {
    let items = vec![
        fill(100.0, 100.0, 50.0, 20.0, 0xFF0000),
        // Negative extent is normalised (same as 200,100,40,20).
        fill(240.0, 120.0, -40.0, -20.0, 0x00FF00),
        Item::Line {
            x0: 100.0,
            y0: 200.0,
            x1: 300.0,
            y1: 200.0,
            width: 2.0,
            color: 0,
            style: LineStyle::Solid,
        },
        Item::Line {
            x0: 100.0,
            y0: 230.0,
            x1: 300.0,
            y1: 230.0,
            width: 1.0,
            color: 0,
            style: LineStyle::Double,
        },
        Item::Line {
            x0: 100.0,
            y0: 260.0,
            x1: 300.0,
            y1: 260.0,
            width: 1.0,
            color: 0,
            style: LineStyle::Dotted,
        },
        Item::Line {
            x0: 100.0,
            y0: 280.0,
            x1: 300.0,
            y1: 280.0,
            width: 1.0,
            color: 0,
            style: LineStyle::Dashed,
        },
        Item::Line {
            x0: 100.0,
            y0: 300.0,
            x1: 300.0,
            y1: 300.0,
            width: 1.0,
            color: 0,
            style: LineStyle::DashDot,
        },
        Item::Line {
            x0: 100.0,
            y0: 320.0,
            x1: 300.0,
            y1: 320.0,
            width: 0.75,
            color: 0,
            style: LineStyle::Wavy,
        },
        Item::Line {
            x0: 400.0,
            y0: 100.0,
            x1: 400.0,
            y1: 300.0,
            width: 1.0,
            color: 0x0000FF,
            style: LineStyle::Solid,
        },
        // Screen-only marks are not drawn.
        Item::Mark {
            kind: MarkKind::Pilcrow,
            rect: Rect::new(450.0, 100.0, 20.0, 20.0),
            baseline: 115.0,
            size: 11.0,
            story: StoryId::Body,
        },
        Item::Mark {
            kind: MarkKind::ObjectPlaceholder,
            rect: Rect::new(450.0, 150.0, 60.0, 60.0),
            baseline: 210.0,
            size: 11.0,
            story: StoryId::Body,
        },
    ];
    let layout = layout(vec![letter(0, items)]);
    let (_, path) = export("paint", &layout, &doc(), &PdfOptions::default());
    let Some(img) = render(&path, 1, 288) else {
        return;
    };
    let px = |x: f32, y: f32| pixel_at(&img, 288, x, y);
    // Fill: y down from the top of the page.
    assert!(
        near(px(125.0, 110.0), [255, 0, 0], 10),
        "{:?}",
        px(125.0, 110.0)
    );
    assert!(is_white(px(98.0, 110.0)) && is_white(px(125.0, 122.0)) && is_white(px(152.0, 110.0)));
    assert!(
        near(px(220.0, 110.0), [0, 255, 0], 10),
        "{:?}",
        px(220.0, 110.0)
    );
    // Solid 2 pt line centred on y = 200.
    assert!(is_dark(px(200.0, 199.2)) && is_dark(px(200.0, 200.8)));
    assert!(is_white(px(200.0, 198.3)) && is_white(px(200.0, 201.7)));
    assert!(is_white(px(98.0, 200.0)) && is_white(px(302.0, 200.0)));
    // Double: strokes centred at 229 and 231, gap at 230.
    assert!(is_dark(px(200.0, 229.0)) && is_dark(px(200.0, 231.0)) && is_white(px(200.0, 230.0)));
    // Dash patterns: fraction of inked pixels along the centre row.
    let row_fraction = |y: f32| {
        let yy = (y * 4.0) as u32;
        let (x0, x1) = (110 * 4, 290 * 4);
        dark_count(&img, x0, yy, x1, yy + 1) as f32 / (x1 - x0) as f32
    };
    let (dotted, dashed, dash_dot) = (
        row_fraction(260.0),
        row_fraction(280.0),
        row_fraction(300.0),
    );
    assert!((dotted - 0.5).abs() < 0.12, "dotted {dotted}");
    assert!((dashed - 4.0 / 6.0).abs() < 0.12, "dashed {dashed}");
    assert!((dash_dot - 5.0 / 9.0).abs() < 0.12, "dash-dot {dash_dot}");
    // Wavy: ink above and below the stroke's own width.
    let wavy_rows = |dy: f32| {
        dark_count(
            &img,
            110 * 4,
            ((320.0 + dy) * 4.0) as u32,
            290 * 4,
            ((320.0 + dy) * 4.0) as u32 + 1,
        )
    };
    assert!(
        wavy_rows(-0.9) > 20 && wavy_rows(0.9) > 20,
        "wavy amplitude"
    );
    assert_eq!(
        dark_count(
            &img,
            110 * 4,
            (196.5 * 4.0) as u32,
            290 * 4,
            (196.5 * 4.0) as u32 + 1
        ),
        0
    );
    // Vertical blue border.
    assert!(
        near(px(400.0, 200.0), [0, 0, 255], 40),
        "{:?}",
        px(400.0, 200.0)
    );
    // Marks left blank.
    assert_eq!(dark_count(&img, 450 * 4, 100 * 4, 470 * 4, 120 * 4), 0);
    let mark_area = (450 * 4..510 * 4).flat_map(|x| (150 * 4..210 * 4).map(move |y| (x, y)));
    assert!(
        mark_area
            .clone()
            .all(|(x, y)| is_white(img.get_pixel(x, y).0)),
        "object placeholder mark is screen-only"
    );
}

#[test]
fn images_are_embedded_and_unknown_formats_get_a_placeholder() {
    let mut doc = doc();
    let png = add_image(
        &mut doc,
        solid_image(ImageFormat::Png, 30, 20, [0, 0, 255]),
        "png",
    );
    let jpeg = add_image(
        &mut doc,
        solid_image(ImageFormat::Jpeg, 30, 20, [0, 160, 0]),
        "jpeg",
    );
    let gif = add_image(
        &mut doc,
        solid_image(ImageFormat::Gif, 30, 20, [255, 128, 0]),
        "gif",
    );
    let bmp = add_image(
        &mut doc,
        solid_image(ImageFormat::Bmp, 30, 20, [200, 0, 200]),
        "bmp",
    );
    let webp = add_image(
        &mut doc,
        solid_image(ImageFormat::WebP, 30, 20, [0, 200, 200]),
        "webp",
    );
    let emf = add_image(
        &mut doc,
        vec![
            1, 0, 0, 0, 108, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 32, 69, 77, 70,
        ],
        "emf",
    );
    let svg = add_image(
        &mut doc,
        b"<svg xmlns='http://www.w3.org/2000/svg'/>".to_vec(),
        "svg",
    );
    let broken = add_image(
        &mut doc,
        b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR garbage".to_vec(),
        "png",
    );
    let page1 = letter(
        0,
        vec![
            image_item(100.0, 100.0, 60.0, 40.0, png),
            image_item(200.0, 100.0, 60.0, 40.0, jpeg),
            image_item(300.0, 100.0, 60.0, 40.0, gif),
            image_item(400.0, 100.0, 60.0, 40.0, bmp),
            image_item(100.0, 200.0, 60.0, 40.0, webp),
            image_item(200.0, 200.0, 60.0, 40.0, emf),
            image_item(300.0, 200.0, 60.0, 40.0, svg),
            image_item(400.0, 200.0, 60.0, 40.0, broken),
            image_item(100.0, 300.0, 60.0, 40.0, ImageId(999)),
        ],
    );
    // The same PNG again on page 2: embedded once.
    let page2 = letter(1, vec![image_item(72.0, 72.0, 120.0, 80.0, png)]);
    let layout = layout(vec![page1, page2]);
    let (_, path) = export("images", &layout, &doc, &PdfOptions::default());
    let Some(list) = tool("pdfimages", &["-list", s(&path)]) else {
        return;
    };
    let rows: Vec<Vec<String>> = list
        .lines()
        .skip(2)
        .map(|l| l.split_whitespace().map(str::to_owned).collect::<Vec<_>>())
        .filter(|c| c.len() > 10 && c[2] == "image")
        .collect();
    assert_eq!(
        rows.len(),
        6,
        "5 images on page 1, the PNG again on page 2:\n{list}"
    );
    assert!(rows.iter().all(|c| c[3] == "30" && c[4] == "20"), "{list}");
    // pdfimages -list columns: page num type width height color comp bpc enc interp object ID
    let objects: Vec<&str> = rows.iter().map(|c| c[11].as_str()).collect();
    assert_eq!(
        objects[0], objects[5],
        "the PNG is one object used twice:\n{list}"
    );
    assert!(
        rows.iter().any(|c| c[8] == "jpeg"),
        "JPEG kept as DCT:\n{list}"
    );

    let Some(img) = render(&path, 1, 72) else {
        return;
    };
    let px = |x: f32, y: f32| pixel_at(&img, 72, x, y);
    assert!(
        near(px(130.0, 120.0), [0, 0, 255], 8),
        "png {:?}",
        px(130.0, 120.0)
    );
    assert!(
        near(px(230.0, 120.0), [0, 160, 0], 24),
        "jpeg {:?}",
        px(230.0, 120.0)
    );
    assert!(
        near(px(330.0, 120.0), [255, 128, 0], 8),
        "gif {:?}",
        px(330.0, 120.0)
    );
    assert!(
        near(px(430.0, 120.0), [200, 0, 200], 8),
        "bmp {:?}",
        px(430.0, 120.0)
    );
    assert!(
        near(px(130.0, 220.0), [0, 200, 200], 8),
        "webp {:?}",
        px(130.0, 220.0)
    );
    // Image extents are exact: just outside is white.
    assert!(
        is_white(px(98.0, 120.0))
            && is_white(px(162.0, 120.0))
            && is_white(px(130.0, 98.0))
            && is_white(px(130.0, 142.0))
    );
    for (x, y) in [
        (230.0, 220.0),
        (330.0, 220.0),
        (430.0, 220.0),
        (130.0, 320.0),
    ] {
        assert!(
            near(px(x, y), [0xE7, 0xE6, 0xE6], 6),
            "placeholder at {x},{y}: {:?}",
            px(x, y)
        );
    }
}

#[test]
fn link_annotations_merge_per_line_and_internal_links_jump() {
    let Some(f) = carlito() else { return };
    let Some(b) = face("Calibri", true, false, "Carlito") else {
        return;
    };
    let site = link("https://example.com/axentra word");
    let mail = link("mailto:team@example.com");
    let mut items = Vec::new();
    // Line 1: one link over three runs.
    for mut r in line_of(
        &[(f, "Visit "), (b, "Axentra"), (f, " today")],
        11.0,
        72.0,
        100.0,
    ) {
        r.link = Some(site.clone());
        items.push(glyphs(r));
    }
    // An underline between the runs does not split the link.
    items.insert(
        2,
        Item::Line {
            x0: 72.0,
            y0: 102.0,
            x1: 150.0,
            y1: 102.0,
            width: 0.6,
            color: 0x0563C1,
            style: LineStyle::Solid,
        },
    );
    // Line 2: the same link wrapped, plain text, then another link.
    let parts = line_of(
        &[(f, "continued"), (f, " and "), (f, "mail us")],
        11.0,
        72.0,
        114.0,
    );
    for (i, mut r) in parts.into_iter().enumerate() {
        r.link = match i {
            0 => Some(site.clone()),
            2 => Some(mail.clone()),
            _ => None,
        };
        items.push(glyphs(r));
    }
    // Line 3: internal link to a bookmark on page 2.
    let mut internal = run(f, 11.0, "see Results", 72.0, 128.0);
    internal.link = Some(anchor_link("results"));
    items.push(glyphs(internal));
    // A link to a bookmark that does not exist: no annotation.
    let mut dangling = run(f, 11.0, "nowhere", 72.0, 142.0);
    dangling.link = Some(anchor_link("missing"));
    items.push(glyphs(dangling));

    let mut doc = aw_model::testing::doc_with_paragraphs(&["a", "b", "c", "Results"]);
    aw_model::testing::body_paragraph_mut(&mut doc, 3)
        .markers
        .push(Marker {
            offset: 0,
            kind: MarkerKind::BookmarkStart {
                id: 7,
                name: "Results".into(),
            },
        });
    let mut page2 = letter(1, vec![glyphs(run(f, 11.0, "Results", 72.0, 311.0))]);
    page2.lines.push(line_box(BlockPath(vec![3]), 0, 7, 300.0));
    let layout = layout(vec![letter(0, items), page2]);
    let (bytes, path) = export("links", &layout, &doc, &PdfOptions::default());

    assert_eq!(
        count(&bytes, b"/Subtype/Link"),
        4,
        "two rects for the wrapped link, one mailto, one internal"
    );
    assert_eq!(
        count(&bytes, b"/URI(https://example.com/axentra%20word)"),
        2
    );
    assert_eq!(count(&bytes, b"/URI(mailto:team@example.com)"), 1);
    let Some(urls) = tool("pdfinfo", &["-url", s(&path)]) else {
        return;
    };
    let url_rows = lines(&urls);
    assert!(
        url_rows
            .iter()
            .any(|l| l.starts_with('1') && l.ends_with("https://example.com/axentra%20word")),
        "{urls}"
    );
    assert!(
        url_rows
            .iter()
            .any(|l| l.ends_with("mailto:team@example.com")),
        "{urls}"
    );

    // Rectangles and the internal destination via qpdf's JSON, when qpdf is installed.
    let Some(json) = tool(
        "qpdf",
        &[
            "--json=1",
            "--json-key=objects",
            "--json-key=pages",
            s(&path),
        ],
    ) else {
        return;
    };
    let v: serde_json::Value = serde_json::from_str(&json).expect("qpdf json");
    let objects = v["objects"].as_object().expect("objects");
    let annots: Vec<&serde_json::Value> = objects
        .values()
        .filter(|o| o["/Subtype"] == "/Link")
        .collect();
    assert_eq!(annots.len(), 4);
    let rect = |o: &serde_json::Value| -> Vec<f64> {
        o["/Rect"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n.as_f64().unwrap())
            .collect()
    };
    let width_of = |parts: &[(aw_text::FaceId, &str)]| -> f64 {
        parts
            .iter()
            .map(|(fc, t)| f64::from(width(&run(*fc, 11.0, t, 0.0, 0.0))))
            .sum()
    };
    // PDF y is up: baseline 100 -> 692, 114 -> 678.
    let line1: Vec<Vec<f64>> = annots
        .iter()
        .map(|o| rect(o))
        .filter(|r| r[1] < 692.0 && r[3] > 692.0)
        .collect();
    assert_eq!(line1.len(), 1, "one rectangle for three runs: {line1:?}");
    let expected = 72.0 + width_of(&[(f, "Visit "), (b, "Axentra"), (f, " today")]);
    assert!(
        (line1[0][0] - 72.0).abs() < 0.01 && (line1[0][2] - expected).abs() < 0.05,
        "{line1:?} vs {expected}"
    );
    let line2: Vec<Vec<f64>> = annots
        .iter()
        .map(|o| rect(o))
        .filter(|r| r[1] < 678.0 && r[3] > 678.0)
        .collect();
    assert_eq!(line2.len(), 2, "{line2:?}");
    let mail_x0 = 72.0 + width_of(&[(f, "continued"), (f, " and ")]);
    assert!(
        line2.iter().any(|r| (r[0] - mail_x0).abs() < 0.05),
        "{line2:?} vs {mail_x0}"
    );
    // The internal link points at page 2, at the bookmarked line's top (792 - 300).
    let internal = annots
        .iter()
        .find(|o| !o["/Dest"].is_null())
        .expect("internal link has a /Dest");
    assert_eq!(internal["/Contents"], "Go to results");
    let dest = &objects[internal["/Dest"].as_str().unwrap()];
    let page2 = v["pages"][1]["object"].as_str().unwrap();
    assert_eq!(dest[0], page2, "{dest}");
    assert_eq!(dest[1], "/XYZ");
    assert_eq!(
        (dest[2].as_f64(), dest[3].as_f64()),
        (Some(72.0), Some(492.0)),
        "{dest}"
    );
}

#[test]
fn bookmarks_from_headings() {
    let Some(f) = carlito() else { return };
    let mut l = layout(vec![
        letter(0, vec![glyphs(run(f, 16.0, "Introduction", 72.0, 100.0))]),
        letter(1, vec![glyphs(run(f, 16.0, "Results", 72.0, 100.0))]),
    ]);
    let heading = |level, text: &str, page| HeadingEntry {
        level,
        text: text.into(),
        page,
        y: 84.0,
        path: BlockPath::default(),
    };
    l.headings = vec![
        heading(0, "Introduction", 0),
        heading(1, "Background", 0),
        heading(0, "Results", 1),
        heading(1, "Ünïcødé", 1),
    ];
    let opts = PdfOptions {
        bookmarks: true,
        ..PdfOptions::default()
    };
    let (bytes, path) = export("bookmarks", &l, &doc(), &opts);
    assert!(count(&bytes, b"/Outlines") >= 1);
    if let Some(xml) = tool("pdftohtml", &["-xml", "-stdout", "-i", "-q", s(&path)]) {
        let outline: Vec<&str> = xml
            .lines()
            .filter(|l| l.contains("<item") || l.contains("outline>"))
            .map(str::trim)
            .collect();
        let joined = outline.join("");
        assert!(joined.contains(r#"<item page="1">Introduction</item><outline><item page="1">Background</item></outline><item page="2">Results</item><outline><item page="2">Ünïcødé</item></outline>"#), "{joined}");
    }
    // Off: no outline.
    let (bytes, _) = export("no-bookmarks", &l, &doc(), &PdfOptions::default());
    assert_eq!(count(&bytes, b"/Outlines"), 0);
    // With a page range the second page's headings move to page 1.
    let opts = PdfOptions {
        bookmarks: true,
        pages: Some((1, 1)),
        ..PdfOptions::default()
    };
    let (_, path) = export("bookmarks-range", &l, &doc(), &opts);
    if let Some(xml) = tool("pdftohtml", &["-xml", "-stdout", "-i", "-q", s(&path)]) {
        assert!(xml.contains(r#"<item page="1">Results</item>"#), "{xml}");
        assert!(!xml.contains("Introduction</item>"), "{xml}");
    }
}

#[test]
fn metadata_title_author_creator_date() {
    let Some(f) = carlito() else { return };
    let layout = layout(vec![letter(
        0,
        vec![glyphs(run(f, 11.0, "Metadata", 72.0, 100.0))],
    )]);
    let mut doc = doc();
    let core = Arc::make_mut(&mut doc.core);
    core.title = Some("From the document".into());
    core.creator = Some("Doc Author".into());
    core.subject = Some("Subject line".into());
    core.keywords = Some("one, two".into());
    let opts = PdfOptions {
        title: Some("Quarterly Report".into()),
        creation_date: Some(PdfDateTime::new(2026, 10, 21).with_time(10, 0, 0)),
        ..PdfOptions::default()
    };
    let (_, path) = export("metadata", &layout, &doc, &opts);
    let Some(info) = tool("pdfinfo", &["-isodates", s(&path)]) else {
        return;
    };
    assert_eq!(
        info_field(&info, "Title"),
        Some("Quarterly Report"),
        "{info}"
    );
    assert_eq!(info_field(&info, "Author"), Some("Doc Author"), "{info}");
    assert_eq!(info_field(&info, "Subject"), Some("Subject line"), "{info}");
    assert_eq!(info_field(&info, "Keywords"), Some("one, two"), "{info}");
    assert_eq!(info_field(&info, "Creator"), Some("Axentra Word"), "{info}");
    assert!(
        info_field(&info, "Producer").is_some_and(|p| p.starts_with("Axentra Word")),
        "{info}"
    );
    assert_eq!(
        info_field(&info, "CreationDate"),
        Some("2026-10-21T10:00:00Z"),
        "{info}"
    );
    assert_eq!(info_field(&info, "Metadata Stream"), Some("yes"), "{info}");

    // Document properties off and no date: nothing but creator/producer.
    let opts = PdfOptions {
        omit_document_properties: true,
        ..PdfOptions::default()
    };
    let (_, path) = export("metadata-omitted", &layout, &doc, &opts);
    let info = tool("pdfinfo", &[s(&path)]).unwrap();
    assert_eq!(info_field(&info, "Title"), None, "{info}");
    assert_eq!(info_field(&info, "Author"), None, "{info}");
    assert_eq!(info_field(&info, "CreationDate"), None, "{info}");
    assert_eq!(info_field(&info, "Creator"), Some("Axentra Word"), "{info}");
}

#[test]
fn pdfa_2b_export_validates() {
    let Some(f) = carlito() else { return };
    let mut doc = doc();
    let png = add_image(
        &mut doc,
        solid_image(ImageFormat::Png, 16, 16, [10, 20, 200]),
        "png",
    );
    let jpeg = add_image(
        &mut doc,
        solid_image(ImageFormat::Jpeg, 16, 16, [10, 200, 20]),
        "jpg",
    );
    let gif = add_image(
        &mut doc,
        solid_image(ImageFormat::Gif, 16, 16, [200, 20, 10]),
        "gif",
    );
    let mut linked = run(f, 11.0, "Archived link", 72.0, 100.0);
    linked.link = Some(link("https://example.org/"));
    let mut missing = run(f, 11.0, "x\u{E000}y", 72.0, 130.0);
    // A .notdef glyph (forbidden in PDF/A) in the middle: dropped, the rest kept.
    missing.glyphs[1].gid = 0;
    let mut bold = run(f, 11.0, "synthetic bold", 72.0, 150.0);
    bold.synthetic_bold = true;
    let items = vec![
        glyphs(linked),
        glyphs(missing),
        glyphs(bold),
        image_item(72.0, 200.0, 32.0, 32.0, png),
        image_item(120.0, 200.0, 32.0, 32.0, jpeg),
        image_item(170.0, 200.0, 32.0, 32.0, gif),
        fill(72.0, 300.0, 100.0, 10.0, 0xFFFF00),
    ];
    let mut l = layout(vec![letter(0, items)]);
    l.headings = vec![HeadingEntry {
        level: 0,
        text: "Archived link".into(),
        page: 0,
        y: 88.0,
        path: BlockPath::default(),
    }];
    let opts = PdfOptions {
        pdfa: true,
        bookmarks: true,
        title: Some("Archive".into()),
        creation_date: Some(PdfDateTime::new(2026, 10, 21)),
        ..PdfOptions::default()
    };
    let (bytes, path) = export("pdfa", &l, &doc, &opts);
    let xmp = String::from_utf8_lossy(&bytes);
    assert!(
        xmp.contains("pdfaid:part") && xmp.contains("pdfaid:conformance"),
        "XMP identification"
    );
    assert_eq!(count(&bytes, b"/Interpolate true"), 0);
    assert!(count(&bytes, b"/OutputIntents") >= 1);
    let Some(meta) = tool("pdfinfo", &["-meta", s(&path)]) else {
        return;
    };
    assert!(
        meta.contains("<pdfaid:part>2</pdfaid:part>")
            && meta.contains("<pdfaid:conformance>B</pdfaid:conformance>"),
        "{meta}"
    );
    let text = tool("pdftotext", &[s(&path), "-"]).unwrap();
    assert!(
        text.contains("Archived link") && text.contains("synthetic bold"),
        "{text}"
    );
    let list = tool("pdfimages", &["-list", s(&path)]).unwrap();
    assert_eq!(
        list.lines()
            .skip(2)
            .filter(|l| l.contains(" image "))
            .count(),
        3,
        "{list}"
    );

    // Without an explicit date PDF/A falls back to the document's dates.
    let core = Arc::make_mut(&mut doc.core);
    core.created = Some("2025-03-04T05:06:07Z".into());
    let opts = PdfOptions {
        pdfa: true,
        ..PdfOptions::default()
    };
    let (_, path) = export("pdfa-docdate", &l, &doc, &opts);
    let info = tool("pdfinfo", &["-isodates", s(&path)]).unwrap();
    assert_eq!(
        info_field(&info, "CreationDate"),
        Some("2025-03-04T05:06:07Z"),
        "{info}"
    );
}

#[test]
fn malformed_layouts_do_not_panic() {
    let Some(f) = carlito() else { return };
    let mut doc = doc();
    let bad_image = add_image(&mut doc, vec![0xFF, 0xD8, 0xFF, 0xC0, 0, 0], "jpeg");
    let mut weird = run(f, 11.0, "aé€😀", 72.0, 100.0);
    for g in &mut weird.glyphs {
        g.text_start = g.text_start.wrapping_add(1); // lands inside multi-byte chars
        g.text_end = g.text_end.wrapping_mul(7);
    }
    weird.glyphs.push(aw_layout::PlacedGlyph {
        gid: u16::MAX,
        x: f32::NAN,
        y: f32::INFINITY,
        advance: -5.0,
        text_start: 99,
        text_end: 2,
    });
    let mut zero = run(f, 0.0, "zero size", 72.0, 120.0);
    zero.size = 0.0;
    let mut nan = run(f, 11.0, "nan size", 72.0, 140.0);
    nan.size = f32::NAN;
    let mut nan_origin = run(f, 11.0, "nan origin", f32::NAN, 160.0);
    nan_origin.origin.1 = f32::INFINITY;
    let mut huge = run(f, 11.0, "huge", 72.0, 180.0);
    huge.size = 1.0e12;
    let mut empty_face = run(f, 11.0, "empty face", 72.0, 200.0);
    empty_face.face = aw_text::FaceId(0);
    let mut unknown_face = run(f, 11.0, "unknown face", 72.0, 220.0);
    unknown_face.face = aw_text::FaceId(4_000_000);
    let mut empty_glyphs = run(f, 11.0, "", 72.0, 240.0);
    empty_glyphs.link = Some(link("https://example.com/"));
    let mut nan_link = run(f, 11.0, "nan link", 72.0, 260.0);
    nan_link.link = Some(link("https://example.com/"));
    nan_link.glyphs[0].x = f32::NAN;
    nan_link.glyphs[0].advance = f32::INFINITY;
    let mut empty_link = run(f, 11.0, "empty url", 72.0, 280.0);
    empty_link.link = Some(link("   "));
    let items = vec![
        glyphs(weird),
        glyphs(zero),
        glyphs(nan),
        glyphs(nan_origin),
        glyphs(huge),
        glyphs(empty_face),
        glyphs(unknown_face),
        glyphs(empty_glyphs),
        glyphs(nan_link),
        glyphs(empty_link),
        fill(f32::NAN, 0.0, 10.0, 10.0, 0),
        fill(10.0, 10.0, 0.0, 10.0, 0),
        fill(10.0, 10.0, f32::INFINITY, 10.0, 0),
        fill(1.0e30, 10.0, 10.0, 10.0, 0),
        Item::Line {
            x0: 10.0,
            y0: 10.0,
            x1: 10.0,
            y1: 10.0,
            width: 1.0,
            color: 0,
            style: LineStyle::Wavy,
        },
        Item::Line {
            x0: 10.0,
            y0: 10.0,
            x1: 1.0e5,
            y1: 10.0,
            width: 0.1,
            color: 0,
            style: LineStyle::Wavy,
        },
        Item::Line {
            x0: 10.0,
            y0: 10.0,
            x1: 50.0,
            y1: 10.0,
            width: f32::NAN,
            color: 0,
            style: LineStyle::Dotted,
        },
        Item::Line {
            x0: 10.0,
            y0: 10.0,
            x1: 50.0,
            y1: 10.0,
            width: -1.0,
            color: 0,
            style: LineStyle::Double,
        },
        Item::Line {
            x0: 10.0,
            y0: f32::NAN,
            x1: 50.0,
            y1: 10.0,
            width: 1.0,
            color: 0,
            style: LineStyle::Solid,
        },
        Item::Line {
            x0: 10.0,
            y0: 10.0,
            x1: 50.0,
            y1: 10.0,
            width: 1.0e9,
            color: 0xFFFFFFFF,
            style: LineStyle::DashDot,
        },
        image_item(10.0, 10.0, 10.0, 10.0, bad_image),
        image_item(10.0, 10.0, -10.0, 0.0, bad_image),
        image_item(f32::NAN, 10.0, 10.0, 10.0, ImageId(u32::MAX)),
    ];
    let mut bad_page = letter(1, Vec::new());
    bad_page.width = 0.0;
    bad_page.height = f32::NAN;
    let mut huge_page = letter(2, Vec::new());
    huge_page.width = 1.0e9;
    let mut l = layout(vec![letter(0, items), bad_page, huge_page]);
    l.headings = vec![
        HeadingEntry {
            level: 200,
            text: "\u{0}\u{1}".into(),
            page: 0,
            y: f32::NAN,
            path: BlockPath::default(),
        },
        HeadingEntry {
            level: 0,
            text: "Beyond".into(),
            page: 99,
            y: 0.0,
            path: BlockPath::default(),
        },
        HeadingEntry {
            level: 3,
            text: "x".repeat(10_000),
            page: 2,
            y: -50.0,
            path: BlockPath::default(),
        },
    ];
    for pdfa in [false, true] {
        let opts = PdfOptions {
            pdfa,
            bookmarks: true,
            title: Some("\u{0}".repeat(40_000)),
            creation_date: Some(PdfDateTime {
                year: 60_000,
                month: 99,
                day: 0,
                hour: 77,
                minute: 99,
                second: 99,
                utc_offset_minutes: i16::MIN,
            }),
            ..PdfOptions::default()
        };
        let (_, path) = export(
            if pdfa { "malformed-pdfa" } else { "malformed" },
            &l,
            &doc,
            &opts,
        );
        let Some(info) = tool("pdfinfo", &["-f", "1", "-l", "3", s(&path)]) else {
            return;
        };
        assert_eq!(info_field(&info, "Pages"), Some("3"), "{info}");
        let sizes = page_sizes(&info);
        assert_eq!(
            sizes[1],
            (612.0, 792.0),
            "invalid page size falls back to Letter"
        );
        assert_eq!(sizes[2].0, 14_400.0, "huge page clamped");
    }
}

#[test]
fn empty_layout_gives_one_blank_page() {
    let l = layout(Vec::new());
    let (_, path) = export("empty", &l, &doc(), &PdfOptions::default());
    let Some(info) = tool("pdfinfo", &[s(&path)]) else {
        return;
    };
    assert_eq!(info_field(&info, "Pages"), Some("1"), "{info}");
    let opts = PdfOptions {
        pages: Some((3, 4)),
        pdfa: true,
        ..PdfOptions::default()
    };
    assert!(export_pdf(&l, &doc(), fonts(), &opts).is_ok());
}

#[test]
fn image_that_fails_late_decoding_falls_back_to_a_placeholder() {
    // Valid PNG header (so both header probes accept it) but corrupt pixel data: krilla
    // only fails when it decodes at `finish`, and the export retries with a placeholder.
    let mut png = solid_image(ImageFormat::Png, 64, 64, [0, 0, 255]);
    let idat = png
        .windows(4)
        .position(|w| w == b"IDAT")
        .expect("IDAT chunk");
    for b in &mut png[idat + 4..idat + 24] {
        *b ^= 0x5A;
    }
    let mut doc = doc();
    let broken = add_image(&mut doc, png, "png");
    let good = add_image(
        &mut doc,
        solid_image(ImageFormat::Png, 8, 8, [0, 200, 0]),
        "png",
    );
    let layout = layout(vec![letter(
        0,
        vec![
            image_item(100.0, 100.0, 64.0, 64.0, broken),
            image_item(200.0, 100.0, 64.0, 64.0, good),
        ],
    )]);
    for pdfa in [false, true] {
        let opts = PdfOptions {
            pdfa,
            creation_date: Some(PdfDateTime::new(2026, 10, 21)),
            ..PdfOptions::default()
        };
        let (_, path) = export(&format!("late-image-{pdfa}"), &layout, &doc, &opts);
        let Some(img) = render(&path, 1, 72) else {
            return;
        };
        assert!(
            near(pixel_at(&img, 72, 132.0, 132.0), [0xE7, 0xE6, 0xE6], 6),
            "placeholder"
        );
        assert!(
            near(pixel_at(&img, 72, 232.0, 132.0), [0, 200, 0], 8),
            "the good image survives"
        );
    }
}

#[test]
fn tiny_font_sizes_never_write_out_of_range_numbers() {
    // A 1e-30 pt run used to turn its positions (points / size) into numbers like
    // -3.7e33 in the content stream, which qpdf and other readers reject.
    let Some(f) = carlito() else { return };
    let mut tiny = run(f, 11.0, "tiny", 72.0, 100.0);
    tiny.size = 1.0e-30;
    let mut small = run(f, 11.0, "small", 72.0, 120.0);
    small.size = 0.2;
    let normal = run(f, 11.0, "normal", 72.0, 140.0);
    let l = layout(vec![letter(
        0,
        vec![glyphs(tiny), glyphs(small), glyphs(normal)],
    )]);
    let (bytes, path) = export("tiny-size", &l, &doc(), &PdfOptions::default());
    assert_eq!(count(&bytes, b"inf"), 0);
    assert_eq!(count(&bytes, b"NaN"), 0);
    if let Some(text) = tool("pdftotext", &[s(&path), "-"]) {
        assert!(text.contains("normal"), "{text}");
        assert!(
            !text.contains("tiny"),
            "a sub-0.1 pt run is not drawn: {text}"
        );
    }
    // qpdf --check parses every content stream number (skipped when qpdf is missing).
    match std::process::Command::new("qpdf")
        .args(["--check", s(&path)])
        .output()
    {
        Ok(out) => assert!(
            out.status.success(),
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
        Err(_) => eprintln!("skipping qpdf check: qpdf is not installed"),
    }
}

#[test]
fn many_damaged_images_become_placeholders_in_one_export() {
    // Truncated or corrupted media pass the header probes and only fail when krilla
    // decodes them. The export used to give up after six retries (one per image).
    let mut doc = doc();
    let mut items = Vec::new();
    for i in 0..12u8 {
        let mut png = solid_image(ImageFormat::Png, 64, 64, [0, 0, 255 - i]);
        let idat = png
            .windows(4)
            .position(|w| w == b"IDAT")
            .expect("IDAT chunk");
        for b in &mut png[idat + 4..idat + 24] {
            *b ^= 0x5A;
        }
        let id = add_image(&mut doc, png, "png");
        let (col, row) = (f32::from(i % 6), f32::from(i / 6));
        items.push(image_item(
            72.0 + 70.0 * col,
            100.0 + 70.0 * row,
            64.0,
            64.0,
            id,
        ));
    }
    let good = add_image(
        &mut doc,
        solid_image(ImageFormat::Png, 8, 8, [0, 200, 0]),
        "png",
    );
    items.push(image_item(72.0, 300.0, 64.0, 64.0, good));
    let l = layout(vec![letter(0, items)]);
    for pdfa in [false, true] {
        let opts = PdfOptions {
            pdfa,
            creation_date: Some(PdfDateTime::new(2026, 10, 21)),
            ..PdfOptions::default()
        };
        let (_, path) = export(&format!("damaged-images-{pdfa}"), &l, &doc, &opts);
        let Some(img) = render(&path, 1, 72) else {
            return;
        };
        for (x, y) in [(104.0, 132.0), (454.0, 132.0), (454.0, 202.0)] {
            assert!(
                near(pixel_at(&img, 72, x, y), [0xE7, 0xE6, 0xE6], 6),
                "placeholder at {x},{y}"
            );
        }
        assert!(
            near(pixel_at(&img, 72, 104.0, 332.0), [0, 200, 0], 8),
            "the good image survives"
        );
    }
}

#[test]
fn over_long_glyph_text_ranges_still_pass_pdfa() {
    // Every glyph claiming the whole 40k-char text used to become a 40k-char ActualText
    // string, which PDF/A forbids (TooLongString), so the export failed.
    let Some(f) = carlito() else { return };
    let text = "x".repeat(40_000);
    let mut r = run(f, 11.0, "ab", 72.0, 100.0);
    r.text = text.clone();
    for g in &mut r.glyphs {
        g.text_start = 0;
        g.text_end = text.len() as u32;
    }
    let l = layout(vec![letter(0, vec![glyphs(r)])]);
    let opts = PdfOptions {
        pdfa: true,
        creation_date: Some(PdfDateTime::new(2026, 10, 21)),
        ..PdfOptions::default()
    };
    let (bytes, _) = export("long-cluster-pdfa", &l, &doc(), &opts);
    assert!(
        bytes.len() < 200_000,
        "no 40k-char strings: {}",
        bytes.len()
    );
}

#[test]
fn raised_glyphs_in_synthetic_italic_keep_their_x() {
    // The italic shear is about the run's baseline; a glyph raised by PlacedGlyph::y must
    // not be pushed right by the shear (the screen slants each glyph about its origin).
    let Some(f) = carlito() else { return };
    let mut upright = run(f, 40.0, "I", 100.0, 200.0);
    upright.glyphs[0].y = -60.0;
    let mut italic = upright.clone();
    italic.origin.0 = 300.0;
    italic.synthetic_italic = true;
    let l = layout(vec![letter(0, vec![glyphs(upright), glyphs(italic)])]);
    let (_, path) = export("italic-raised", &l, &doc(), &PdfOptions::default());
    let Some(img) = render(&path, 1, 144) else {
        return;
    };
    // Both glyphs sit around y = 200 - 60 = 140 (cap height ~26 pt above).
    let k = 2.0;
    let (y0, y1) = ((116.0 * k) as u32, (140.0 * k) as u32);
    let a = ink_mean_x(&img, (90.0 * k) as u32, (140.0 * k) as u32, y0, y1).unwrap() / k;
    let b = ink_mean_x(&img, (290.0 * k) as u32, (340.0 * k) as u32, y0, y1).unwrap() / k;
    // Same mean x relative to the origin, up to the glyph's own slant (0.21 * ~13 pt).
    let shift = (b - 300.0) - (a - 100.0);
    assert!(
        shift > 0.5 && shift < 5.0,
        "sheared about the glyph, not the baseline: {shift}"
    );
}

#[test]
fn right_to_left_and_cjk_text_extracts_in_logical_order() {
    // RTL runs arrive in visual order (clusters decreasing); the PDF must still copy as
    // logical text. CJK comes from a font collection (.ttc) face.
    let (Some(hebrew), Some(arabic)) = (
        face("Noto Sans Hebrew", false, false, "Noto Sans Hebrew"),
        face("Noto Naskh Arabic", false, false, "Noto Naskh Arabic"),
    ) else {
        return;
    };
    let rtl = aw_text::ShapeFeatures {
        rtl: true,
        ..aw_text::ShapeFeatures::default()
    };
    let he = run_with(hebrew, 14.0, "שלום עולם", 72.0, 100.0, &rtl);
    assert!(
        he.glyphs.first().unwrap().text_start > he.glyphs.last().unwrap().text_start,
        "visual order"
    );
    let ar = run_with(arabic, 14.0, "مرحبا بالعالم", 72.0, 140.0, &rtl);
    let mut items = vec![glyphs(he), glyphs(ar)];
    let cjk = face("Noto Sans CJK JP", false, false, "Noto Sans CJK JP");
    if let Some(cjk) = cjk {
        items.push(glyphs(run(cjk, 14.0, "日本語のテキスト", 72.0, 180.0)));
    }
    let l = layout(vec![letter(0, items)]);
    for pdfa in [false, true] {
        let opts = PdfOptions {
            pdfa,
            creation_date: Some(PdfDateTime::new(2026, 10, 21)),
            ..PdfOptions::default()
        };
        let (_, path) = export(&format!("rtl-cjk-{pdfa}"), &l, &doc(), &opts);
        let Some(text) = tool("pdftotext", &[s(&path), "-"]) else {
            return;
        };
        // Drop the bidi embedding marks pdftotext adds around RTL lines.
        let text: String = text
            .chars()
            .filter(|c| !('\u{202A}'..='\u{202E}').contains(c))
            .collect();
        assert!(text.contains("שלום עולם"), "{text}");
        assert!(text.contains("مرحبا بالعالم"), "{text}");
        if cjk.is_some() {
            assert!(text.contains("日本語のテキスト"), "{text}");
            let fonts_out = tool("pdffonts", &[s(&path)]).unwrap();
            let line = fonts_out
                .lines()
                .find(|l| l.contains("NotoSansCJK"))
                .unwrap_or_else(|| panic!("{fonts_out}"));
            assert!(line.contains(" yes yes yes "), "{fonts_out}");
        }
    }
}

#[test]
fn a_run_of_25000_glyphs_passes_pdfa_and_keeps_its_text() {
    // One draw call per run used to write one 50 KB text string: PDF/A's 32767-byte
    // string limit failed the export (TooLongString).
    let Some(f) = carlito() else { return };
    let text = "abcdefghij".repeat(2_500);
    let mut r = run(f, 1.0, &text, 0.0, 100.0);
    r.synthetic_italic = true;
    let x_last = r.glyphs.last().unwrap().x;
    let l = layout(vec![page(0, (14_400.0, 792.0), vec![glyphs(r)])]);
    let opts = PdfOptions {
        pdfa: true,
        creation_date: Some(PdfDateTime::new(2026, 10, 21)),
        ..PdfOptions::default()
    };
    let (_, path) = export("huge-run-pdfa", &l, &doc(), &opts);
    let Some(bbox) = tool("pdftotext", &["-bbox", s(&path), "-"]) else {
        return;
    };
    let words: Vec<&str> = bbox.lines().filter(|l| l.contains("<word ")).collect();
    let joined: String = words
        .iter()
        .filter_map(|l| l.split('>').nth(1)?.split('<').next())
        .collect();
    assert_eq!(joined.len(), text.len(), "all text extracts");
    // The last glyph still lands where layout put it (chunks continue the pen).
    let last = words.last().unwrap();
    let x_max: f32 = last
        .split("xMax=\"")
        .nth(1)
        .and_then(|v| v.split('"').next())
        .and_then(|v| v.parse().ok())
        .unwrap();
    assert!(
        (x_max - (x_last + 0.5)).abs() < 1.0,
        "xMax {x_max} vs last glyph at {x_last}"
    );
}
