//! Export throughput. Run with
//! `cargo test -p aw-pdf --release --test perf -- --ignored --nocapture`.

mod common;

use std::time::Instant;

use aw_layout::{Item, LineStyle};
use aw_pdf::{PdfDateTime, PdfOptions, export_pdf};
use common::*;

const WORDS: &[&str] = &[
    "the",
    "quick",
    "brown",
    "fox",
    "jumps",
    "over",
    "lazy",
    "dog",
    "document",
    "export",
    "Axentra",
    "paragraph",
    "layout",
    "glyph",
    "kerning",
    "justified",
    "table",
    "margin",
    "section",
    "header",
    "footer",
    "number",
    "Œuvre",
    "naïve",
    "façade",
    "résumé",
    "1234",
    "(note)",
    "“quoted”",
    "—",
    "end.",
];

#[test]
#[ignore = "performance check: run in release with --ignored"]
fn hundred_pages_under_two_seconds() {
    let Some(regular) = carlito() else { return };
    let Some(bold) = face("Calibri", true, false, "Carlito") else {
        return;
    };
    let mut pages = Vec::with_capacity(100);
    let mut seed = 7usize;
    let mut runs = 0usize;
    for p in 0..100 {
        let mut items = Vec::new();
        for line in 0..46 {
            let baseline = 84.0 + line as f32 * 13.43;
            let mut x = 72.0;
            // One run per word, as justified text produces.
            for w in 0..12 {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                let word = WORDS[(seed >> 8) % WORDS.len()];
                let face = if (seed >> 4).is_multiple_of(9) {
                    bold
                } else {
                    regular
                };
                let mut r = run(face, 11.0, &format!("{word} "), x, baseline);
                if w == 3 && line % 5 == 0 {
                    r.link = Some(link("https://example.com/"));
                    items.push(Item::Line {
                        x0: x,
                        y0: baseline + 1.5,
                        x1: x + width(&r),
                        y1: baseline + 1.5,
                        width: 0.6,
                        color: 0x0563C1,
                        style: LineStyle::Solid,
                    });
                }
                x += width(&r) + 0.8;
                items.push(glyphs(r));
                runs += 1;
            }
        }
        items.push(fill(72.0, 740.0, 468.0, 12.0, 0xF2F2F2));
        items.push(glyphs(run(
            regular,
            9.0,
            &format!("Page {}", p + 1),
            290.0,
            760.0,
        )));
        pages.push(letter(p, items));
    }
    let layout = layout(pages);
    let doc = doc();
    let opts = PdfOptions {
        creation_date: Some(PdfDateTime::new(2026, 10, 21)),
        ..PdfOptions::default()
    };
    // Warm the FontSystem's lazy state outside the measurement.
    let _ = fonts().face_data(regular);

    let start = Instant::now();
    let bytes = export_pdf(&layout, &doc, fonts(), &opts).expect("export");
    let elapsed = start.elapsed();
    println!(
        "100 pages, {runs} glyph runs: {:.0} ms, {} KiB",
        elapsed.as_secs_f64() * 1000.0,
        bytes.len() / 1024
    );
    let path = write_pdf("perf-100", &bytes);
    if let Some(info) = tool("pdfinfo", &[s(&path)]) {
        assert!(info.contains("Pages:           100"), "{info}");
    }
    if cfg!(debug_assertions) {
        println!("(debug build: the 2 s limit applies to optimised builds only)");
    } else {
        assert!(elapsed.as_secs_f64() < 2.0, "export took {elapsed:?}");
    }
}
