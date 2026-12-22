//! Page renderer: paints `aw_layout::Page`s into egui with our own glyph atlas
//! (aw-text rasteriser -> egui textures -> meshes), images and overlays.
//!
//! CONTRACT (implemented by the render agent; signatures fixed — extend, don't change).
//! Coordinates: layout uses points with the page origin top-left; the caller passes the
//! page's top-left `origin` in egui logical points and `px_per_pt` (ViewState::px_per_pt()).
//! Device pixels = logical points * ctx.pixels_per_point().
//!
//! # Using it (host)
//!
//! ```text
//! renderer.set_document_sections(&doc);              // after open / section edits (labels)
//! each frame, for each visible page:
//!     renderer.paint_page_background(painter, page_rect, dark);
//!     renderer.paint_selection(..) / paint_find_highlight(..)   // before or after paint_page
//!     renderer.paint_page(ctx, painter, page, &doc.images, page_rect.min, px_per_pt, &opts);
//!     renderer.paint_squiggle(..); renderer.paint_caret(..);
//! renderer.end_frame();
//! ```
//!
//! * Page content is turned into a display list (`scene`), then into meshes that are
//!   cached per page content + zoom + scale + options (`gpu`), so an unchanged page costs a
//!   content hash and a few `Arc` clones per frame. Chunks outside `PaintOptions::clip` are
//!   culled.
//! * `paint_page` leaves a slot between the page's fills and its text. Selection and find
//!   highlights for the same page (same painter layer and origin, same egui pass), painted
//!   before or after `paint_page`, end up in that slot, so they cover shading but sit under
//!   the text like Word's (selected text keeps its colour); see `under`.
//! * `render_page_cpu` draws the same display list on the CPU (QA PNGs, thumbnails);
//!   see also [`qa_render_file`].

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use aw_layout::{CaretGeom, Page, Rect as LRect};
use aw_model::{Document, ImageStore, SectionStart};
use aw_text::{FaceId, FontSystem};
use eframe::egui::{self, Color32, Painter, Pos2, Shape};

mod atlas;
mod cpu;
mod gpu;
mod hash;
mod images;
mod overlay;
mod qa;
mod scene;
mod shapes;
#[cfg(test)]
mod softgl;
#[cfg(test)]
mod tests;
mod under;

pub use atlas::AtlasStats;
pub use gpu::MeshStats;
pub use images::ImageStats;
pub use overlay::{
    FIND_COLOR, FIND_COLOR_DARK, FIND_CURRENT_COLOR, FIND_CURRENT_COLOR_DARK, GRAMMAR_COLOR,
    SELECTION_COLOR, SELECTION_COLOR_DARK, SELECTION_TINT, SPELLING_COLOR,
};
pub use qa::{QaRenderOptions, qa_render_document, qa_render_file, sample_document};

use atlas::GlyphAtlas;
use gpu::MeshCache;
use images::ImageCache;
use scene::{MarkFont, SECTION_BREAK_LABEL, SceneParams};
use under::Underlays;

/// Word's formatting-mark colour (a mid blue-grey).
pub const MARK_COLOR: Color32 = Color32::from_rgb(0x5B, 0x6F, 0x8F);
/// The page colour in dark page mode.
pub const DARK_PAGE_COLOR: Color32 = scene::DARK_PAGE_COLOR;

/// Which stories to draw faded (Word dims the header/footer while editing the body and
/// the body while editing the header/footer).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DimMode {
    #[default]
    HeaderFooter,
    Body,
    None,
    /// Editing the header/footer with Header & Footer > Show Document Text unchecked:
    /// the body (and its notes) is not drawn at all, only the headers and footers.
    HideBody,
}

/// Formatting marks shown even without Show/Hide ¶ (File > Options > Display, "Always
/// show these formatting marks on the screen").
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct MarkSet {
    /// Tab characters (→).
    pub tabs: bool,
    /// Spaces (·).
    pub spaces: bool,
    /// Paragraph marks (¶), with end-of-cell marks and line breaks.
    pub paragraphs: bool,
}

impl MarkSet {
    /// Whether any mark is asked for (layout then emits marks).
    pub fn any(self) -> bool {
        self.tabs || self.spaces || self.paragraphs
    }

    /// Whether marks of `kind` are drawn.
    pub fn shows(self, kind: aw_layout::MarkKind) -> bool {
        use aw_layout::MarkKind as K;
        match kind {
            K::Tab => self.tabs,
            K::Space => self.spaces,
            K::Pilcrow | K::CellEnd | K::LineBreak => self.paragraphs,
            _ => false,
        }
    }

    fn bits(self) -> u32 {
        u32::from(self.tabs) | (u32::from(self.spaces) << 1) | (u32::from(self.paragraphs) << 2)
    }
}

#[derive(Clone, Debug)]
pub struct PaintOptions {
    pub show_marks: bool,
    /// Marks shown without Show/Hide ¶.
    pub marks: MarkSet,
    pub dim: DimMode,
    /// Visible area in logical points; everything outside is culled.
    pub clip: egui::Rect,
    /// Colour of formatting marks (Word: a mid blue-grey).
    pub mark_color: Color32,
    /// Draw the page with inverted luminance (dark page mode). Saved colours never change.
    pub dark_page: bool,
}

impl Default for PaintOptions {
    /// Body editing: no marks, header/footer dimmed, nothing culled, Word's mark colour.
    fn default() -> Self {
        Self {
            show_marks: false,
            marks: MarkSet::default(),
            dim: DimMode::HeaderFooter,
            clip: egui::Rect::EVERYTHING,
            mark_color: MARK_COLOR,
            dark_page: false,
        }
    }
}

/// Options for [`PageRenderer::render_page_cpu_with`].
#[derive(Clone, Debug, PartialEq)]
pub struct CpuRenderOptions {
    pub show_marks: bool,
    pub marks: MarkSet,
    pub dim: DimMode,
    pub mark_color: Color32,
    pub dark_page: bool,
}

impl Default for CpuRenderOptions {
    /// What a printed page / thumbnail shows: no marks, nothing dimmed.
    fn default() -> Self {
        Self {
            show_marks: false,
            marks: MarkSet::default(),
            dim: DimMode::None,
            mark_color: MARK_COLOR,
            dark_page: false,
        }
    }
}

/// Cache counters (diagnostics, tests, the host's debug overlay).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RenderStats {
    pub atlas: AtlasStats,
    pub meshes: MeshStats,
    pub images: ImageStats,
}

/// Owns GPU-side caches. One per window.
pub struct PageRenderer {
    fonts: Arc<FontSystem>,
    atlas: GlyphAtlas,
    meshes: MeshCache,
    images: ImageCache,
    marks: OnceLock<MarkFont>,
    /// `FaceInfo::{synthetic_bold, synthetic_italic}` per face.
    faces: Mutex<HashMap<FaceId, (bool, bool)>>,
    /// Start type of each section (`Document::sections()` order), for break labels.
    section_starts: Vec<SectionStart>,
    sections_hash: u64,
    ctx: Option<egui::Context>,
    pass: Option<u64>,
    ended: bool,
    underlays: Mutex<Underlays>,
}

impl std::fmt::Debug for PageRenderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PageRenderer")
            .field("stats", &self.stats())
            .finish_non_exhaustive()
    }
}

fn synth_flags(
    faces: &Mutex<HashMap<FaceId, (bool, bool)>>,
    fonts: &FontSystem,
    face: FaceId,
) -> (bool, bool) {
    let mut map = faces.lock().unwrap_or_else(PoisonError::into_inner);
    *map.entry(face).or_insert_with(|| {
        let info = fonts.face_info(face);
        (info.synthetic_bold, info.synthetic_italic)
    })
}

fn section_label(starts: &[SectionStart], ending: usize) -> &'static str {
    starts
        .get(ending.saturating_add(1))
        .map_or(SECTION_BREAK_LABEL, |s| scene::section_break_label(*s))
}

impl PageRenderer {
    pub fn new(fonts: Arc<FontSystem>) -> Self {
        Self {
            fonts,
            atlas: GlyphAtlas::new(),
            meshes: MeshCache::new(),
            images: ImageCache::new(),
            marks: OnceLock::new(),
            faces: Mutex::new(HashMap::new()),
            section_starts: Vec::new(),
            sections_hash: 0,
            ctx: None,
            pass: None,
            ended: true,
            underlays: Mutex::new(Underlays::default()),
        }
    }

    /// The font system glyphs are rasterised with.
    pub fn fonts(&self) -> &Arc<FontSystem> {
        &self.fonts
    }

    /// Record the section start types of `doc` so section-break marks read "Section Break
    /// (Next Page)", "(Continuous)", ... like Word (otherwise they read "Section Break").
    /// Cheap; call after opening a document and after section edits.
    pub fn set_document_sections(&mut self, doc: &Document) {
        let starts: Vec<SectionStart> = doc.sections().iter().map(|(_, s)| s.start).collect();
        if starts != self.section_starts {
            let mut h = hash::Fx::new(0x5EC7);
            h.u64(starts.len() as u64);
            for s in &starts {
                h.u32(*s as u32);
            }
            self.sections_hash = h.finish();
            self.section_starts = starts;
        }
    }

    /// Drop every cached mesh and glyph (e.g. after fonts were added to the font system).
    pub fn invalidate(&mut self) {
        self.meshes.clear();
        self.atlas = GlyphAtlas::new();
        if let Some(ctx) = &self.ctx {
            self.atlas.set_context(ctx);
        }
        self.faces
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        self.marks = OnceLock::new();
    }

    /// Cache counters.
    pub fn stats(&self) -> RenderStats {
        RenderStats {
            atlas: self.atlas.stats(),
            meshes: self.meshes.stats(),
            images: self.images.stats(),
        }
    }

    fn begin(&mut self, ctx: &egui::Context) {
        let pass = ctx.cumulative_pass_nr();
        if self.pass == Some(pass) {
            return;
        }
        if self.pass.is_some() && !self.ended {
            // The host did not call end_frame last frame; keep the caches bounded anyway.
            self.maintain();
        }
        self.pass = Some(pass);
        self.ended = false;
        // Highlights requested this pass before the first page was painted stay.
        self.underlays
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .keep_pass(pass);
        if self.ctx.as_ref() != Some(ctx) {
            self.ctx = Some(ctx.clone());
        }
        self.atlas.set_context(ctx);
        self.images.poll(ctx);
    }

    fn maintain(&mut self) {
        self.meshes.end_frame(self.atlas.frame());
        let repaint = self.atlas.end_frame();
        self.images.end_frame();
        self.underlays
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        if repaint && let Some(ctx) = &self.ctx {
            ctx.request_repaint();
        }
    }

    /// White page + Word-like soft shadow in `rect` (logical points).
    pub fn paint_page_background(&mut self, painter: &Painter, rect: egui::Rect, dark_page: bool) {
        overlay::page_background(painter, rect, dark_page);
    }

    /// Paint all items of one page with its top-left at `origin`.
    #[allow(clippy::too_many_arguments)] // contract signature
    pub fn paint_page(
        &mut self,
        ctx: &egui::Context,
        painter: &Painter,
        page: &Page,
        images: &ImageStore,
        origin: Pos2,
        px_per_pt: f32,
        opts: &PaintOptions,
    ) {
        self.begin(ctx);
        let ppp = painter.pixels_per_point();
        if !(ppp.is_finite() && ppp > 0.0 && px_per_pt.is_finite() && px_per_pt > 0.0) {
            return;
        }
        if !(page.width.is_finite()
            && page.height.is_finite()
            && page.width > 0.0
            && page.height > 0.0)
        {
            return;
        }
        let o = overlay::snap_pos(origin, ppp);
        if !(o.x.is_finite() && o.y.is_finite() && o.x.abs() < 1e7 && o.y.abs() < 1e7) {
            return;
        }
        let page_rect = egui::Rect::from_min_size(
            o,
            egui::vec2(page.width * px_per_pt, page.height * px_per_pt),
        );
        let clip = opts.clip.intersect(painter.clip_rect());
        if !(clip.is_positive() && page_rect.intersects(clip)) {
            return;
        }
        let scale = px_per_pt * ppp;
        if !(scale.is_finite() && scale > 0.0 && page.width * scale < 1e7) {
            return;
        }
        let params = SceneParams {
            scale,
            show_marks: opts.show_marks,
            marks: opts.marks,
            dim: opts.dim,
            dark_page: opts.dark_page,
            mark_color: opts.mark_color,
        };
        let mut salt = hash::Fx::new(0xA11CE);
        salt.f32x2(scale, ppp);
        salt.u32(
            u32::from(opts.show_marks)
                | (u32::from(opts.dark_page) << 1)
                | ((opts.dim as u32) << 2)
                | (opts.marks.bits() << 8),
        );
        salt.u32(u32::from_le_bytes(opts.mark_color.to_array()));
        salt.u64(self.sections_hash);
        let key = hash::page_hash(page, salt.finish());

        let Self {
            fonts,
            atlas,
            meshes,
            images: image_cache,
            marks,
            faces,
            section_starts,
            underlays,
            ..
        } = self;
        let marks = marks.get_or_init(|| MarkFont::new(fonts));
        let entry = meshes.get(key, atlas, |atlas| {
            let mut synth = |face| synth_flags(faces, fonts, face);
            let labels = |i| section_label(section_starts, i);
            let scene = scene::build(page, marks, &params, &mut synth, &labels);
            gpu::build_page(&scene, atlas, fonts, ppp)
        });
        atlas.sync();

        let unit = (scale / scene::PX_PER_PT_100).max(0.05);
        let dark = opts.dark_page;
        let mut draw_image =
            |rect: egui::Rect, id, fade, clip: Option<egui::Rect>, out: &mut Vec<Shape>| match clip
            {
                None => image_cache.shapes(ctx, images, id, rect, ppp, unit, fade, dark, out),
                Some(c) => {
                    let mut part = Vec::new();
                    image_cache.shapes(ctx, images, id, rect, ppp, unit, fade, dark, &mut part);
                    shapes::clip_shapes(&mut part, c);
                    out.append(&mut part);
                }
            };
        let mut shapes = Vec::new();
        let mut culled = gpu::emit(&mut entry.under, o, clip, &mut shapes, &mut draw_image);
        painter.extend(std::mem::take(&mut shapes));
        let idx = painter.add(Shape::Noop);
        culled += gpu::emit(&mut entry.ink, o, clip, &mut shapes, &mut draw_image);
        painter.extend(shapes);
        meshes.count_culled(culled);

        underlays
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .open_slot(painter, ctx.cumulative_pass_nr(), o, opts.dark_page, idx);
    }

    fn request(&self, painter: &Painter, origin: Pos2, request: under::Request) {
        let pass = painter.ctx().cumulative_pass_nr();
        self.underlays
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .request(painter, pass, origin, request);
    }

    /// Selection highlight rectangles (page coordinates, points).
    pub fn paint_selection(
        &self,
        painter: &Painter,
        rects: &[LRect],
        origin: Pos2,
        px_per_pt: f32,
    ) {
        let ppp = painter.pixels_per_point();
        if !(ppp > 0.0 && px_per_pt.is_finite() && px_per_pt > 0.0) || rects.is_empty() {
            return;
        }
        let o = overlay::snap_pos(origin, ppp);
        let rects: Vec<egui::Rect> = rects
            .iter()
            .filter_map(|r| overlay::page_rect(r, o, px_per_pt, ppp))
            .collect();
        if !rects.is_empty() {
            self.request(painter, o, under::Request::Selection(rects));
        }
    }

    pub fn paint_caret(
        &self,
        painter: &Painter,
        caret: &CaretGeom,
        origin: Pos2,
        px_per_pt: f32,
        color: Color32,
    ) {
        let ppp = painter.pixels_per_point();
        if !(ppp > 0.0 && px_per_pt.is_finite() && px_per_pt > 0.0) {
            return;
        }
        let o = overlay::snap_pos(origin, ppp);
        if let Some(r) = overlay::caret_rect(caret, o, px_per_pt, ppp) {
            painter.rect_filled(r, 0.0, color);
        }
    }

    /// Red wavy spelling underline from x0 to x1 just below `baseline` (page points).
    pub fn paint_squiggle(
        &self,
        painter: &Painter,
        x0: f32,
        x1: f32,
        baseline: f32,
        origin: Pos2,
        px_per_pt: f32,
    ) {
        let ppp = painter.pixels_per_point();
        if !(ppp > 0.0 && px_per_pt.is_finite() && px_per_pt > 0.0) {
            return;
        }
        let o = overlay::snap_pos(origin, ppp);
        if let Some(s) =
            overlay::squiggle_shape(x0, x1, baseline, o, px_per_pt, ppp, SPELLING_COLOR)
        {
            painter.add(s);
        }
    }

    /// Blue double underline for grammar issues from x0 to x1 below `baseline` (page points).
    pub fn paint_grammar_underline(
        &self,
        painter: &Painter,
        x0: f32,
        x1: f32,
        baseline: f32,
        origin: Pos2,
        px_per_pt: f32,
    ) {
        let ppp = painter.pixels_per_point();
        if !(ppp > 0.0 && px_per_pt.is_finite() && px_per_pt > 0.0) {
            return;
        }
        let o = overlay::snap_pos(origin, ppp);
        painter.extend(overlay::grammar_shapes(
            x0,
            x1,
            baseline,
            o,
            px_per_pt,
            ppp,
            GRAMMAR_COLOR,
        ));
    }

    /// Find-result highlight (page points).
    pub fn paint_find_highlight(
        &self,
        painter: &Painter,
        rect: LRect,
        current: bool,
        origin: Pos2,
        px_per_pt: f32,
    ) {
        let ppp = painter.pixels_per_point();
        if !(ppp > 0.0 && px_per_pt.is_finite() && px_per_pt > 0.0) {
            return;
        }
        let o = overlay::snap_pos(origin, ppp);
        let Some(r) = overlay::page_rect(&rect, o, px_per_pt, ppp) else {
            return;
        };
        self.request(painter, o, under::Request::Find { rect: r, current });
    }

    /// Dashed header/footer boundary with the "Header"/"Footer" tab (editing mode).
    pub fn paint_header_footer_frame(
        &self,
        painter: &Painter,
        page: &Page,
        origin: Pos2,
        px_per_pt: f32,
        footer: bool,
        label: &str,
    ) {
        overlay::header_footer_frame(painter, page, origin, px_per_pt, footer, label);
    }

    /// Call once per frame after painting: evicts unused glyph/image cache entries.
    pub fn end_frame(&mut self) {
        self.maintain();
        self.ended = true;
    }

    /// Render one page to RGBA pixels on the CPU (QA and thumbnails): returns (rgba, w, h).
    pub fn render_page_cpu(
        &self,
        page: &Page,
        images: &ImageStore,
        px_per_pt: f32,
    ) -> (Vec<u8>, u32, u32) {
        self.render_page_cpu_with(page, images, px_per_pt, &CpuRenderOptions::default())
    }

    /// [`Self::render_page_cpu`] with marks / dimming / dark page. `(Vec::new(), 0, 0)` for
    /// a page that cannot be drawn (invalid size, or above 16384 px a side / 120 Mpx).
    pub fn render_page_cpu_with(
        &self,
        page: &Page,
        images: &ImageStore,
        px_per_pt: f32,
        opts: &CpuRenderOptions,
    ) -> (Vec<u8>, u32, u32) {
        if !(px_per_pt.is_finite() && px_per_pt > 0.0) {
            return (Vec::new(), 0, 0);
        }
        let Some((w, h)) = cpu::canvas_size(page.width * px_per_pt, page.height * px_per_pt) else {
            return (Vec::new(), 0, 0);
        };
        let marks = self.marks.get_or_init(|| MarkFont::new(&self.fonts));
        let params = SceneParams {
            scale: px_per_pt,
            show_marks: opts.show_marks,
            marks: opts.marks,
            dim: opts.dim,
            dark_page: opts.dark_page,
            mark_color: opts.mark_color,
        };
        let mut synth = |face| synth_flags(&self.faces, &self.fonts, face);
        let labels = |i| section_label(&self.section_starts, i);
        let scene = scene::build(page, marks, &params, &mut synth, &labels);
        let bg = if opts.dark_page {
            scene::DARK_PAGE_COLOR
        } else {
            scene::PAGE_COLOR
        };
        let mut canvas = cpu::Canvas::new(w, h, bg);
        let unit = px_per_pt / scene::PX_PER_PT_100;
        cpu::draw(
            &mut canvas,
            &scene.under,
            &self.fonts,
            images,
            unit,
            opts.dark_page,
        );
        cpu::draw(
            &mut canvas,
            &scene.ink,
            &self.fonts,
            images,
            unit,
            opts.dark_page,
        );
        (canvas.rgba, w, h)
    }
}
