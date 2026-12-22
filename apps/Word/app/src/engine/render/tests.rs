//! Renderer tests: coordinate transforms, glyph keys, mesh building, the headless egui
//! path (rendered with a software rasteriser and compared with the CPU path), caching,
//! culling, overlays, robustness against garbage pages, and (ignored) QA PNGs and timing.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use aw_layout::{
    GlyphRun, Item, LayoutDoc, LayoutOptions, Layouter, LineStyle, MarkKind, Page, PlacedGlyph,
    Rect as LRect,
};
use aw_model::{Document, ImageId, ImageStore, StoryId};
use aw_text::FontSystem;
use eframe::egui::{self, Color32, Pos2, Rect, pos2, vec2};

use super::scene::{self, MarkFont, Prim, SceneParams};
use super::softgl::SoftGl;
use super::*;

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

fn fonts() -> Option<Arc<FontSystem>> {
    static FONTS: OnceLock<Option<Arc<FontSystem>>> = OnceLock::new();
    FONTS
        .get_or_init(|| {
            let fs = FontSystem::new();
            let face = fs.resolve("Calibri", false, false);
            if fs.face_info(face).family != "Carlito" {
                eprintln!("skipping: Carlito (for Calibri) is not installed");
                return None;
            }
            Some(Arc::new(fs))
        })
        .clone()
}

macro_rules! fonts_or_skip {
    () => {
        match fonts() {
            Some(f) => f,
            None => return,
        }
    };
}

fn layout(doc: &Document, fonts: &FontSystem, marks: bool) -> Arc<LayoutDoc> {
    Layouter::new().layout(
        doc,
        fonts,
        &LayoutOptions {
            show_marks: marks,
            show_hidden_text: false,
        },
    )
}

fn sample_layout(fonts: &FontSystem, marks: bool) -> (Document, Arc<LayoutDoc>) {
    let doc = sample_document();
    let l = layout(&doc, fonts, marks);
    (doc, l)
}

fn letter_page(items: Vec<Item>) -> Page {
    Page {
        index: 0,
        width: 612.0,
        height: 792.0,
        section: 0,
        number: 1,
        number_text: "1".into(),
        body: LRect::new(72.0, 72.0, 468.0, 648.0),
        header: LRect::new(0.0, 0.0, 612.0, 72.0),
        footer: LRect::new(0.0, 720.0, 612.0, 72.0),
        items,
        lines: Vec::new(),
        objects: Vec::new(),
        cells: Vec::new(),
    }
}

fn run_of(fonts: &FontSystem, text: &str, origin: (f32, f32), size: f32, color: u32) -> GlyphRun {
    let face = fonts.resolve("Calibri", false, false);
    let shaped = fonts.shape(face, size, text, &aw_text::ShapeFeatures::default());
    let mut pen = 0.0;
    let glyphs = shaped
        .iter()
        .map(|g| {
            let p = PlacedGlyph {
                gid: g.gid,
                x: pen + g.x_offset,
                y: -g.y_offset,
                advance: g.x_advance,
                text_start: g.cluster,
                text_end: g.cluster + 1,
            };
            pen += g.x_advance;
            p
        })
        .collect();
    GlyphRun {
        face,
        size,
        color,
        origin,
        glyphs,
        text: text.into(),
        synthetic_bold: false,
        synthetic_italic: false,
        link: None,
        story: StoryId::Body,
    }
}

fn params(scale: f32) -> SceneParams {
    SceneParams {
        scale,
        show_marks: false,
        marks: MarkSet::default(),
        dim: DimMode::None,
        dark_page: false,
        mark_color: MARK_COLOR,
    }
}

fn build_scene(page: &Page, fonts: &FontSystem, p: &SceneParams) -> scene::Scene {
    let marks = MarkFont::new(fonts);
    let mut synth = |f| {
        let i = fonts.face_info(f);
        (i.synthetic_bold, i.synthetic_italic)
    };
    let labels = |_| scene::SECTION_BREAK_LABEL;
    scene::build(page, &marks, p, &mut synth, &labels)
}

/// One headless egui frame of `size` logical points at `ppp`.
fn frame(
    ctx: &egui::Context,
    size: egui::Vec2,
    ppp: f32,
    mut f: impl FnMut(&egui::Context, &egui::Painter),
) -> egui::FullOutput {
    ctx.set_pixels_per_point(ppp);
    let input = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
        max_texture_side: Some(8192),
        ..Default::default()
    };
    ctx.run_ui(input, |ui| {
        let painter = ui.painter().clone();
        f(ui.ctx(), &painter);
    })
}

/// Tessellate a frame's shapes (and drop its texture deltas, as a backend would apply them).
fn tessellate(ctx: &egui::Context, mut out: egui::FullOutput) -> Vec<egui::ClippedPrimitive> {
    out.textures_delta.clear();
    ctx.tessellate(std::mem::take(&mut out.shapes), out.pixels_per_point)
}

/// Paint `page` at `origin` in a headless frame and rasterise egui's output in software.
#[allow(clippy::too_many_arguments)]
fn gpu_render(
    gl: &mut SoftGl,
    ctx: &egui::Context,
    r: &mut PageRenderer,
    page: &Page,
    images: &ImageStore,
    px_per_pt: f32,
    ppp: f32,
    opts: &PaintOptions,
    after: impl FnMut(&PageRenderer, &egui::Painter),
) -> (Vec<Color32>, usize, usize) {
    let size = vec2(page.width * px_per_pt, page.height * px_per_pt);
    let mut after = after;
    let out = frame(ctx, size, ppp, |ctx, painter| {
        let rect = Rect::from_min_size(Pos2::ZERO, size);
        r.paint_page_background(painter, rect, opts.dark_page);
        r.paint_page(ctx, painter, page, images, Pos2::ZERO, px_per_pt, opts);
        after(r, painter);
        r.end_frame();
    });
    gl.apply(&out.textures_delta);
    let prims = tessellate(ctx, out);
    let (w, h) = (
        (size.x * ppp).round() as usize,
        (size.y * ppp).round() as usize,
    );
    let bg = if opts.dark_page {
        DARK_PAGE_COLOR
    } else {
        Color32::WHITE
    };
    (gl.render(&prims, ppp, w, h, bg), w, h)
}

fn scratch_dir(name: &str) -> PathBuf {
    match std::env::var_os("AXENTRA_RENDER_QA_DIR") {
        Some(d) => {
            let p = PathBuf::from(d).join(name);
            let _ = std::fs::create_dir_all(&p);
            p
        }
        None => crate::test_support::temp_dir(name),
    }
}

fn save_png(path: &std::path::Path, px: &[Color32], w: usize, h: usize) {
    let rgba: Vec<u8> = px.iter().flat_map(|c| c.to_array()).collect();
    image::save_buffer(
        path,
        &rgba,
        w as u32,
        h as u32,
        image::ExtendedColorType::Rgba8,
    )
    .expect("write png");
}

fn luma(c: [u8; 4]) -> f32 {
    0.299 * f32::from(c[0]) + 0.587 * f32::from(c[1]) + 0.114 * f32::from(c[2])
}

// ---------------------------------------------------------------------------
// Coordinate transforms and glyph keys
// ---------------------------------------------------------------------------

#[test]
fn renderer_can_move_between_threads() {
    fn send<T: Send>() {}
    send::<PageRenderer>();
    send::<PaintOptions>();
}

#[test]
fn page_points_map_to_device_pixels_with_snapping() {
    let fonts = fonts_or_skip!();
    let mut run = run_of(&fonts, "Hi", (72.0, 100.0), 11.0, 0x000000);
    run.glyphs[0].x = 0.1;
    let page = letter_page(vec![Item::Glyphs(run.clone())]);
    // 150 % zoom on a 1.25 ppp screen: 2.5 device px per point.
    let scale = 1.5 * scene::PX_PER_PT_100 * 1.25;
    let s = build_scene(&page, &fonts, &params(scale));
    let glyphs: Vec<_> = s
        .ink
        .iter()
        .filter_map(|p| match p {
            Prim::Glyph(g) => Some(*g),
            _ => None,
        })
        .collect();
    assert_eq!(glyphs.len(), 2);
    let g = glyphs[0];
    // pen x = (72 + 0.1) * 2.5 = 180.25 -> whole pixel 180, subpixel bin 1 (0.25 px).
    assert_eq!(g.x, 180.0);
    assert_eq!(g.key.bin, 1);
    assert_eq!(g.baseline, 250.0);
    // ppem = 11 pt * 2.5 = 27.5 px, quantised to quarters.
    assert_eq!(g.key.ppem_q, 110);
    assert_eq!(g.scale, 1.0);
    assert_eq!(g.color, Color32::BLACK);
    // The second glyph: pen x fractional part goes into the bin, never the quad.
    let g2 = glyphs[1];
    let want = (72.0 + run.glyphs[1].x) * scale;
    assert!((g2.x + f32::from(g2.key.bin) / 4.0 - want).abs() <= 0.125 + 1e-3);
    assert_eq!(g2.x.fract(), 0.0);
}

#[test]
fn subpixel_bins_round_up_into_the_next_pixel() {
    let fonts = fonts_or_skip!();
    let mut run = run_of(&fonts, "a", (0.0, 10.0), 10.0, 0);
    run.glyphs[0].x = 10.9; // 10.9 px at scale 1: bin rounds to 4 -> pixel 11, bin 0
    let page = letter_page(vec![Item::Glyphs(run)]);
    let s = build_scene(&page, &fonts, &params(1.0));
    let Prim::Glyph(g) = &s.ink[0] else {
        panic!("glyph expected");
    };
    assert_eq!((g.x, g.key.bin), (11.0, 0));
}

#[test]
fn huge_glyphs_are_rasterised_at_the_cap_and_scaled() {
    let fonts = fonts_or_skip!();
    let run = run_of(&fonts, "W", (10.0, 300.0), 400.0, 0);
    let page = letter_page(vec![Item::Glyphs(run)]);
    let s = build_scene(&page, &fonts, &params(2.0));
    let Prim::Glyph(g) = &s.ink[0] else {
        panic!("glyph expected");
    };
    assert_eq!(g.key.ppem_q, (scene::MAX_GLYPH_PPEM * 4.0) as u32);
    assert!((g.scale - 800.0 / scene::MAX_GLYPH_PPEM).abs() < 1e-4);
}

#[test]
fn colours_dim_and_dark_page() {
    let fonts = fonts_or_skip!();
    let mut header = run_of(&fonts, "H", (72.0, 40.0), 11.0, 0x000000);
    header.story = StoryId::HeaderFooter(aw_model::HfId(0));
    let body = run_of(&fonts, "B", (72.0, 100.0), 11.0, 0x000000);
    let page = letter_page(vec![
        Item::Glyphs(header),
        Item::Glyphs(body),
        Item::Fill {
            rect: LRect::new(72.0, 30.0, 50.0, 10.0),
            color: 0xFF0000,
        },
    ]);
    let color_of = |s: &scene::Scene, i: usize| match &s.ink[i] {
        Prim::Glyph(g) => g.color,
        _ => panic!("glyph"),
    };
    let mut p = params(1.0);
    p.dim = DimMode::HeaderFooter;
    let s = build_scene(&page, &fonts, &p);
    assert_ne!(color_of(&s, 0), Color32::BLACK, "header dimmed");
    assert_eq!(color_of(&s, 1), Color32::BLACK, "body not dimmed");
    let Prim::Rect { color, .. } = &s.under[0] else {
        panic!("fill");
    };
    assert_ne!(
        *color,
        Color32::from_rgb(255, 0, 0),
        "a fill in the header strip dims too"
    );
    p.dim = DimMode::Body;
    let s = build_scene(&page, &fonts, &p);
    assert_eq!(color_of(&s, 0), Color32::BLACK);
    assert_ne!(color_of(&s, 1), Color32::BLACK);
    // Header & Footer > Show Document Text off: only the header is drawn, undimmed.
    p.dim = DimMode::HideBody;
    let s = build_scene(&page, &fonts, &p);
    assert_eq!(s.ink.len(), 1, "the body text is not drawn");
    assert_eq!(color_of(&s, 0), Color32::BLACK);
    assert_eq!(s.under.len(), 1, "the header-strip fill stays");
    p.dim = DimMode::None;
    p.dark_page = true;
    let s = build_scene(&page, &fonts, &p);
    assert_eq!(
        color_of(&s, 1),
        Color32::WHITE,
        "black ink is white on the dark page"
    );
    let Prim::Glyph(g) = &s.ink[1] else {
        panic!("glyph");
    };
    assert_eq!(g.key.tone, super::atlas::Tone::OnDark);
}

#[test]
fn line_styles_follow_the_pdf_patterns() {
    let fonts = fonts_or_skip!();
    let line = |style| Item::Line {
        x0: 10.0,
        y0: 50.0,
        x1: 110.0,
        y1: 50.0,
        width: 1.0,
        color: 0x000000,
        style,
    };
    let count = |style| {
        let page = letter_page(vec![line(style)]);
        let s = build_scene(&page, &fonts, &params(1.0));
        s.ink.len()
    };
    assert_eq!(count(LineStyle::Solid), 1);
    assert_eq!(count(LineStyle::Double), 2);
    // Dotted: [u, u] with u = 1 px over 100 px -> 50 dots.
    assert_eq!(count(LineStyle::Dotted), 50);
    // Dashed [4u, 2u]: 100 / 6 -> 17 dashes.
    assert_eq!(count(LineStyle::Dashed), 17);
    // DashDot [4u, 2u, u, 2u]: 11 periods of 9 px plus one dash -> 23.
    assert_eq!(count(LineStyle::DashDot), 23);
    let page = letter_page(vec![line(LineStyle::Wavy)]);
    let s = build_scene(&page, &fonts, &params(1.0));
    assert!(matches!(&s.ink[0], Prim::Path { points, .. } if points.len() > 10));
    // Hairlines become one device pixel; thick lines keep their width.
    let page = letter_page(vec![Item::Line {
        x0: 10.0,
        y0: 50.0,
        x1: 110.0,
        y1: 50.0,
        width: 0.25,
        color: 0,
        style: LineStyle::Solid,
    }]);
    let s = build_scene(&page, &fonts, &params(1.0));
    let Prim::Rect { rect, .. } = &s.ink[0] else {
        panic!("rect");
    };
    assert_eq!(rect.height(), 1.0);
    // Vertical and diagonal lines.
    let page = letter_page(vec![
        Item::Line {
            x0: 30.0,
            y0: 10.0,
            x1: 30.0,
            y1: 60.0,
            width: 3.0,
            color: 0,
            style: LineStyle::Solid,
        },
        Item::Line {
            x0: 0.0,
            y0: 0.0,
            x1: 40.0,
            y1: 30.0,
            width: 1.0,
            color: 0,
            style: LineStyle::Dashed,
        },
    ]);
    let s = build_scene(&page, &fonts, &params(2.0));
    let Prim::Rect { rect, .. } = &s.ink[0] else {
        panic!("rect");
    };
    assert_eq!((rect.width(), rect.height()), (6.0, 100.0));
    assert!(s.ink[1..].iter().all(|p| matches!(p, Prim::Path { .. })));
}

#[test]
fn marks_only_with_show_marks_but_placeholders_always() {
    let fonts = fonts_or_skip!();
    let mark = |kind, w| Item::Mark {
        kind,
        rect: LRect::new(72.0, 90.0, w, 14.0),
        baseline: 101.0,
        size: 11.0,
        story: StoryId::Body,
    };
    let page = letter_page(vec![
        mark(MarkKind::Pilcrow, 6.0),
        mark(MarkKind::Space, 3.0),
        mark(MarkKind::Tab, 36.0),
        mark(MarkKind::LineBreak, 6.0),
        mark(MarkKind::CellEnd, 6.0),
        mark(MarkKind::PageBreak, 400.0),
        mark(MarkKind::SectionBreak, 400.0),
        mark(MarkKind::ObjectPlaceholder, 40.0),
    ]);
    let off = build_scene(&page, &fonts, &params(1.0));
    assert!(!off.ink.is_empty(), "placeholder drawn without marks");
    assert!(
        off.ink.iter().all(|p| matches!(p, Prim::Rect { .. })),
        "only dots"
    );
    let mut p = params(1.0);
    p.show_marks = true;
    let on = build_scene(&page, &fonts, &p);
    let glyphs = on
        .ink
        .iter()
        .filter(|p| matches!(p, Prim::Glyph(_)))
        .count();
    // ¶ · → ↵ ¤ plus the two labels ("Page Break" 9 glyphs + "Section Break" 12).
    assert!(glyphs >= 5 + 9 + 12, "{glyphs} glyphs");
    for prim in &on.ink {
        if let Prim::Glyph(g) = prim {
            assert_eq!(g.color, MARK_COLOR);
        }
    }
    // Options > Display "Always show": only the chosen marks, no break labels.
    let glyphs_with = |marks: MarkSet| {
        let mut p = params(1.0);
        p.marks = marks;
        build_scene(&page, &fonts, &p)
            .ink
            .iter()
            .filter(|p| matches!(p, Prim::Glyph(_)))
            .count()
    };
    let tabs = MarkSet {
        tabs: true,
        ..MarkSet::default()
    };
    let paragraphs = MarkSet {
        paragraphs: true,
        ..MarkSet::default()
    };
    let spaces = MarkSet {
        spaces: true,
        ..MarkSet::default()
    };
    assert_eq!(glyphs_with(tabs), 1, "→ only");
    assert_eq!(glyphs_with(spaces), 1, "· only");
    assert_eq!(glyphs_with(paragraphs), 3, "¶ ↵ ¤");
    assert_eq!(glyphs_with(MarkSet::default()), 0);
}

// ---------------------------------------------------------------------------
// Meshes
// ---------------------------------------------------------------------------

#[test]
fn mesh_for_a_glyph_run() {
    let fonts = fonts_or_skip!();
    let run = run_of(&fonts, "Ab c", (72.0, 100.0), 11.0, 0x1F3864);
    let page = letter_page(vec![Item::Glyphs(run)]);
    let ppp = 1.25;
    let scale = scene::PX_PER_PT_100 * ppp;
    let s = build_scene(&page, &fonts, &params(scale));
    let mut atlas = super::atlas::GlyphAtlas::new();
    let built = super::gpu::build_page(&s, &mut atlas, &fonts, ppp);
    assert!(built.under.is_empty());
    assert!(
        built.ink.is_empty(),
        "no context: no texture, so no mesh is kept"
    );
    // With a context the mesh exists: 3 visible glyphs (the space has no mask).
    let ctx = egui::Context::default();
    atlas.set_context(&ctx);
    let built = super::gpu::build_page(&s, &mut atlas, &fonts, ppp);
    let super::gpu::Op::Mesh { base, .. } = &built.ink[0].ops[0] else {
        panic!("mesh expected");
    };
    assert_eq!(base.vertices.len(), 12);
    assert_eq!(base.indices.len(), 18);
    for v in &base.vertices {
        assert_eq!(v.color, Color32::from_rgb(0x1F, 0x38, 0x64));
        assert!((0.0..=1.0).contains(&v.uv.x) && (0.0..=1.0).contains(&v.uv.y));
        // Vertices sit on the device pixel grid.
        let (dx, dy) = (v.pos.x * ppp, v.pos.y * ppp);
        assert!(
            (dx - dx.round()).abs() < 1e-3 && (dy - dy.round()).abs() < 1e-3,
            "{v:?}"
        );
    }
    // The quad of "A" spans its mask size in device pixels.
    let (w, h) = (
        (base.vertices[1].pos.x - base.vertices[0].pos.x) * ppp,
        (base.vertices[2].pos.y - base.vertices[0].pos.y) * ppp,
    );
    assert!(w > 4.0 && w < 20.0 && h > 8.0 && h < 20.0, "{w}x{h}");
    assert_eq!(atlas.stats().glyphs, 3);
}

#[test]
fn fills_glyphs_and_lines_share_one_mesh_in_paint_order() {
    let fonts = fonts_or_skip!();
    let run = run_of(&fonts, "Text", (72.0, 100.0), 11.0, 0);
    let page = letter_page(vec![
        Item::Glyphs(run),
        Item::Line {
            x0: 72.0,
            y0: 102.0,
            x1: 100.0,
            y1: 102.0,
            width: 0.75,
            color: 0,
            style: LineStyle::Solid,
        },
        Item::Glyphs(run_of(&fonts, "More", (110.0, 100.0), 11.0, 0)),
    ]);
    let ctx = egui::Context::default();
    let mut atlas = super::atlas::GlyphAtlas::new();
    atlas.set_context(&ctx);
    let s = build_scene(&page, &fonts, &params(1.0));
    let built = super::gpu::build_page(&s, &mut atlas, &fonts, 1.0);
    assert_eq!(built.ink.len(), 1);
    assert_eq!(built.ink[0].ops.len(), 1, "one atlas page -> one mesh");
}

// ---------------------------------------------------------------------------
// Headless egui
// ---------------------------------------------------------------------------

#[test]
fn headless_frames_never_panic() {
    let fonts = fonts_or_skip!();
    let (doc, l) = sample_layout(&fonts, true);
    let ctx = egui::Context::default();
    let mut r = PageRenderer::new(fonts.clone());
    r.set_document_sections(&doc);
    for (ppp, zoom, marks, dark, dim) in [
        (1.0, 1.0, false, false, DimMode::HeaderFooter),
        (1.25, 1.5, true, false, DimMode::Body),
        (2.0, 0.5, true, true, DimMode::None),
        (1.0, 5.0, false, false, DimMode::None),
        (1.0, 0.1, true, false, DimMode::HeaderFooter),
    ] {
        let opts = PaintOptions {
            show_marks: marks,
            marks: MarkSet::default(),
            dim,
            clip: Rect::EVERYTHING,
            mark_color: MARK_COLOR,
            dark_page: dark,
        };
        let px = zoom * scene::PX_PER_PT_100;
        for _ in 0..2 {
            let out = frame(&ctx, vec2(1200.0, 900.0), ppp, |ctx, painter| {
                let mut y = 10.0;
                for page in &l.pages {
                    let rect =
                        Rect::from_min_size(pos2(20.3, y), vec2(page.width * px, page.height * px));
                    r.paint_page_background(painter, rect, dark);
                    r.paint_page(ctx, painter, page, &doc.images, rect.min, px, &opts);
                    if let Some(line) = page.lines.first() {
                        r.paint_selection(painter, &[line.rect], rect.min, px);
                        r.paint_squiggle(
                            painter,
                            line.rect.x,
                            line.rect.right(),
                            line.baseline,
                            rect.min,
                            px,
                        );
                        r.paint_grammar_underline(
                            painter,
                            line.rect.x,
                            line.rect.right(),
                            line.baseline,
                            rect.min,
                            px,
                        );
                        r.paint_find_highlight(painter, line.rect, true, rect.min, px);
                    }
                    r.paint_header_footer_frame(painter, page, rect.min, px, false, "Header");
                    r.paint_header_footer_frame(
                        painter,
                        page,
                        rect.min,
                        px,
                        true,
                        "Footer -Section 1-",
                    );
                    y += page.height * px + 16.0;
                }
                r.end_frame();
            });
            let prims = tessellate(&ctx, out);
            assert!(!prims.is_empty());
        }
    }
    let st = r.stats();
    assert!(st.meshes.pages_reused > 0, "{st:?}");
    assert!(st.atlas.glyphs > 0);
}

#[test]
fn garbage_pages_do_not_panic() {
    let fonts = fonts_or_skip!();
    let nan = f32::NAN;
    let bad_run = GlyphRun {
        face: aw_text::FaceId(987_654),
        size: nan,
        color: 0xFFFFFFFF,
        origin: (nan, f32::INFINITY),
        glyphs: vec![PlacedGlyph {
            gid: u16::MAX,
            x: nan,
            y: 1e30,
            advance: 0.0,
            text_start: 5,
            text_end: 1,
        }],
        text: String::new(),
        synthetic_bold: true,
        synthetic_italic: true,
        link: None,
        story: StoryId::Footnote(aw_model::NoteId(3)),
    };
    let mut huge = run_of(&fonts, "Huge", (0.0, 0.0), 1.0e6, 0);
    huge.synthetic_bold = true;
    huge.synthetic_italic = true;
    let items = vec![
        Item::Glyphs(bad_run),
        Item::Glyphs(huge),
        Item::Fill {
            rect: LRect::new(nan, 0.0, 1e30, -5.0),
            color: 0,
        },
        Item::Fill {
            rect: LRect::new(10.0, 10.0, -20.0, -20.0),
            color: 0x00FF00,
        },
        Item::Line {
            x0: 0.0,
            y0: 0.0,
            x1: 1e9,
            y1: 0.0,
            width: 1e9,
            color: 0,
            style: LineStyle::Dotted,
        },
        Item::Line {
            x0: 0.0,
            y0: 0.0,
            x1: 0.0,
            y1: 0.0,
            width: 1.0,
            color: 0,
            style: LineStyle::Wavy,
        },
        Item::Line {
            x0: 5.0,
            y0: 5.0,
            x1: 1e7,
            y1: 3e6,
            width: 0.001,
            color: 0,
            style: LineStyle::DashDot,
        },
        Item::Image {
            rect: LRect::new(10.0, 10.0, 100.0, 100.0),
            image: ImageId(99),
        },
        Item::Mark {
            kind: MarkKind::SectionBreak,
            rect: LRect::new(nan, nan, nan, nan),
            baseline: nan,
            size: -1.0,
            story: StoryId::Body,
        },
        Item::Mark {
            kind: MarkKind::ObjectPlaceholder,
            rect: LRect::new(10.0, 10.0, 0.0, 0.0),
            baseline: 10.0,
            size: 0.0,
            story: StoryId::Body,
        },
    ];
    let mut pages = vec![letter_page(items)];
    let mut zero = letter_page(Vec::new());
    zero.width = 0.0;
    pages.push(zero);
    let mut infinite = letter_page(Vec::new());
    infinite.height = f32::INFINITY;
    pages.push(infinite);
    let mut enormous = letter_page(Vec::new());
    enormous.width = 1e8;
    pages.push(enormous);
    let ctx = egui::Context::default();
    let mut r = PageRenderer::new(fonts.clone());
    let store = ImageStore::default();
    for px in [scene::PX_PER_PT_100, nan, 0.0, -1.0, 1e9] {
        let out = frame(&ctx, vec2(800.0, 600.0), 1.0, |ctx, painter| {
            for page in &pages {
                let opts = PaintOptions {
                    show_marks: true,
                    ..PaintOptions::default()
                };
                r.paint_page(ctx, painter, page, &store, pos2(nan, 0.0), px, &opts);
                r.paint_page(ctx, painter, page, &store, Pos2::ZERO, px, &opts);
                r.paint_selection(painter, &[LRect::new(nan, 0.0, 1.0, 1.0)], Pos2::ZERO, px);
                r.paint_squiggle(painter, nan, 1e30, 0.0, Pos2::ZERO, px);
                r.paint_caret(
                    painter,
                    &aw_layout::CaretGeom {
                        page: 0,
                        x: 1e30,
                        top: nan,
                        height: -1.0,
                        line: aw_layout::LineIdx { page: 0, line: 0 },
                    },
                    Pos2::ZERO,
                    px,
                    Color32::BLACK,
                );
                r.paint_header_footer_frame(painter, page, Pos2::ZERO, px, true, "Footer");
            }
            r.end_frame();
        });
        let _ = tessellate(&ctx, out);
        for page in &pages {
            let _ = r.render_page_cpu(page, &store, px);
        }
    }
    let (rgba, w, h) = r.render_page_cpu(&pages[3], &store, 1.0);
    assert_eq!((rgba.len(), w, h), (0, 0, 0), "oversized page refused");
}

#[test]
fn unchanged_pages_reuse_meshes_and_scrolling_only_translates() {
    let fonts = fonts_or_skip!();
    let (doc, l) = sample_layout(&fonts, false);
    let ctx = egui::Context::default();
    let mut r = PageRenderer::new(fonts.clone());
    let opts = PaintOptions::default();
    let px = scene::PX_PER_PT_100;
    let paint = |r: &mut PageRenderer, y: f32, px: f32| {
        let out = frame(&ctx, vec2(1000.0, 1200.0), 1.0, |ctx, painter| {
            r.paint_page(
                ctx,
                painter,
                &l.pages[0],
                &doc.images,
                pos2(10.0, y),
                px,
                &opts,
            );
            r.end_frame();
        });
        let _ = tessellate(&ctx, out);
    };
    paint(&mut r, 10.0, px);
    let s1 = r.stats().meshes;
    assert_eq!(s1.pages_built, 1);
    paint(&mut r, 10.0, px);
    paint(&mut r, -140.25, px); // scroll by a fractional amount
    let s2 = r.stats().meshes;
    assert_eq!(s2.pages_built, 1, "scrolling reuses the meshes");
    assert_eq!(s2.pages_reused, 2);
    let rasterized = r.stats().atlas.rasterized;
    paint(&mut r, 10.0, px * 1.1); // zoom
    let s3 = r.stats();
    assert_eq!(s3.meshes.pages_built, 2, "zoom rebuilds");
    assert!(s3.atlas.rasterized > rasterized, "new ppem -> new masks");
    // An edited page (different content) rebuilds too.
    let mut edited = l.pages[0].clone();
    if let Some(Item::Glyphs(g)) = edited
        .items
        .iter_mut()
        .find(|i| matches!(i, Item::Glyphs(_)))
    {
        g.glyphs[0].x += 0.5;
    }
    let out = frame(&ctx, vec2(1000.0, 1200.0), 1.0, |ctx, painter| {
        r.paint_page(
            ctx,
            painter,
            &edited,
            &doc.images,
            pos2(10.0, 10.0),
            px,
            &opts,
        );
        r.end_frame();
    });
    let _ = tessellate(&ctx, out);
    assert_eq!(r.stats().meshes.pages_built, 3);
}

#[test]
fn chunks_outside_the_clip_are_culled() {
    let fonts = fonts_or_skip!();
    // A page dense enough for several chunks.
    let text = "The quick brown fox jumps over the lazy dog again and again. ".repeat(40);
    let doc = aw_model::testing::doc_with_paragraphs(&[&text, &text, &text]);
    let l = layout(&doc, &fonts, false);
    let ctx = egui::Context::default();
    let mut r = PageRenderer::new(fonts.clone());
    let px = scene::PX_PER_PT_100;
    let opts = PaintOptions {
        clip: Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 150.0)),
        ..PaintOptions::default()
    };
    let out = frame(&ctx, vec2(1000.0, 1200.0), 1.0, |ctx, painter| {
        r.paint_page(
            ctx,
            painter,
            &l.pages[0],
            &doc.images,
            Pos2::ZERO,
            px,
            &opts,
        );
        r.end_frame();
    });
    assert!(r.stats().meshes.chunks_culled > 0, "{:?}", r.stats());
    // Nothing painted below the clip.
    let prims = tessellate(&ctx, out);
    let lowest = prims
        .iter()
        .filter_map(|p| match &p.primitive {
            egui::epaint::Primitive::Mesh(m) if !m.is_empty() => Some(m.calc_bounds().min.y),
            _ => None,
        })
        .fold(f32::MIN, f32::max);
    assert!(lowest < 400.0, "a chunk starting at y={lowest} was drawn");
    // A page completely outside the clip paints nothing.
    let before = r.stats().meshes.pages_built + r.stats().meshes.pages_reused;
    let _ = tessellate(
        &ctx,
        frame(&ctx, vec2(1000.0, 1200.0), 1.0, |ctx, painter| {
            r.paint_page(
                ctx,
                painter,
                &l.pages[0],
                &doc.images,
                pos2(0.0, 2000.0),
                px,
                &opts,
            );
            r.end_frame();
        }),
    );
    assert_eq!(
        r.stats().meshes.pages_built + r.stats().meshes.pages_reused,
        before
    );
}

/// The egui path (atlas textures + meshes, rasterised in software like egui_glow) and the
/// CPU path agree pixel for pixel, up to rounding.
#[test]
fn egui_path_matches_cpu_path() {
    let fonts = fonts_or_skip!();
    let (doc, l) = sample_layout(&fonts, true);
    let ctx = egui::Context::default();
    let mut gl = SoftGl::default();
    let mut r = PageRenderer::new(fonts.clone());
    r.set_document_sections(&doc);
    let opts = PaintOptions {
        show_marks: true,
        dim: DimMode::None,
        ..PaintOptions::default()
    };
    let px = scene::PX_PER_PT_100;
    let page = &l.pages[0];
    // Pictures decode on worker threads: paint until they are ready (bounded).
    let mut img = Vec::new();
    let (mut w, mut h) = (0, 0);
    for _ in 0..200 {
        (img, w, h) = gpu_render(
            &mut gl,
            &ctx,
            &mut r,
            page,
            &doc.images,
            px,
            1.0,
            &opts,
            |_, _| {},
        );
        if r.stats().images.ready >= 1 {
            (img, w, h) = gpu_render(
                &mut gl,
                &ctx,
                &mut r,
                page,
                &doc.images,
                px,
                1.0,
                &opts,
                |_, _| {},
            );
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(r.stats().images.ready >= 1, "picture decoded");
    let cpu_opts = CpuRenderOptions {
        show_marks: true,
        ..CpuRenderOptions::default()
    };
    let (cpu, cw, ch) = r.render_page_cpu_with(page, &doc.images, px, &cpu_opts);
    assert_eq!((cw as usize, ch as usize), (w, h));
    let dir = scratch_dir("render-compare");
    save_png(&dir.join("gpu.png"), &img, w, h);
    image::save_buffer(
        dir.join("cpu.png"),
        &cpu,
        cw,
        ch,
        image::ExtendedColorType::Rgba8,
    )
    .unwrap();
    let mut total = 0.0f64;
    let mut big = 0usize;
    let mut ink = 0usize;
    for (a, b) in img.iter().zip(cpu.as_chunks::<4>().0) {
        let d = (luma(a.to_array()) - luma(*b)).abs();
        total += f64::from(d);
        if d > 40.0 {
            big += 1;
        }
        if luma(*b) < 128.0 {
            ink += 1;
        }
    }
    let mean = total / (w * h) as f64;
    eprintln!("gpu vs cpu: mean |Δluma| {mean:.3}, {big} pixels differ by > 40, {ink} ink pixels");
    assert!(ink > 2000, "the page has text");
    assert!(mean < 0.5, "mean difference {mean}");
    assert!(big < ink / 100 + 50, "{big} strongly different pixels");
}

#[test]
fn selection_and_find_highlights_sit_under_the_text() {
    let fonts = fonts_or_skip!();
    let run = run_of(&fonts, "Selected", (72.0, 100.0), 20.0, 0x000000);
    let page = letter_page(vec![Item::Glyphs(run)]);
    let ctx = egui::Context::default();
    let mut gl = SoftGl::default();
    let mut r = PageRenderer::new(fonts.clone());
    let store = ImageStore::default();
    let opts = PaintOptions::default();
    let sel = LRect::new(70.0, 80.0, 120.0, 26.0);
    let (img, w, _) = gpu_render(
        &mut gl,
        &ctx,
        &mut r,
        &page,
        &store,
        1.0,
        1.0,
        &opts,
        |r, p| {
            r.paint_selection(p, &[sel], Pos2::ZERO, 1.0);
        },
    );
    let at = |x: usize, y: usize| img[y * w + x].to_array();
    // Background inside the selection is exactly Word's colour.
    assert_eq!(&at(185, 82)[..3], &[0xC6, 0xDB, 0xF4]);
    // The darkest pixel inside the selection is still black text.
    let darkest = (80..106)
        .flat_map(|y| (70..190).map(move |x| (x, y)))
        .map(|(x, y)| luma(at(x, y)))
        .fold(f32::MAX, f32::min);
    assert!(
        darkest < 10.0,
        "text stays black under the selection ({darkest})"
    );
    // Without a page painted first, the overlay falls back to the multiply-like tint.
    let mut out = frame(&ctx, vec2(300.0, 200.0), 1.0, |_, painter| {
        r.paint_selection(painter, &[sel], pos2(500.0, 0.0), 1.0);
        r.end_frame();
    });
    out.textures_delta.clear();
    let tinted = out.shapes.iter().any(|s| match &s.shape {
        egui::Shape::Vec(v) => v
            .iter()
            .any(|s| matches!(s, egui::Shape::Rect(rs) if rs.fill == SELECTION_TINT)),
        _ => false,
    });
    assert!(tinted);
}

/// Selection and find highlights requested before `paint_page` (the host's order) or after
/// it both land between the page's fills and its text: they cover shading, text stays black.
#[test]
fn highlights_cover_shading_in_either_call_order() {
    let fonts = fonts_or_skip!();
    let page = letter_page(vec![
        Item::Fill {
            rect: LRect::new(60.0, 70.0, 200.0, 50.0),
            color: 0xD9D9D9,
        },
        Item::Glyphs(run_of(&fonts, "Shaded", (72.0, 100.0), 20.0, 0)),
    ]);
    let store = ImageStore::default();
    let size = vec2(612.0, 792.0);
    for (before, dark) in [(true, false), (false, false), (true, true)] {
        let ctx = egui::Context::default();
        let mut gl = SoftGl::default();
        let mut r = PageRenderer::new(fonts.clone());
        let opts = PaintOptions {
            dark_page: dark,
            ..PaintOptions::default()
        };
        let sel = LRect::new(70.0, 80.0, 120.0, 26.0);
        let find = LRect::new(200.0, 80.0, 40.0, 26.0);
        let out = frame(&ctx, size, 1.0, |ctx, painter| {
            r.paint_page_background(painter, Rect::from_min_size(Pos2::ZERO, size), dark);
            let highlights = |r: &PageRenderer| {
                r.paint_selection(painter, &[sel], Pos2::ZERO, 1.0);
                r.paint_find_highlight(painter, find, false, Pos2::ZERO, 1.0);
            };
            if before {
                highlights(&r);
            }
            r.paint_page(ctx, painter, &page, &store, Pos2::ZERO, 1.0, &opts);
            if !before {
                highlights(&r);
            }
            r.end_frame();
        });
        gl.apply(&out.textures_delta);
        let prims = tessellate(&ctx, out);
        let bg = if dark {
            DARK_PAGE_COLOR
        } else {
            Color32::WHITE
        };
        let img = gl.render(&prims, 1.0, 612, 792, bg);
        let at = |x: usize, y: usize| img[y * 612 + x].to_array();
        let (sel_c, find_c) = if dark {
            (SELECTION_COLOR_DARK, FIND_COLOR_DARK)
        } else {
            (SELECTION_COLOR, FIND_COLOR)
        };
        assert_eq!(
            &at(185, 82)[..3],
            &sel_c.to_array()[..3],
            "before={before} dark={dark}"
        );
        assert_eq!(
            &at(230, 82)[..3],
            &find_c.to_array()[..3],
            "before={before} dark={dark}"
        );
        assert_ne!(
            &at(65, 75)[..3],
            &sel_c.to_array()[..3],
            "shading outside stays"
        );
        let ink = (85..106)
            .flat_map(|y| (72..140).map(move |x| (x, y)))
            .map(|(x, y)| luma(at(x, y)));
        let extreme = if dark {
            ink.fold(0.0, f32::max)
        } else {
            ink.fold(f32::MAX, f32::min)
        };
        if dark {
            assert!(
                extreme > 245.0,
                "white text on the dark selection ({extreme})"
            );
        } else {
            assert!(extreme < 10.0, "black text on the selection ({extreme})");
        }
    }
}

#[test]
fn many_zoom_levels_stay_within_the_atlas_budget() {
    let fonts = fonts_or_skip!();
    let (doc, l) = sample_layout(&fonts, false);
    let ctx = egui::Context::default();
    let mut r = PageRenderer::new(fonts.clone());
    let opts = PaintOptions::default();
    for step in 0..40 {
        let zoom = 0.5 + step as f32 * 0.11;
        let px = zoom * scene::PX_PER_PT_100;
        let out = frame(&ctx, vec2(1400.0, 1000.0), 1.0, |ctx, painter| {
            r.paint_page(
                ctx,
                painter,
                &l.pages[0],
                &doc.images,
                Pos2::ZERO,
                px,
                &opts,
            );
            r.end_frame();
        });
        let _ = tessellate(&ctx, out);
    }
    let st = r.stats().atlas;
    assert!(st.pages <= super::atlas::HARD_MAX_PAGES, "{st:?}");
    assert!(r.stats().meshes.cached_pages <= 48);
}

// ---------------------------------------------------------------------------
// QA, timing and GPU (ignored; run explicitly)
// ---------------------------------------------------------------------------

/// Writes the sample document (and the docx fixtures) as PNGs for visual inspection:
/// `AXENTRA_RENDER_QA_DIR=/some/dir cargo test -p axentra-word qa_render_pngs -- --ignored`.
#[test]
#[ignore = "writes PNGs for visual QA"]
fn qa_render_pngs() {
    let fonts = fonts_or_skip!();
    let dir = scratch_dir("render-qa");
    for (name, opts) in [
        ("sample-100", QaRenderOptions::default()),
        (
            "sample-marks-150",
            QaRenderOptions {
                zoom: 1.5,
                show_marks: true,
                ..QaRenderOptions::default()
            },
        ),
        (
            "sample-dark",
            QaRenderOptions {
                dark_page: true,
                show_marks: true,
                ..QaRenderOptions::default()
            },
        ),
    ] {
        let out = qa_render_document(&sample_document(), &fonts, &dir.join(name), &opts).unwrap();
        eprintln!(
            "{name}: {} pages in {}",
            out.len(),
            dir.join(name).display()
        );
        assert!(out.len() >= 2);
    }
    let fixtures =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../crates/aw-docx/tests/fixtures");
    for f in ["minimal-sample.docx", "word365-sample.docx"] {
        let path = fixtures.join(f);
        if path.exists() {
            let opts = QaRenderOptions {
                dim_header_footer: true,
                ..QaRenderOptions::default()
            };
            let out = qa_render_file(&path, &dir.join(f.trim_end_matches(".docx")), &opts).unwrap();
            eprintln!("{f}: {} pages", out.len());
        }
    }
}

/// Paint timing for three dense pages (run in release:
/// `cargo test --release -p axentra-word paint_timing -- --ignored --nocapture`).
#[test]
#[ignore = "timing; run with --release"]
fn paint_timing() {
    let fonts = fonts_or_skip!();
    let para = "Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor \
                incididunt ut labore et dolore magna aliqua. Ut enim ad minim veniam, quis \
                nostrud exercitation ullamco laboris nisi ut aliquip ex ea commodo consequat. ";
    let paras: Vec<String> = (0..60).map(|_| para.repeat(3)).collect();
    let refs: Vec<&str> = paras.iter().map(String::as_str).collect();
    let doc = aw_model::testing::doc_with_paragraphs(&refs);
    let l = layout(&doc, &fonts, false);
    assert!(l.pages.len() >= 3);
    let glyphs: usize = l.pages[..3]
        .iter()
        .flat_map(|p| &p.items)
        .map(|i| match i {
            Item::Glyphs(g) => g.glyphs.len(),
            _ => 0,
        })
        .sum();
    let ctx = egui::Context::default();
    let mut r = PageRenderer::new(fonts.clone());
    let opts = PaintOptions::default();
    let px = scene::PX_PER_PT_100;
    let mut timings = Vec::new();
    for frame_no in 0..30 {
        let scroll = if frame_no >= 20 {
            frame_no as f32 * 7.3
        } else {
            0.0
        };
        let mut dt = 0.0;
        let out = frame(&ctx, vec2(1000.0, 3400.0), 1.25, |ctx, painter| {
            let t = Instant::now();
            for (i, page) in l.pages[..3].iter().enumerate() {
                let y = 10.0 - scroll + i as f32 * (page.height * px + 16.0);
                r.paint_page(ctx, painter, page, &doc.images, pos2(40.0, y), px, &opts);
            }
            r.end_frame();
            dt = t.elapsed().as_secs_f64() * 1000.0;
        });
        let t = Instant::now();
        let prims = tessellate(&ctx, out);
        let tess = t.elapsed().as_secs_f64() * 1000.0;
        timings.push((dt, tess, prims.len()));
    }
    eprintln!("3 pages, {glyphs} glyphs");
    eprintln!(
        "first frame (rasterise + build): {:.2} ms paint",
        timings[0].0
    );
    let steady: Vec<_> = timings[2..20].iter().map(|t| t.0).collect();
    let scroll: Vec<_> = timings[20..].iter().map(|t| t.0).collect();
    let tess: Vec<_> = timings[2..].iter().map(|t| t.1).collect();
    let max = |v: &[f64]| v.iter().cloned().fold(0.0, f64::max);
    eprintln!(
        "steady paint max {:.3} ms, scrolling paint max {:.3} ms, egui tessellate max {:.3} ms",
        max(&steady),
        max(&scroll),
        max(&tess)
    );
    // A fresh build of all three pages with warm glyphs (e.g. after an edit to each).
    let mut r2 = PageRenderer::new(fonts.clone());
    let _ = tessellate(
        &ctx,
        frame(&ctx, vec2(1000.0, 3400.0), 1.25, |ctx, painter| {
            for page in &l.pages[..3] {
                r2.paint_page(ctx, painter, page, &doc.images, Pos2::ZERO, px, &opts);
            }
            r2.end_frame();
        }),
    );
    let mut rebuild = 0.0;
    let mut edited: Vec<Page> = l.pages[..3].to_vec();
    for p in &mut edited {
        p.items.push(Item::Fill {
            rect: LRect::new(0.0, 0.0, 1.0, 1.0),
            color: 0xFFFFFF,
        });
    }
    let _ = tessellate(
        &ctx,
        frame(&ctx, vec2(1000.0, 3400.0), 1.25, |ctx, painter| {
            let t = Instant::now();
            for page in &edited {
                r2.paint_page(ctx, painter, page, &doc.images, Pos2::ZERO, px, &opts);
            }
            r2.end_frame();
            rebuild = t.elapsed().as_secs_f64() * 1000.0;
        }),
    );
    eprintln!("rebuild 3 pages (warm atlas): {rebuild:.2} ms");
    if !cfg!(debug_assertions) {
        assert!(max(&steady) < 4.0 && max(&scroll) < 4.0, "paint too slow");
    }
}

// ---------------------------------------------------------------------------
// Drawings: vector shapes and cropped pictures (floating / inline DrawingML)
// ---------------------------------------------------------------------------

fn drawing_shape(
    segs: Vec<aw_layout::PathSeg>,
    fill: Option<u32>,
    stroke: Option<(f32, u32, Vec<f32>)>,
    even_odd: bool,
    behind: bool,
) -> Item {
    Item::Path(Box::new(aw_layout::ShapePath {
        segs,
        fill: fill.map(|color| aw_layout::ShapePaint { color, alpha: 255 }),
        even_odd,
        stroke: stroke.map(|(width, color, dash)| aw_layout::ShapeStroke {
            width,
            paint: aw_layout::ShapePaint { color, alpha: 255 },
            dash,
            cap: aw_layout::StrokeCap::Butt,
            join: aw_layout::StrokeJoin::Miter,
        }),
        story: StoryId::Body,
        behind,
    }))
}

fn closed_poly(pts: &[(f32, f32)]) -> Vec<aw_layout::PathSeg> {
    use aw_layout::PathSeg as S;
    let mut v: Vec<S> = pts
        .iter()
        .enumerate()
        .map(|(i, &(x, y))| {
            if i == 0 {
                S::MoveTo(x, y)
            } else {
                S::LineTo(x, y)
            }
        })
        .collect();
    v.push(S::Close);
    v
}

#[test]
fn drawing_shapes_and_cropped_pictures_render_on_gpu_and_cpu() {
    let fonts = fonts_or_skip!();
    let mut store = ImageStore::default();
    let two_tone = image::RgbImage::from_fn(20, 10, |x, _| {
        if x < 10 {
            image::Rgb([0, 0, 255])
        } else {
            image::Rgb([255, 0, 0])
        }
    });
    let mut png = Vec::new();
    image::DynamicImage::ImageRgb8(two_tone)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .unwrap();
    let img = store.add(png.into(), "png");
    let mut ring = closed_poly(&[
        (300.0, 100.0),
        (400.0, 100.0),
        (400.0, 200.0),
        (300.0, 200.0),
    ]);
    ring.extend(closed_poly(&[
        (330.0, 130.0),
        (370.0, 130.0),
        (370.0, 170.0),
        (330.0, 170.0),
    ]));
    let text = run_of(&fonts, "Text over a shape", (100.0, 420.0), 20.0, 0x000000);
    let page = letter_page(vec![
        // Behind the text: a light yellow block the text is drawn over.
        drawing_shape(
            closed_poly(&[(90.0, 395.0), (300.0, 395.0), (300.0, 430.0), (90.0, 430.0)]),
            Some(0xFFFF99),
            None,
            false,
            true,
        ),
        Item::Glyphs(text),
        // A concave arrow (triangulated) and an even-odd ring.
        drawing_shape(
            closed_poly(&[
                (100.0, 120.0),
                (160.0, 120.0),
                (160.0, 100.0),
                (200.0, 150.0),
                (160.0, 200.0),
                (160.0, 180.0),
                (100.0, 180.0),
            ]),
            Some(0xCC0000),
            Some((2.0, 0x000000, Vec::new())),
            false,
            false,
        ),
        drawing_shape(ring, Some(0x00AA00), None, true, false),
        // Dashed blue line.
        drawing_shape(
            vec![
                aw_layout::PathSeg::MoveTo(100.0, 300.0),
                aw_layout::PathSeg::LineTo(400.0, 300.0),
            ],
            None,
            Some((6.0, 0x0000FF, vec![30.0, 30.0])),
            false,
            false,
        ),
        // A picture cropped to its right (red) half.
        Item::Picture {
            rect: LRect::new(200.0, 500.0, 200.0, 50.0),
            clip: LRect::new(300.0, 500.0, 100.0, 50.0),
            image: img,
            story: StoryId::Body,
            behind: false,
        },
    ]);
    let ctx = egui::Context::default();
    let mut gl = SoftGl::default();
    let mut r = PageRenderer::new(fonts.clone());
    let opts = PaintOptions {
        dim: DimMode::None,
        ..PaintOptions::default()
    };
    let mut gpu = Vec::new();
    let mut w = 0;
    for _ in 0..200 {
        (gpu, w, _) = gpu_render(
            &mut gl,
            &ctx,
            &mut r,
            &page,
            &store,
            1.0,
            1.0,
            &opts,
            |_, _| {},
        );
        if r.stats().images.ready >= 1 {
            (gpu, w, _) = gpu_render(
                &mut gl,
                &ctx,
                &mut r,
                &page,
                &store,
                1.0,
                1.0,
                &opts,
                |_, _| {},
            );
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let (cpu, cw, _) = r.render_page_cpu(&page, &store, 1.0);
    let gpu_px = |x: usize, y: usize| gpu[y * w + x].to_array();
    let cpu_px = |x: usize, y: usize| {
        let i = (y * cw as usize + x) * 4;
        [cpu[i], cpu[i + 1], cpu[i + 2], cpu[i + 3]]
    };
    let near = |p: [u8; 4], q: [u8; 3], tol: u8| p.iter().zip(q).all(|(a, b)| a.abs_diff(b) <= tol);
    for (name, px) in [
        ("gpu", &gpu_px as &dyn Fn(usize, usize) -> [u8; 4]),
        ("cpu", &cpu_px),
    ] {
        // Arrow: the shaft, the head, and the notch between head and shaft is empty.
        assert!(
            near(px(130, 150), [0xCC, 0, 0], 8),
            "{name} shaft {:?}",
            px(130, 150)
        );
        assert!(
            near(px(180, 150), [0xCC, 0, 0], 8),
            "{name} head {:?}",
            px(180, 150)
        );
        assert!(
            near(px(130, 110), [255, 255, 255], 8),
            "{name} notch {:?}",
            px(130, 110)
        );
        assert!(
            luma(px(100, 150)) < 100.0,
            "{name} outline {:?}",
            px(100, 150)
        );
        // Ring and its even-odd hole.
        assert!(near(px(310, 150), [0, 0xAA, 0], 8), "{name} ring");
        assert!(
            near(px(350, 150), [255, 255, 255], 8),
            "{name} hole {:?}",
            px(350, 150)
        );
        // Dashes.
        assert!(
            near(px(115, 300), [0, 0, 255], 8),
            "{name} dash {:?}",
            px(115, 300)
        );
        assert!(
            near(px(145, 300), [255, 255, 255], 8),
            "{name} gap {:?}",
            px(145, 300)
        );
        // Behind-text block under the text: yellow around, black glyph ink on top.
        assert!(
            near(px(295, 400), [0xFF, 0xFF, 0x99], 8),
            "{name} behind {:?}",
            px(295, 400)
        );
        let ink = (100..250)
            .flat_map(|x| (400..425).map(move |y| (x, y)))
            .filter(|&(x, y)| luma(px(x, y)) < 80.0)
            .count();
        assert!(
            ink > 100,
            "{name}: the text stays visible over the shape ({ink})"
        );
        // Cropped picture: red inside the clip, nothing left of it.
        assert!(
            near(px(350, 525), [255, 0, 0], 40),
            "{name} crop {:?}",
            px(350, 525)
        );
        assert!(
            near(px(250, 525), [255, 255, 255], 8),
            "{name} clipped {:?}",
            px(250, 525)
        );
    }
}
