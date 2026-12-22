//! Shared helpers for the aw-pdf integration tests: hand-built layouts from text shaped
//! with the real `FontSystem`, generated images, and poppler-utils wrappers that skip
//! cleanly when a tool or font is missing.

#![allow(dead_code)]

use std::io::{Cursor, ErrorKind};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, OnceLock};

use aw_layout::{GlyphRun, Item, LayoutDoc, LineBox, Page, PlacedGlyph, Rect};
use aw_model::{BlockPath, Document, Hyperlink, ImageId, Rgb, StoryId};
use aw_text::{FaceId, FontSystem, ShapeFeatures};
use image::{DynamicImage, ImageFormat, RgbImage};

pub const LETTER: (f32, f32) = (612.0, 792.0);

/// One `FontSystem` for all tests in a binary (loading system fonts is slow).
pub fn fonts() -> &'static FontSystem {
    static FONTS: OnceLock<FontSystem> = OnceLock::new();
    FONTS.get_or_init(FontSystem::new)
}

/// The face for `family` when it resolves to the installed substitute `expect`;
/// prints a skip message and returns `None` otherwise.
pub fn face(family: &str, bold: bool, italic: bool, expect: &str) -> Option<FaceId> {
    let fs = fonts();
    let id = fs.resolve(family, bold, italic);
    let info = fs.face_info(id);
    if info.family.eq_ignore_ascii_case(expect) {
        Some(id)
    } else {
        eprintln!(
            "skipping: font {expect} is not installed (resolved {family:?} to {:?})",
            info.family
        );
        None
    }
}

/// Carlito (the Calibri substitute) regular, or a skip.
pub fn carlito() -> Option<FaceId> {
    face("Calibri", false, false, "Carlito")
}

/// Shape `text` and place it with its baseline origin at `(x, baseline)`.
pub fn run(face: FaceId, size: f32, text: &str, x: f32, baseline: f32) -> GlyphRun {
    run_with(face, size, text, x, baseline, &ShapeFeatures::default())
}

/// [`run`] with explicit shaping features (e.g. `rtl` for Hebrew/Arabic: the glyphs come
/// back in visual order, as layout places them).
pub fn run_with(
    face: FaceId,
    size: f32,
    text: &str,
    x: f32,
    baseline: f32,
    features: &ShapeFeatures,
) -> GlyphRun {
    let shaped = fonts().shape(face, size, text, features);
    let mut glyphs = Vec::with_capacity(shaped.len());
    let mut pen = 0.0;
    // A cluster ends where the next cluster (in text order) starts. Glyphs are in visual
    // order, so for right-to-left text the next cluster comes earlier in the list.
    let mut starts: Vec<u32> = shaped.iter().map(|g| g.cluster).collect();
    starts.sort_unstable();
    starts.dedup();
    for g in shaped.iter() {
        let start = g.cluster;
        let end = starts
            .get(starts.partition_point(|&c| c <= start))
            .copied()
            .unwrap_or(text.len() as u32);
        glyphs.push(PlacedGlyph {
            gid: g.gid,
            x: pen + g.x_offset,
            y: -g.y_offset,
            advance: g.x_advance,
            text_start: start,
            text_end: end,
        });
        pen += g.x_advance;
    }
    GlyphRun {
        face,
        size,
        color: 0x000000,
        origin: (x, baseline),
        glyphs,
        text: text.into(),
        synthetic_bold: false,
        synthetic_italic: false,
        link: None,
        story: StoryId::Body,
    }
}

/// Total advance of a run (points).
pub fn width(run: &GlyphRun) -> f32 {
    run.glyphs.iter().map(|g| g.advance).sum()
}

/// Runs laid out left to right on one baseline starting at `x`; returns them in order.
pub fn line_of(parts: &[(FaceId, &str)], size: f32, x: f32, baseline: f32) -> Vec<GlyphRun> {
    let mut pen = x;
    parts
        .iter()
        .map(|(face, text)| {
            let r = run(*face, size, text, pen, baseline);
            pen += width(&r);
            r
        })
        .collect()
}

pub fn link(url: &str) -> Arc<Hyperlink> {
    Arc::new(Hyperlink {
        url: Some(url.into()),
        anchor: None,
        tooltip: None,
        history: true,
        extra_attrs: Vec::new(),
    })
}

pub fn anchor_link(name: &str) -> Arc<Hyperlink> {
    Arc::new(Hyperlink {
        url: None,
        anchor: Some(name.into()),
        tooltip: Some(format!("Go to {name}")),
        history: false,
        extra_attrs: Vec::new(),
    })
}

/// A page of `width` x `height` points with 1-inch margins.
pub fn page(index: usize, size: (f32, f32), items: Vec<Item>) -> Page {
    let (width, height) = size;
    Page {
        index,
        width,
        height,
        section: 0,
        number: index as u32 + 1,
        number_text: (index + 1).to_string(),
        body: Rect::new(72.0, 72.0, width - 144.0, height - 144.0),
        header: Rect::new(72.0, 36.0, width - 144.0, 36.0),
        footer: Rect::new(72.0, height - 72.0, width - 144.0, 36.0),
        items,
        lines: Vec::new(),
        objects: Vec::new(),
        cells: Vec::new(),
    }
}

pub fn letter(index: usize, items: Vec<Item>) -> Page {
    page(index, LETTER, items)
}

pub fn layout(pages: Vec<Page>) -> LayoutDoc {
    LayoutDoc {
        pages,
        headings: Vec::new(),
    }
}

/// A body line box for internal-link targets.
pub fn line_box(path: BlockPath, start: u32, end: u32, y: f32) -> LineBox {
    LineBox {
        story: StoryId::Body,
        path,
        start,
        end,
        ends_paragraph: true,
        rect: Rect::new(72.0, y, 468.0, 14.0),
        baseline: y + 11.0,
        text_top: y,
        text_height: 13.4,
        carets: vec![(start, 72.0), (end, 100.0)],
        cell: None,
    }
}

pub fn glyphs(run: GlyphRun) -> Item {
    Item::Glyphs(run)
}

pub fn fill(x: f32, y: f32, w: f32, h: f32, color: Rgb) -> Item {
    Item::Fill {
        rect: Rect::new(x, y, w, h),
        color,
    }
}

pub fn image_item(x: f32, y: f32, w: f32, h: f32, image: ImageId) -> Item {
    Item::Image {
        rect: Rect::new(x, y, w, h),
        image,
    }
}

pub fn doc() -> Document {
    aw_model::testing::doc_with_paragraphs(&["x"])
}

/// A solid-colour image encoded as `format`.
pub fn solid_image(format: ImageFormat, w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
    let img = RgbImage::from_pixel(w, h, image::Rgb(rgb));
    let mut out = Vec::new();
    DynamicImage::ImageRgb8(img)
        .write_to(&mut Cursor::new(&mut out), format)
        .expect("encode test image");
    out
}

/// Add image bytes to the document's store.
pub fn add_image(doc: &mut Document, bytes: Vec<u8>, ext: &str) -> ImageId {
    Arc::make_mut(&mut doc.images).add(bytes.into(), ext)
}

/// Run a poppler (or other) tool; `None` (with a skip message) when it is not installed.
pub fn tool(name: &str, args: &[&str]) -> Option<String> {
    match Command::new(name).args(args).output() {
        Ok(out) if out.status.success() => Some(String::from_utf8_lossy(&out.stdout).into_owned()),
        Ok(out) => panic!(
            "{name} {args:?} failed ({}): {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        ),
        Err(e) if e.kind() == ErrorKind::NotFound => {
            eprintln!("skipping: {name} is not installed (poppler-utils)");
            None
        }
        Err(e) => panic!("cannot run {name}: {e}"),
    }
}

/// Write PDF bytes under the cargo test tmp dir and return the path.
pub fn write_pdf(name: &str, bytes: &[u8]) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("aw-pdf");
    std::fs::create_dir_all(&dir).expect("create test output dir");
    let path = dir.join(format!("{name}.pdf"));
    std::fs::write(&path, bytes).expect("write pdf");
    path
}

pub fn s(path: &Path) -> &str {
    path.to_str().expect("utf-8 path")
}

/// Render 1-based `page` at `dpi` with pdftoppm.
pub fn render(pdf: &Path, page: usize, dpi: u32) -> Option<RgbImage> {
    let prefix = format!("{}-p{page}-{dpi}", pdf.display());
    let (page_s, dpi_s) = (page.to_string(), dpi.to_string());
    tool(
        "pdftoppm",
        &[
            "-r",
            &dpi_s,
            "-f",
            &page_s,
            "-l",
            &page_s,
            "-png",
            "-singlefile",
            s(pdf),
            &prefix,
        ],
    )?;
    let img = image::open(format!("{prefix}.png")).expect("read rendered page");
    Some(img.into_rgb8())
}

/// Pixel at point coordinates `(x, y)` of a page rendered at `dpi`.
pub fn pixel_at(img: &RgbImage, dpi: u32, x: f32, y: f32) -> [u8; 3] {
    let k = dpi as f32 / 72.0;
    img.get_pixel((x * k) as u32, (y * k) as u32).0
}

pub fn is_dark(p: [u8; 3]) -> bool {
    u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2]) < 3 * 110
}

pub fn is_white(p: [u8; 3]) -> bool {
    p.iter().all(|&c| c > 245)
}

pub fn near(p: [u8; 3], q: [u8; 3], tol: u8) -> bool {
    p.iter().zip(q).all(|(a, b)| a.abs_diff(b) <= tol)
}

/// Dark pixels in the pixel rectangle `[x0, x1) x [y0, y1)`.
pub fn dark_count(img: &RgbImage, x0: u32, y0: u32, x1: u32, y1: u32) -> usize {
    let mut n = 0;
    for y in y0..y1.min(img.height()) {
        for x in x0..x1.min(img.width()) {
            if is_dark(img.get_pixel(x, y).0) {
                n += 1;
            }
        }
    }
    n
}

/// Mean x of dark pixels in the pixel rows `[y0, y1)` (None if there are none).
pub fn ink_mean_x(img: &RgbImage, x0: u32, x1: u32, y0: u32, y1: u32) -> Option<f32> {
    let (mut sum, mut n) = (0.0f64, 0usize);
    for y in y0..y1.min(img.height()) {
        for x in x0..x1.min(img.width()) {
            if is_dark(img.get_pixel(x, y).0) {
                sum += f64::from(x);
                n += 1;
            }
        }
    }
    (n > 0).then(|| (sum / n as f64) as f32)
}

/// Non-empty, trimmed lines of a tool's output.
pub fn lines(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Count non-overlapping occurrences of `needle` in `hay`.
pub fn count(hay: &[u8], needle: &[u8]) -> usize {
    hay.windows(needle.len()).filter(|w| *w == needle).count()
}
