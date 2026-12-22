//! The document view inside `ui_canvas`: Print Layout pages on the grey canvas, scrolling,
//! zoom anchoring, rulers, virtualised painting through the page renderer, the caret, the
//! selection, find highlights, spelling squiggles, header/footer frames, picture handles
//! and the info bar. It makes room for the Document Recovery pane, which
//! [`crate::recovery::pane`] draws.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use aw_layout::{CaretGeom, LayoutDoc, LineBox, Rect as LRect};
use aw_model::{BlockPath, Selection, StoryId};
use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Id, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2,
    pos2, vec2,
};

use super::host::EditorHost;
use super::input::{self, ClickCounter, ContextTarget, Drag, ImageDrag};
use super::render::{DimMode, PaintOptions};
use crate::command::ViewMode;
use crate::host::{RULER_SIZE, ViewState};
use crate::settings::MeasurementUnit;

/// Gap between pages (and around them) at 100%, logical points.
pub const PAGE_GAP: f32 = 16.0;
/// Height of the yellow info bar.
pub const INFO_BAR_HEIGHT: f32 = 30.0;
/// Below this zoom, pages that fit side by side are shown in rows.
pub const MULTI_PAGE_ZOOM: f32 = 0.75;
/// Distance kept between the caret and the viewport edge when scrolling it into view.
pub const REVEAL_MARGIN: f32 = 24.0;

/// Where the pages sit in the scrollable content (content coordinates, logical points).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Placement {
    pub pages: Vec<Rect>,
    pub content: Vec2,
}

/// Lay pages out vertically (or in rows when zoomed out far enough for several to fit),
/// centred horizontally with [`PAGE_GAP`] around them.
pub fn place_pages(
    sizes_pt: &[(f32, f32)],
    px_per_pt: f32,
    viewport_w: f32,
    multi: bool,
) -> Placement {
    let px = if px_per_pt.is_finite() && px_per_pt > 0.0 {
        px_per_pt
    } else {
        1.0
    };
    let gap = PAGE_GAP;
    let sizes: Vec<Vec2> = sizes_pt
        .iter()
        .map(|&(w, h)| {
            let w = if w.is_finite() && w > 0.0 { w } else { 612.0 };
            let h = if h.is_finite() && h > 0.0 { h } else { 792.0 };
            vec2((w * px).round().max(1.0), (h * px).round().max(1.0))
        })
        .collect();
    let max_w = sizes.iter().map(|s| s.x).fold(0.0f32, f32::max);
    let avail = if viewport_w.is_finite() {
        viewport_w.max(0.0)
    } else {
        0.0
    };
    let per_row = if multi && max_w > 0.0 {
        (((avail - gap) / (max_w + gap)).floor() as usize).max(1)
    } else {
        1
    };
    let rows: Vec<&[Vec2]> = sizes.chunks(per_row.max(1)).collect();
    let row_widths: Vec<f32> = rows
        .iter()
        .map(|r| r.iter().map(|s| s.x).sum::<f32>() + gap * (r.len().saturating_sub(1)) as f32)
        .collect();
    let widest = row_widths.iter().copied().fold(0.0f32, f32::max);
    let content_w = (widest + 2.0 * gap).max(avail);
    let mut pages = Vec::with_capacity(sizes.len());
    let mut y = gap;
    for (r, row) in rows.iter().enumerate() {
        let mut x = ((content_w - row_widths[r]) / 2.0).max(gap).round();
        let h = row.iter().map(|s| s.y).fold(0.0f32, f32::max);
        for s in row.iter() {
            pages.push(Rect::from_min_size(pos2(x, y), *s));
            x += s.x + gap;
        }
        y += h + gap;
    }
    if pages.is_empty() {
        y = 2.0 * gap;
    }
    Placement {
        pages,
        content: vec2(content_w, y),
    }
}

/// The scroll offset that brings `target` (content coordinates) into a viewport of
/// `view` size at `offset`, keeping `margin` from the edges; `None` when it is visible.
pub fn reveal_offset(target: Rect, offset: Vec2, view: Vec2, margin: f32) -> Option<Vec2> {
    let mut o = offset;
    let m_y = margin.min(view.y / 4.0);
    let m_x = margin.min(view.x / 4.0);
    if target.top() < o.y + m_y {
        o.y = (target.top() - m_y).max(0.0);
    } else if target.bottom() > o.y + view.y - m_y {
        o.y = (target.bottom() - view.y + m_y).max(0.0);
    }
    if target.left() < o.x + m_x {
        o.x = (target.left() - m_x).max(0.0);
    } else if target.right() > o.x + view.x - m_x {
        o.x = (target.right() - view.x + m_x).max(0.0);
    }
    (o != offset).then_some(o)
}

/// Screen geometry of the pages this frame.
#[derive(Clone, Debug)]
pub struct Geometry {
    /// Page rectangles on screen.
    pub pages: Vec<Rect>,
    /// Logical points per typographic point.
    pub px: f32,
    /// The visible document area on screen.
    pub viewport: Rect,
}

impl Default for Geometry {
    fn default() -> Self {
        Self {
            pages: Vec::new(),
            px: 0.0,
            viewport: Rect::NOTHING,
        }
    }
}

impl Geometry {
    /// The page under (or nearest to) a screen point and the point in page points.
    pub fn to_page(&self, p: Pos2) -> Option<(usize, f32, f32)> {
        if self.pages.is_empty() || self.px <= 0.0 {
            return None;
        }
        let i = self
            .pages
            .iter()
            .position(|r| r.contains(p))
            .unwrap_or_else(|| {
                // Nearest page by distance to its rectangle.
                let mut best = (0usize, f32::INFINITY);
                for (i, r) in self.pages.iter().enumerate() {
                    let d = r.distance_sq_to_pos(p);
                    if d < best.1 {
                        best = (i, d);
                    }
                }
                best.0
            });
        let r = self.pages[i];
        Some((i, (p.x - r.min.x) / self.px, (p.y - r.min.y) / self.px))
    }

    /// A page point on screen.
    pub fn to_screen(&self, page: usize, x: f32, y: f32) -> Option<Pos2> {
        let r = self.pages.get(page)?;
        Some(pos2(r.min.x + x * self.px, r.min.y + y * self.px))
    }

    /// A page rectangle (points) on screen.
    pub fn rect_to_screen(&self, page: usize, r: &LRect) -> Option<Rect> {
        let min = self.to_screen(page, r.x, r.y)?;
        Some(Rect::from_min_size(min, vec2(r.w * self.px, r.h * self.px)))
    }

    /// The page the status bar's "Page N of M" names: the caret's page while the caret
    /// (`(page, top, height)` in page points) is in the window, otherwise the page that
    /// fills most of the window, as Word's number follows scrolling. `None` when nothing
    /// was laid out on screen yet (the caller keeps the caret's page).
    pub fn status_page(&self, caret: Option<(usize, f32, f32)>) -> Option<usize> {
        // `px` NaN or not positive: nothing usable on screen.
        let scale_ok = self.px.is_finite() && self.px > 0.0;
        if self.pages.is_empty() || !scale_ok || !self.viewport.is_positive() {
            return None;
        }
        if let Some((page, top, height)) = caret
            && let Some(r) = self.pages.get(page)
        {
            let y0 = r.min.y + top * self.px;
            let y1 = y0 + height.max(0.0) * self.px;
            if y1 >= self.viewport.top() && y0 <= self.viewport.bottom() {
                return Some(page);
            }
        }
        let mut best: Option<(usize, f32)> = None;
        for (i, r) in self.pages.iter().enumerate() {
            let visible = r.intersect(self.viewport);
            if !visible.is_positive() {
                continue;
            }
            let area = visible.area();
            if best.is_none_or(|(_, a)| area > a) {
                best = Some((i, area));
            }
        }
        best.map(|(i, _)| i)
    }
}

/// x of a caret offset on a line (nearest stop at or before it).
pub fn x_at(line: &LineBox, offset: u32) -> f32 {
    let c = &line.carets;
    if c.is_empty() {
        return line.rect.x;
    }
    match c.binary_search_by_key(&offset, |s| s.0) {
        Ok(i) => c[i].1,
        Err(0) => c[0].1,
        Err(i) => c[i - 1].1,
    }
}

/// Indent marker or margin being dragged on a ruler.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RulerHandle {
    FirstLine,
    Hanging,
    Left,
    Right,
    MarginLeft,
    MarginRight,
    MarginTop,
    MarginBottom,
}

/// A ruler drag in progress: the handle and the current position in page points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RulerDrag {
    pub handle: RulerHandle,
    pub page: usize,
    pub pos_pt: f32,
}

/// Selection rectangles cached per (layout pointer, revision, selection).
type SelCache = (usize, u64, Selection, Arc<Vec<(usize, LRect)>>);
/// Table gridlines per page, cached per (layout pointer, revision).
type GridCache = (usize, u64, HashMap<usize, Arc<Vec<GridSeg>>>);
/// Find hits of one paragraph: (start, end, is current).
type HitMap<'a> = HashMap<(StoryId, &'a BlockPath), Vec<(u32, u32, bool)>>;

/// Per-window canvas state (scrolling, interaction, caches).
pub struct CanvasState {
    pub focus_id: Id,
    pub reveal_caret: bool,
    pub reveal_point: Option<(usize, f32)>,
    pub open_context_at_caret: bool,
    pub image_drag: Option<ImageDrag>,
    pub placement: Placement,
    pub scroll_offset: Vec2,
    pub pending_offset: Option<Vec2>,
    pub viewport_size: Vec2,
    pub last_zoom: f32,
    pub clicks: ClickCounter,
    pub drag: Option<Drag>,
    pub last_input: f64,
    pub caret_reset: bool,
    pub preedit: Option<String>,
    pub context: Option<ContextTarget>,
    /// A right-click this frame: open the context menu.
    pub context_new: bool,
    pub ruler_drag: Option<RulerDrag>,
    pub focused_once: bool,
    pub last_press_order: Option<egui::Order>,
    pub geometry: Geometry,
    sel_cache: Option<SelCache>,
    grid_cache: Option<GridCache>,
    pub info_dismissed: bool,
    /// The info bar lists every message (otherwise the first few and "Show all").
    pub info_expanded: bool,
    /// Revision the renderer's section labels were taken from.
    pub sections_rev: Option<u64>,
}

impl Default for CanvasState {
    fn default() -> Self {
        Self {
            focus_id: Id::new("axentra-word.document"),
            reveal_caret: false,
            reveal_point: None,
            open_context_at_caret: false,
            image_drag: None,
            placement: Placement::default(),
            scroll_offset: Vec2::ZERO,
            pending_offset: None,
            viewport_size: vec2(800.0, 600.0),
            last_zoom: 0.0,
            clicks: ClickCounter::default(),
            drag: None,
            last_input: 0.0,
            caret_reset: true,
            preedit: None,
            context: None,
            context_new: false,
            ruler_drag: None,
            focused_once: false,
            last_press_order: None,
            geometry: Geometry::default(),
            sel_cache: None,
            grid_cache: None,
            info_dismissed: false,
            info_expanded: false,
            sections_rev: None,
        }
    }
}

impl CanvasState {
    /// A new document: back to the top.
    pub fn reset_view(&mut self) {
        self.pending_offset = Some(Vec2::ZERO);
        self.drag = None;
        self.image_drag = None;
        self.context = None;
        self.ruler_drag = None;
        self.sel_cache = None;
        self.preedit = None;
        self.info_dismissed = false;
        self.info_expanded = false;
        self.reveal_caret = false;
        self.reveal_point = None;
    }

    /// The caret moved or the document changed: restart the blink phase solid.
    pub fn caret_moved(&mut self) {
        self.caret_reset = true;
    }
}

fn mark_color(dark_page: bool) -> Color32 {
    if dark_page {
        Color32::from_rgb(0x8F, 0xA8, 0xD8)
    } else {
        super::render::MARK_COLOR
    }
}

/// Paint and handle the document area.
pub fn show(host: &mut EditorHost, ui: &mut egui::Ui, view: &ViewState) {
    let ctx = ui.ctx().clone();
    let now = ctx.input(|i| i.time);
    if host.canvas.caret_reset {
        host.canvas.last_input = now;
        host.canvas.caret_reset = false;
    }
    let full = ui.max_rect();
    ui.painter().rect_filled(full, 0.0, view.colors.canvas);
    let mut area = full;
    if !host.info_bar.is_empty() && !host.canvas.info_dismissed {
        // At most about a third of the window, so the document stays usable.
        let max_h = (full.height() / 3.0).max(INFO_BAR_HEIGHT);
        area.min.y += paint_info_bar(host, ui, full, max_h, view);
    }
    // Document Recovery docks at the left and the document gets narrower (Word), so the
    // pane never covers the page.
    if host.recovery_open && !host.recovery.is_empty() && area.width() > 2.0 * RECOVERY_WIDTH {
        let pane = Rect::from_min_max(area.min, pos2(area.min.x + RECOVERY_WIDTH, area.max.y));
        area.min.x = pane.right();
        crate::recovery::pane(host, ui, pane);
    }
    let web = view.mode == ViewMode::WebLayout;
    let ruler = if view.show_ruler && !web {
        RULER_SIZE
    } else {
        0.0
    };
    let scroll_rect = Rect::from_min_max(area.min + vec2(ruler, ruler), area.max);
    if scroll_rect.width() < 8.0 || scroll_rect.height() < 8.0 {
        return;
    }
    let px = view.px_per_pt();

    // Zoom changed: keep the point at the top of the viewport where it was.
    let zoom_anchor = (host.canvas.last_zoom > 0.0
        && (host.canvas.last_zoom - view.zoom).abs() > 1e-4)
        .then(|| {
            let g = &host.canvas.geometry;
            g.to_page(pos2(g.viewport.center().x, g.viewport.top() + 1.0))
        })
        .flatten();
    host.canvas.last_zoom = view.zoom;

    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(scroll_rect));
    let layout_before = host.layout.current().clone();
    let sizes: Vec<(f32, f32)> = page_sizes(&layout_before, host);
    let multi = view.zoom < MULTI_PAGE_ZOOM;
    let placement = place_pages(&sizes, px, scroll_rect.width() - 12.0, multi);
    if let Some((page, x, y)) = zoom_anchor
        && let Some(r) = placement.pages.get(page)
    {
        // The page point that was at the top centre of the view stays there.
        let half = host.canvas.viewport_size.x / 2.0;
        host.canvas.pending_offset = Some(vec2(
            (r.min.x + x * px - half).max(0.0),
            (r.min.y + y * px - 1.0).max(0.0),
        ));
    }
    let mut sa = egui::ScrollArea::both()
        .id_salt("axentra-word.document.scroll")
        .auto_shrink(false)
        .animated(false)
        .scroll_source(egui::scroll_area::ScrollSource {
            scroll_bar: true,
            drag: egui::scroll_area::DragScroll::Never,
            mouse_wheel: true,
        });
    if let Some(off) = host.canvas.pending_offset.take() {
        sa = sa.scroll_offset(vec2(off.x.max(0.0), off.y.max(0.0)));
    }
    let out = sa.show_viewport(&mut child, |ui, viewport| {
        let (rect, resp) = ui.allocate_exact_size(placement.content, Sense::click_and_drag());
        let origin = rect.min;
        let viewport_screen = Rect::from_min_size(origin + viewport.min.to_vec2(), viewport.size());
        let geo = Geometry {
            pages: placement
                .pages
                .iter()
                .map(|r| r.translate(origin.to_vec2()))
                .collect(),
            px,
            viewport: viewport_screen,
        };
        host.canvas.geometry = geo.clone();
        let resp = resp.on_hover_cursor(CursorIcon::Text);
        input::handle(host, ui, &resp, &geo, view);
        // The edit just made is laid out now (synchronously when cheap), and painted with
        // the placement of the new layout.
        host.refresh();
        let layout = host.layout.current().clone();
        let sizes = page_sizes(&layout, host);
        let placement2 = place_pages(&sizes, px, scroll_rect.width() - 12.0, multi);
        let geo = Geometry {
            pages: placement2
                .pages
                .iter()
                .map(|r| r.translate(origin.to_vec2()))
                .collect(),
            px,
            viewport: viewport_screen,
        };
        host.canvas.geometry = geo.clone();
        host.canvas.placement = placement2;
        paint_pages(host, ui, &geo, &layout, view, now);
        input::context_menu(host, ui, &resp, view);
    });
    host.canvas.scroll_offset = out.state.offset;
    host.canvas.viewport_size = out.inner_rect.size();
    if host.canvas.placement.content != placement.content {
        ctx.request_repaint();
    }
    reveal(host, &ctx);
    if ruler > 0.0 {
        paint_rulers(host, ui, area, scroll_rect, view);
    }
    ime_output(host, &ctx);
}

/// Page sizes in points (one Letter page while nothing is laid out yet).
fn page_sizes(layout: &LayoutDoc, host: &EditorHost) -> Vec<(f32, f32)> {
    if layout.pages.is_empty() {
        let s = &host.editor.doc.final_section;
        vec![(
            aw_model::twips_to_pt(s.page_width.max(1440)),
            aw_model::twips_to_pt(s.page_height.max(1440)),
        )]
    } else {
        layout.pages.iter().map(|p| (p.width, p.height)).collect()
    }
}

/// Scroll the caret (or a requested page point) into view after a change.
fn reveal(host: &mut EditorHost, ctx: &egui::Context) {
    let c = &mut host.canvas;
    let geo = &c.geometry;
    let px = geo.px;
    let to_content = |page: usize, x: f32, y: f32, h: f32| -> Option<Rect> {
        let r = c.placement.pages.get(page)?;
        Some(Rect::from_min_size(
            pos2(r.min.x + x * px, r.min.y + y * px),
            vec2(2.0, (h * px).max(4.0)),
        ))
    };
    if let Some((page, y)) = c.reveal_point.take() {
        if let Some(r) = c.placement.pages.get(page) {
            let top = (r.min.y + y * px - PAGE_GAP).max(0.0);
            c.pending_offset = Some(vec2(c.scroll_offset.x, top));
            ctx.request_repaint();
        }
        c.reveal_caret = false;
        return;
    }
    if !c.reveal_caret || c.drag.is_some() {
        return;
    }
    let layout = host.layout.current();
    let sel = &host.editor.sel;
    let Some(caret) = layout.caret(&sel.focus, sel.affinity) else {
        // Background layout still running: try again next frame.
        if host.layout.busy() {
            ctx.request_repaint_after(Duration::from_millis(16));
        } else {
            c.reveal_caret = false;
        }
        return;
    };
    c.reveal_caret = false;
    if let Some(target) = to_content(caret.page, caret.x, caret.top, caret.height)
        && let Some(o) = reveal_offset(target, c.scroll_offset, c.viewport_size, REVEAL_MARGIN)
    {
        c.pending_offset = Some(o);
        ctx.request_repaint();
    }
}

/// Messages the info bar shows before "Show all" (Word stacks one bar per message).
pub const INFO_BAR_ROWS: usize = 3;

/// Which messages the info bar lists, and whether it ends with a "Show all (n)" or
/// "Show fewer" link.
pub fn info_bar_rows(count: usize, expanded: bool) -> (usize, Option<bool>) {
    if count <= INFO_BAR_ROWS {
        (count, None)
    } else if expanded {
        (count, Some(true))
    } else {
        (INFO_BAR_ROWS - 1, Some(false))
    }
}

/// The yellow message bar over the document: one row per message, each wrapped to the
/// window width, a "Show all" link when there are more than [`INFO_BAR_ROWS`], and a
/// close button. Returns the height it took (at most `max_h`; the list scrolls).
fn paint_info_bar(
    host: &mut EditorHost,
    ui: &mut egui::Ui,
    full: Rect,
    max_h: f32,
    view: &ViewState,
) -> f32 {
    let (bg, fg, border, link) = if view.dark {
        (
            Color32::from_rgb(0x4A, 0x40, 0x14),
            Color32::from_gray(0xF0),
            Color32::from_rgb(0x6B, 0x5D, 0x1E),
            Color32::from_rgb(0x9C, 0xC3, 0xFF),
        )
    } else {
        (
            Color32::from_rgb(0xFF, 0xF4, 0xCE),
            Color32::from_gray(0x24),
            Color32::from_rgb(0xE8, 0xD8, 0x8E),
            Color32::from_rgb(0x1A, 0x4F, 0xB8),
        )
    };
    let font = FontId::proportional(12.5);
    let text_w = (full.width() - 12.0 - 40.0).max(80.0);
    let (shown, toggle) = info_bar_rows(host.info_bar.len(), host.canvas.info_expanded);
    let galleys: Vec<_> = host.info_bar[..shown]
        .iter()
        .map(|m| ui.painter().layout(m.clone(), font.clone(), fg, text_w))
        .collect();
    const PAD: f32 = 7.0;
    const LINK_H: f32 = 22.0;
    let content_h: f32 = galleys.iter().map(|g| g.size().y + 2.0 * PAD).sum::<f32>()
        + if toggle.is_some() { LINK_H } else { 0.0 };
    // One more point for the rule under the bar.
    let height = (content_h + 1.0).clamp(INFO_BAR_HEIGHT, max_h.max(INFO_BAR_HEIGHT));
    let bar = Rect::from_min_size(full.min, vec2(full.width(), height));
    ui.painter().rect_filled(bar, 0.0, bg);
    ui.painter()
        .hline(bar.x_range(), bar.bottom() - 0.5, Stroke::new(1.0, border));
    let list = Rect::from_min_max(bar.min, pos2(bar.right() - 34.0, bar.bottom() - 1.0));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(list));
    egui::ScrollArea::vertical()
        .id_salt("axentra-word.infobar.scroll")
        .max_height(list.height())
        .auto_shrink([false, true])
        .show(&mut child, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for (i, g) in galleys.into_iter().enumerate() {
                let (r, _) = ui.allocate_exact_size(
                    vec2(list.width(), g.size().y + 2.0 * PAD),
                    Sense::hover(),
                );
                if i > 0 {
                    ui.painter().hline(
                        (r.left() + 12.0)..=r.right(),
                        r.top(),
                        Stroke::new(1.0, border),
                    );
                }
                ui.painter()
                    .galley(pos2(r.left() + 12.0, r.top() + PAD), g, fg);
            }
            if let Some(expanded) = toggle {
                let label = if expanded {
                    "Show fewer".to_owned()
                } else {
                    format!("Show all {} messages", host.info_bar.len())
                };
                let (r, _) = ui.allocate_exact_size(vec2(list.width(), LINK_H), Sense::hover());
                let g = ui
                    .painter()
                    .layout_no_wrap(label.clone(), font.clone(), link);
                let hit = Rect::from_min_size(
                    pos2(r.left() + 12.0, r.top() + 1.0),
                    vec2(g.size().x, LINK_H - 6.0),
                );
                let resp = ui
                    .interact(hit, Id::new("axentra-word.infobar.more"), Sense::click())
                    .on_hover_cursor(CursorIcon::PointingHand);
                ui.painter()
                    .galley(pos2(hit.left(), hit.center().y - g.size().y / 2.0), g, link);
                if resp.has_focus() {
                    ui.painter().rect_stroke(
                        hit.expand(2.0),
                        2.0,
                        Stroke::new(1.0, fg),
                        egui::StrokeKind::Outside,
                    );
                    crate::ui_kit::mark_focus_shown(ui.ctx(), resp.id);
                }
                resp.widget_info(|| {
                    egui::WidgetInfo::labeled(egui::WidgetType::Link, true, &label)
                });
                if resp.clicked() {
                    host.canvas.info_expanded = !expanded;
                }
            }
        });
    let close = Rect::from_center_size(
        pos2(bar.right() - 16.0, bar.top() + INFO_BAR_HEIGHT / 2.0),
        vec2(20.0, 20.0),
    );
    let p = ui.painter();
    let r = ui.interact(close, Id::new("axentra-word.infobar.close"), Sense::click());
    if r.hovered() || r.has_focus() {
        p.rect_filled(close, 3.0, border);
    }
    if r.has_focus() {
        p.rect_stroke(
            close.expand(1.0),
            3.0,
            Stroke::new(1.0, fg),
            egui::StrokeKind::Outside,
        );
        crate::ui_kit::mark_focus_shown(ui.ctx(), r.id);
    }
    let c = close.center();
    let s = Stroke::new(1.2, fg);
    p.line_segment([c + vec2(-4.0, -4.0), c + vec2(4.0, 4.0)], s);
    p.line_segment([c + vec2(4.0, -4.0), c + vec2(-4.0, 4.0)], s);
    if r.on_hover_text("Close").clicked() {
        host.canvas.info_dismissed = true;
    }
    height
}

/// Paint the visible pages and their overlays.
fn paint_pages(
    host: &mut EditorHost,
    ui: &mut egui::Ui,
    geo: &Geometry,
    layout: &Arc<LayoutDoc>,
    view: &ViewState,
    now: f64,
) {
    let ctx = ui.ctx().clone();
    let painter = ui.painter().with_clip_rect(geo.viewport);
    let px = geo.px;
    let hf_mode = matches!(host.editor.sel.focus.story, StoryId::HeaderFooter(_));
    // Header & Footer > Show Document Text unchecked: only the headers and footers show.
    let hide_body = hf_mode && !host.extras.show_document_text;
    let dark_page = host.cfg.dark_page && view.dark;
    let opts = PaintOptions {
        show_marks: host.show_marks,
        marks: host.cfg.marks,
        dim: if hide_body {
            DimMode::HideBody
        } else if hf_mode {
            DimMode::Body
        } else {
            DimMode::HeaderFooter
        },
        clip: geo.viewport,
        mark_color: mark_color(dark_page),
        dark_page,
    };
    // Selection rectangles, cached per (layout, revision, selection).
    let sel = host.editor.sel.clone();
    let rev = host.editor.revision();
    let lptr = Arc::as_ptr(layout) as usize;
    let sel_rects = match &host.canvas.sel_cache {
        Some((p, r, s, rects)) if *p == lptr && *r == rev && *s == sel => rects.clone(),
        _ => {
            let rects = Arc::new(if sel.is_caret() {
                Vec::new()
            } else {
                layout.selection_rects(&host.editor.doc, &sel)
            });
            host.canvas.sel_cache = Some((lptr, rev, sel.clone(), rects.clone()));
            rects
        }
    };
    // Find hits by paragraph.
    let mut hits: HitMap = HashMap::new();
    // The match Find Next selected is drawn in the find colour while Find and Replace or
    // the Navigation pane is open; after that it is an ordinary selection (Word).
    let current_hit = host
        .find
        .current
        .filter(|_| view.find_dialog || view.navigation_pane);
    if host.find.highlight || current_hit.is_some() {
        for (i, h) in host.find.hits.iter().enumerate() {
            let current = current_hit == Some(i);
            if host.find.highlight || current {
                hits.entry((h.story, &h.path)).or_default().push((
                    h.range.start,
                    h.range.end,
                    current,
                ));
            }
        }
    }
    let caret = layout.caret(&sel.focus, sel.affinity);
    // Table Layout > View Gridlines: dashed lines on the cell edges without a border.
    let gridlines = host.extras.show_gridlines.then(|| {
        let key = (lptr, rev);
        let cache = match &mut host.canvas.grid_cache {
            Some((p, r, map)) if (*p, *r) == key => map,
            slot => &mut slot.insert((lptr, rev, HashMap::new())).2,
        };
        let mut out = Vec::new();
        for (pi, page) in layout.pages.iter().enumerate() {
            let visible = geo
                .pages
                .get(pi)
                .is_some_and(|r| r.intersects(geo.viewport.expand(8.0)));
            if visible && !page.cells.is_empty() {
                let segs = cache
                    .entry(pi)
                    .or_insert_with(|| Arc::new(table_gridlines(page, &host.editor.doc)));
                out.push((pi, segs.clone()));
            }
        }
        out
    });
    let picture = super::state::selected_picture(&host.editor.doc, &host.editor);
    let even_odd = host.editor.doc.settings.even_and_odd_headers;
    let sections = host.editor.doc.sections().len();
    let images = host.editor.doc.images.clone();
    let Some(renderer) = host.renderer.as_mut() else {
        return;
    };
    if host.canvas.sections_rev != Some(rev) {
        renderer.set_document_sections(&host.editor.doc);
        host.canvas.sections_rev = Some(rev);
    }
    for (pi, page) in layout.pages.iter().enumerate() {
        let Some(&rect) = geo.pages.get(pi) else {
            break;
        };
        if !rect.intersects(geo.viewport.expand(8.0)) {
            continue;
        }
        let origin = rect.min;
        renderer.paint_page_background(&painter, rect, dark_page);
        if view.show_crop_marks {
            paint_crop_marks(&painter, page, origin, px, view.colors.crop_marks, &ctx);
        }
        let mine: Vec<LRect> = sel_rects
            .iter()
            .filter(|(p, _)| *p == pi)
            .map(|(_, r)| *r)
            .collect();
        // A selected picture shows its frame and handles, not a highlight.
        if !mine.is_empty() && picture.is_none() {
            renderer.paint_selection(&painter, &mine, origin, px);
        }
        if !hits.is_empty() {
            for line in &page.lines {
                if hide_body && !matches!(line.story, StoryId::HeaderFooter(_)) {
                    continue;
                }
                let Some(list) = hits.get(&(line.story, &line.path)) else {
                    continue;
                };
                for &(s, e, current) in list {
                    let (a, b) = (s.max(line.start), e.min(line.end));
                    if b <= a {
                        continue;
                    }
                    let r = LRect::new(
                        x_at(line, a),
                        line.text_top,
                        (x_at(line, b) - x_at(line, a)).max(1.0),
                        line.text_height.max(1.0),
                    );
                    renderer.paint_find_highlight(&painter, r, current, origin, px);
                }
            }
        }
        renderer.paint_page(&ctx, &painter, page, &images, origin, px, &opts);
        if let Some((_, segs)) = gridlines
            .as_ref()
            .and_then(|g| g.iter().find(|(p, _)| *p == pi))
        {
            paint_gridlines(
                &painter, segs, origin, px, &ctx, dark_page, hf_mode, hide_body,
            );
        }
        // Spelling squiggles.
        for line in &page.lines {
            if hide_body && !matches!(line.story, StoryId::HeaderFooter(_)) {
                continue;
            }
            let flags = host
                .proof
                .flags_for(&host.editor.doc, line.story, &line.path);
            if flags.is_empty() {
                continue;
            }
            for f in flags {
                let (a, b) = (f.range.start.max(line.start), f.range.end.min(line.end));
                if b <= a {
                    continue;
                }
                let (x0, x1) = (x_at(line, a), x_at(line, b));
                if x1 > x0 {
                    renderer.paint_squiggle(&painter, x0, x1, line.baseline, origin, px);
                }
            }
        }
        if hf_mode {
            let first = pi == 0
                || layout
                    .pages
                    .get(pi - 1)
                    .is_some_and(|q| q.section != page.section);
            let sec = host.editor.doc.sections();
            let title = sec.get(page.section).is_some_and(|(_, s)| s.title_page);
            let kind = super::state::hf_kind_for_page(title, even_odd, first, page.number);
            for footer in [false, true] {
                let label = super::state::hf_label(kind, footer, even_odd, page.section, sections);
                renderer.paint_header_footer_frame(&painter, page, origin, px, footer, &label);
            }
        }
        // Picture selection frame and handles.
        if let Some((pos, _)) = &picture
            && let Some(obj) = page
                .objects
                .iter()
                .find(|o| o.story == pos.story && o.path == pos.path && o.offset == pos.offset)
        {
            let mut r = obj.rect;
            if let Some(d) = &host.canvas.image_drag
                && d.page == pi
            {
                r = d.preview;
            }
            if let Some(sr) = geo.rect_to_screen(pi, &r) {
                paint_picture_handles(&painter, sr, view.colors.accent);
            }
        }
    }
    // Caret (only for a collapsed selection) and IME pre-edit text.
    let focused = ctx.memory(|m| m.has_focus(host.canvas.focus_id));
    if let Some(c) = caret
        && sel.is_caret()
        && let Some(rect) = geo.pages.get(c.page)
    {
        let blink = view.caret;
        let idle = (now - host.canvas.last_input) as f32;
        let visible = !blink.enabled
            || idle > blink.timeout.as_secs_f32()
            || (idle % blink.period.as_secs_f32().max(0.2))
                < blink.period.as_secs_f32().max(0.2) / 2.0;
        if let Some(pre) = host.canvas.preedit.clone().filter(|p| !p.is_empty()) {
            paint_preedit(&painter, &c, rect.min, px, &pre, view);
        } else if focused && visible && host.canvas.drag.as_ref().is_none_or(|d| !d.moved) {
            // A light caret on a dark page.
            let color = if dark_page {
                Color32::WHITE
            } else {
                view.colors.caret
            };
            renderer.paint_caret(&painter, &c, rect.min, px, color);
        }
        if focused && blink.enabled && idle <= blink.timeout.as_secs_f32() {
            let period = blink.period.as_secs_f32().max(0.2);
            let to_flip = period / 2.0 - (idle % (period / 2.0));
            ctx.request_repaint_after(Duration::from_secs_f32(to_flip.max(0.01)));
        }
    }
    // Dragging an indent marker: a dotted guide across the visible pages.
    if let Some(d) = host.canvas.ruler_drag
        && let Some(r) = geo.pages.get(d.page)
    {
        let stroke = Stroke::new(1.0, Color32::from_gray(0x60));
        let horizontal = matches!(d.handle, RulerHandle::MarginTop | RulerHandle::MarginBottom);
        if horizontal {
            let y = r.min.y + d.pos_pt * px;
            painter.add(egui::Shape::dashed_line(
                &[pos2(geo.viewport.left(), y), pos2(geo.viewport.right(), y)],
                stroke,
                2.0,
                2.0,
            ));
        } else {
            let x = r.min.x + d.pos_pt * px;
            painter.add(egui::Shape::dashed_line(
                &[pos2(x, geo.viewport.top()), pos2(x, geo.viewport.bottom())],
                stroke,
                2.0,
                2.0,
            ));
        }
    }
    // Files dragged over the window.
    if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
        painter.rect_stroke(
            geo.viewport.shrink(3.0),
            4.0,
            Stroke::new(2.0, view.colors.accent),
            StrokeKind::Inside,
        );
    }
}

/// A piece of a table gridline (page points): along x from `a` to `b` at y = `pos` when
/// `horizontal`, else along y at x = `pos`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridSeg {
    pub horizontal: bool,
    pub pos: f32,
    pub a: f32,
    pub b: f32,
    /// The table is in a header or footer.
    pub header_footer: bool,
}

/// How far from a cell edge a border stroke may lie and still be that edge's border
/// (half a 12 pt double border's outer stroke plus its width).
const MAX_GRID_TOL: f32 = 18.25;

/// Word's View Gridlines: the cell edges of the tables on `page` that have no border,
/// without the edges between vertically merged cells. Edges shared by two cells come out
/// once. Screen only: the page renderer, PDF export and printing never see them.
pub fn table_gridlines(page: &aw_layout::Page, doc: &aw_model::Document) -> Vec<GridSeg> {
    use aw_layout::Item;
    if page.cells.is_empty() {
        return Vec::new();
    }
    let mut edges = Vec::new();
    // Stretches that get no gridline: borders, and the tops of merged-down cells.
    let mut cover: Vec<(bool, f32, f32, f32, f32)> = Vec::new();
    for c in &page.cells {
        let r = c.rect;
        if !(r.w > 0.0 && r.h > 0.0 && r.x.is_finite() && r.y.is_finite()) {
            continue;
        }
        let header_footer = matches!(c.story, StoryId::HeaderFooter(_));
        let seg = |horizontal, pos, a, b| GridSeg {
            horizontal,
            pos,
            a,
            b,
            header_footer,
        };
        edges.push(seg(true, r.y, r.x, r.right()));
        edges.push(seg(true, r.bottom(), r.x, r.right()));
        edges.push(seg(false, r.x, r.y, r.bottom()));
        edges.push(seg(false, r.right(), r.y, r.bottom()));
        let merged_down = c.row > 0
            && doc
                .story(c.story)
                .and_then(|s| s.block(&c.table))
                .and_then(aw_model::Block::as_table)
                .and_then(|t| t.rows.get(c.row)?.cells.get(c.cell))
                .is_some_and(|cell| cell.props.v_merge == Some(aw_model::VMerge::Continue));
        if merged_down {
            cover.push((true, r.y, 0.25, r.x, r.right()));
        }
    }
    // Cell borders: lines that run the full length of a cell edge (an underline in a
    // cell never does). Double borders are two strokes either side of the edge.
    // Edges and borders are looked up by position (1 pt buckets): big tables stay cheap.
    let same = |x: f32, y: f32| (x - y).abs() < 0.05;
    let bucket = |v: f32| v.round() as i64;
    let mut by_pos: HashMap<(bool, i64), Vec<usize>> = HashMap::new();
    for (i, e) in edges.iter().enumerate() {
        by_pos
            .entry((e.horizontal, bucket(e.pos)))
            .or_default()
            .push(i);
    }
    for item in &page.items {
        let Item::Line {
            x0,
            y0,
            x1,
            y1,
            width,
            ..
        } = item
        else {
            continue;
        };
        let horizontal = same(*y0, *y1);
        if horizontal == same(*x0, *x1) {
            continue;
        }
        let (pos, a, b) = if horizontal {
            (*y0, x0.min(*x1), x0.max(*x1))
        } else {
            (*x0, y0.min(*y1), y0.max(*y1))
        };
        let tol = (1.5 * width.max(0.0) + 0.25).min(MAX_GRID_TOL);
        let on_edge = (bucket(pos - tol)..=bucket(pos + tol))
            .filter_map(|k| by_pos.get(&(horizontal, k)))
            .flatten()
            .any(|&i| {
                let e = &edges[i];
                (e.pos - pos).abs() <= tol && same(e.a, a) && same(e.b, b)
            });
        if on_edge {
            cover.push((horizontal, pos, tol, a, b));
        }
    }
    let mut covers: HashMap<(bool, i64), Vec<usize>> = HashMap::new();
    for (i, c) in cover.iter().enumerate() {
        covers.entry((c.0, bucket(c.1))).or_default().push(i);
    }
    // What is left of each edge, merged per line so shared edges are drawn once.
    let mut lines: Vec<(GridSeg, Vec<(f32, f32)>)> = Vec::new();
    for e in edges {
        let mut pieces = vec![(e.a, e.b)];
        let near = (bucket(e.pos - MAX_GRID_TOL - 1.0)..=bucket(e.pos + MAX_GRID_TOL + 1.0))
            .filter_map(|k| covers.get(&(e.horizontal, k)))
            .flatten();
        for &i in near {
            let (_, pos, tol, a, b) = cover[i];
            if (pos - e.pos).abs() > tol {
                continue;
            }
            pieces = pieces
                .into_iter()
                .flat_map(|(s, t)| {
                    if b <= s || a >= t {
                        return vec![(s, t)];
                    }
                    let mut out = Vec::new();
                    if a > s {
                        out.push((s, a));
                    }
                    if b < t {
                        out.push((b, t));
                    }
                    out
                })
                .collect();
        }
        pieces.retain(|(s, t)| t - s > 0.5);
        if pieces.is_empty() {
            continue;
        }
        match lines.iter_mut().find(|(l, _)| {
            l.horizontal == e.horizontal
                && l.header_footer == e.header_footer
                && (l.pos - e.pos).abs() < 0.05
        }) {
            Some((_, list)) => list.extend(pieces),
            None => lines.push((e, pieces)),
        }
    }
    let mut out = Vec::new();
    for (line, mut pieces) in lines {
        pieces.sort_by(|x, y| x.0.total_cmp(&y.0));
        let mut cur: Option<(f32, f32)> = None;
        for (s, t) in pieces {
            cur = match cur {
                Some((cs, ct)) if s <= ct + 0.05 => Some((cs, ct.max(t))),
                Some((cs, ct)) => {
                    out.push(GridSeg {
                        a: cs,
                        b: ct,
                        ..line
                    });
                    Some((s, t))
                }
                None => Some((s, t)),
            };
        }
        if let Some((a, b)) = cur {
            out.push(GridSeg { a, b, ..line });
        }
    }
    out
}

/// Word's light-blue dashed table gridlines, one device pixel wide at any zoom.
#[allow(clippy::too_many_arguments)]
fn paint_gridlines(
    painter: &egui::Painter,
    segs: &[GridSeg],
    origin: Pos2,
    px: f32,
    ctx: &egui::Context,
    dark_page: bool,
    hf_mode: bool,
    hide_body: bool,
) {
    let ppp = ctx.pixels_per_point().max(0.5);
    let base = if dark_page {
        Color32::from_rgb(0x5E, 0x82, 0xB8)
    } else {
        Color32::from_rgb(0x8F, 0xB4, 0xE6)
    };
    let snap = |v: f32| (v * ppp).round() / ppp + 0.5 / ppp;
    for s in segs {
        if hide_body && !s.header_footer {
            continue;
        }
        // The story that is not being edited is dimmed, like its text.
        let color = if s.header_footer != hf_mode {
            base.gamma_multiply(0.5)
        } else {
            base
        };
        let stroke = Stroke::new(1.0 / ppp, color);
        let (p0, p1) = if s.horizontal {
            let y = snap(origin.y + s.pos * px);
            (pos2(origin.x + s.a * px, y), pos2(origin.x + s.b * px, y))
        } else {
            let x = snap(origin.x + s.pos * px);
            (pos2(x, origin.y + s.a * px), pos2(x, origin.y + s.b * px))
        };
        painter.extend(egui::Shape::dashed_line(&[p0, p1], stroke, 3.0, 2.0));
    }
}

fn paint_crop_marks(
    painter: &egui::Painter,
    page: &aw_layout::Page,
    origin: Pos2,
    px: f32,
    color: Color32,
    ctx: &egui::Context,
) {
    let ppp = ctx.pixels_per_point();
    let b = page.body;
    if b.w <= 0.0 || b.h <= 0.0 {
        return;
    }
    let len = (18.0 * px * 0.75).clamp(6.0, 40.0);
    let stroke = Stroke::new(1.0 / ppp.max(1.0), color);
    let snap = |p: Pos2| {
        pos2(
            (p.x * ppp).round() / ppp + 0.5 / ppp,
            (p.y * ppp).round() / ppp + 0.5 / ppp,
        )
    };
    let corner = |x: f32, y: f32| pos2(origin.x + x * px, origin.y + y * px);
    for (c, dx, dy) in [
        (corner(b.x, b.y), -1.0, -1.0),
        (corner(b.right(), b.y), 1.0, -1.0),
        (corner(b.x, b.bottom()), -1.0, 1.0),
        (corner(b.right(), b.bottom()), 1.0, 1.0),
    ] {
        let c = snap(c);
        painter.line_segment([c, c + vec2(dx * len, 0.0)], stroke);
        painter.line_segment([c, c + vec2(0.0, dy * len)], stroke);
    }
}

/// The 8 handles Word draws around a selected picture.
pub fn picture_handle_rects(r: Rect) -> [Rect; 8] {
    let s = vec2(8.0, 8.0);
    let c = |p: Pos2| Rect::from_center_size(p, s);
    [
        c(r.left_top()),
        c(r.center_top()),
        c(r.right_top()),
        c(r.right_center()),
        c(r.right_bottom()),
        c(r.center_bottom()),
        c(r.left_bottom()),
        c(r.left_center()),
    ]
}

fn paint_picture_handles(painter: &egui::Painter, r: Rect, accent: Color32) {
    painter.rect_stroke(
        r,
        0.0,
        Stroke::new(1.0, Color32::from_gray(0x80)),
        StrokeKind::Outside,
    );
    for h in picture_handle_rects(r) {
        painter.circle(h.center(), 4.0, Color32::WHITE, Stroke::new(1.0, accent));
    }
}

fn paint_preedit(
    painter: &egui::Painter,
    c: &CaretGeom,
    origin: Pos2,
    px: f32,
    text: &str,
    view: &ViewState,
) {
    let h = (c.height * px).max(8.0);
    let font = FontId::proportional((h * 0.78).clamp(6.0, 200.0));
    let pos = pos2(origin.x + c.x * px, origin.y + c.top * px);
    // Pre-edit text sits on the (white) page.
    let ink = Color32::BLACK;
    let galley = painter.layout_no_wrap(text.to_owned(), font, ink);
    let r = Rect::from_min_size(pos, vec2(galley.size().x, h));
    painter.rect_filled(
        r,
        0.0,
        Color32::from_rgba_unmultiplied(0xC6, 0xDB, 0xF4, 0x80),
    );
    painter.galley(
        pos2(pos.x, pos.y + (h - galley.size().y) / 2.0),
        galley,
        ink,
    );
    painter.hline(r.x_range(), r.bottom() - 1.0, Stroke::new(1.0, ink));
    painter.vline(r.right(), r.y_range(), Stroke::new(1.0, view.colors.caret));
}

/// IME candidate window position: every focused frame, at the caret.
fn ime_output(host: &EditorHost, ctx: &egui::Context) {
    if !ctx.memory(|m| m.has_focus(host.canvas.focus_id)) {
        return;
    }
    let layout = host.layout.current();
    let sel = &host.editor.sel;
    let Some(c) = layout.caret(&sel.focus, sel.affinity) else {
        return;
    };
    let g = &host.canvas.geometry;
    let Some(p) = g.to_screen(c.page, c.x, c.top) else {
        return;
    };
    let rect = Rect::from_min_size(p, vec2(1.0, (c.height * g.px).max(4.0)));
    ctx.output_mut(|o| {
        o.ime = Some(egui::output::IMEOutput {
            purpose: egui::IMEPurpose::Normal,
            rect,
            cursor_rect: rect,
            should_interrupt_composition: false,
        })
    });
}

/// Width of the docked Document Recovery pane.
pub const RECOVERY_WIDTH: f32 = 300.0;

// ---------------------------------------------------------------------------------------
// Rulers
// ---------------------------------------------------------------------------------------

/// Points between ruler ticks and between numbers for a unit.
pub fn ruler_steps(units: MeasurementUnit) -> (f32, u32) {
    match units {
        MeasurementUnit::Centimeters | MeasurementUnit::Millimeters => (72.0 / 2.54 / 4.0, 4),
        MeasurementUnit::Points => (12.0, 6),
        MeasurementUnit::Picas => (12.0, 6),
        _ => (9.0, 8),
    }
}

/// Snap a ruler drag to 1/16" (Word's grid), or not at all with Alt held.
pub fn snap_ruler(pt: f32, alt: bool) -> f32 {
    if alt { pt } else { (pt / 4.5).round() * 4.5 }
}

fn paint_rulers(
    host: &mut EditorHost,
    ui: &mut egui::Ui,
    area: Rect,
    scroll: Rect,
    view: &ViewState,
) {
    let layout = host.layout.current().clone();
    let geo = host.canvas.geometry.clone();
    let px = geo.px;
    let sel = host.editor.sel.clone();
    let caret = layout.caret(&sel.focus, sel.affinity);
    let pi = caret.map_or_else(
        || geo.to_page(geo.viewport.center()).map_or(0, |p| p.0),
        |c| c.page,
    );
    let (Some(page), Some(page_rect)) = (layout.pages.get(pi), geo.pages.get(pi).copied()) else {
        return;
    };
    let dark = view.dark;
    let bar = if dark {
        Color32::from_gray(0x2A)
    } else {
        Color32::from_gray(0xF0)
    };
    let margin_fill = if dark {
        Color32::from_gray(0x55)
    } else {
        Color32::from_gray(0xC6)
    };
    let text_fill = if dark {
        Color32::from_gray(0xE8)
    } else {
        Color32::WHITE
    };
    let ink = Color32::from_gray(0x50);
    let marker = if dark {
        Color32::from_gray(0xD0)
    } else {
        Color32::from_gray(0x60)
    };
    let painter = ui.painter().clone();
    let h = Rect::from_min_max(
        pos2(scroll.left(), area.top()),
        pos2(area.right(), scroll.top()),
    );
    let v = Rect::from_min_max(
        pos2(area.left(), scroll.top()),
        pos2(scroll.left(), area.bottom()),
    );
    painter.rect_filled(h, 0.0, bar);
    painter.rect_filled(v, 0.0, bar);
    painter.rect_filled(
        Rect::from_min_max(area.min, pos2(scroll.left(), scroll.top())),
        0.0,
        bar,
    );
    // The text column: the caret's cell inside tables, else the page body.
    let line = caret.and_then(|c| layout.pages.get(c.page)?.lines.get(c.line.line as usize));
    let column = line.and_then(|l| l.cell).unwrap_or(page.body);
    let col_left = page_rect.min.x + column.x * px;
    let col_right = page_rect.min.x + column.right() * px;
    let track = Rect::from_min_max(
        pos2(page_rect.left(), h.top() + 4.0),
        pos2(page_rect.right(), h.bottom() - 4.0),
    )
    .intersect(h);
    painter.rect_filled(track, 0.0, margin_fill);
    let text = Rect::from_min_max(pos2(col_left, track.top()), pos2(col_right, track.bottom()))
        .intersect(track);
    painter.rect_filled(text, 0.0, text_fill);
    let (step, per_label) = ruler_steps(view.units);
    let hp = painter.with_clip_rect(h);
    let font = FontId::proportional(9.0);
    let unit = step * px;
    if unit > 0.5 {
        let mut i: i32 = -(((col_left - page_rect.left()) / unit).floor() as i32);
        let max_i = ((page_rect.right() - col_left) / unit).ceil() as i32;
        while i <= max_i && i < 20_000 {
            let x = col_left + i as f32 * unit;
            let n = per_label as i32;
            if i % n == 0 && i != 0 {
                hp.text(
                    pos2(x, track.center().y),
                    Align2::CENTER_CENTER,
                    (i.abs() / n).to_string(),
                    font.clone(),
                    ink,
                );
            } else if i % (n / 2).max(1) == 0 && i != 0 {
                hp.vline(
                    x,
                    (track.center().y - 3.0)..=(track.center().y + 3.0),
                    Stroke::new(1.0, ink),
                );
            } else if i != 0 {
                hp.vline(
                    x,
                    (track.center().y - 1.0)..=(track.center().y + 1.0),
                    Stroke::new(1.0, ink),
                );
            }
            i += 1;
        }
    }
    // Tab stops of the caret paragraph.
    if let Some(p) = host.editor.doc.paragraph(sel.focus.story, &sel.focus.path) {
        let ts = super::state::table_style_at(&host.editor.doc, sel.focus.story, &sel.focus.path);
        let r = host.editor.doc.resolve_para(&p.props, ts.as_deref());
        let mut last = 0.0f32;
        for t in &r.tabs {
            let x = col_left + aw_model::twips_to_pt(t.pos) * px;
            last = last.max(aw_model::twips_to_pt(t.pos));
            if x < col_left || x > col_right {
                continue;
            }
            let y = track.bottom() - 2.0;
            let s = Stroke::new(1.5, ink);
            match t.kind {
                aw_model::TabKind::Center => {
                    hp.vline(x, (y - 5.0)..=y, s);
                    hp.hline((x - 3.0)..=(x + 3.0), y, s);
                }
                aw_model::TabKind::Right => {
                    hp.vline(x, (y - 5.0)..=y, s);
                    hp.hline((x - 4.0)..=x, y, s);
                }
                aw_model::TabKind::Decimal => {
                    hp.vline(x, (y - 5.0)..=y, s);
                    hp.hline((x - 3.0)..=(x + 3.0), y, s);
                    hp.circle_filled(pos2(x + 2.5, y - 3.0), 1.0, ink);
                }
                aw_model::TabKind::Bar => {
                    hp.vline(x, (y - 6.0)..=y, s);
                }
                _ => {
                    hp.vline(x, (y - 5.0)..=y, s);
                    hp.hline(x..=(x + 4.0), y, s);
                }
            }
        }
        // Default stops after the last custom one: small grey ticks below the ruler.
        let dts = aw_model::twips_to_pt(host.editor.doc.default_tab_stop()).max(9.0);
        let mut t = ((last / dts).floor() + 1.0) * dts;
        while col_left + t * px < col_right && t < 2000.0 {
            let x = col_left + t * px;
            hp.vline(
                x,
                (h.bottom() - 3.0)..=(h.bottom() - 1.0),
                Stroke::new(1.0, Color32::from_gray(0x90)),
            );
            t += dts;
        }
    }
    // Indent markers.
    let para = host.ribbon.paragraph.clone();
    let drag = host.canvas.ruler_drag;
    let pos_of = |handle: RulerHandle, default: f32| -> f32 {
        match drag {
            Some(d) if d.handle == handle => page_rect.min.x + d.pos_pt * px,
            _ => default,
        }
    };
    let first_x = pos_of(
        RulerHandle::FirstLine,
        col_left + (para.indent_left + para.first_line) * px,
    );
    let left_x = pos_of(
        RulerHandle::Left,
        pos_of(RulerHandle::Hanging, col_left + para.indent_left * px),
    );
    let right_x = pos_of(RulerHandle::Right, col_right - para.indent_right * px);
    let tri = |x: f32, y: f32, down: bool| {
        let d = if down { 5.0 } else { -5.0 };
        hp.add(egui::Shape::convex_polygon(
            vec![pos2(x - 4.5, y), pos2(x + 4.5, y), pos2(x, y + d)],
            marker,
            Stroke::new(1.0, bar),
        ));
    };
    tri(first_x, track.top() - 0.5, true);
    tri(left_x, track.bottom() - 4.0, false);
    hp.rect_filled(
        Rect::from_min_max(
            pos2(left_x - 4.5, track.bottom() - 3.5),
            pos2(left_x + 4.5, track.bottom() + 1.0),
        ),
        0.0,
        marker,
    );
    tri(right_x, track.bottom() - 4.0, false);
    // Interaction: markers first (they sit on top of the margin boundaries).
    // Margin boundaries first: egui gives a drag to the widget added last, so the indent
    // markers (added after) win where they overlap a margin boundary.
    let handles = [
        (
            RulerHandle::MarginLeft,
            Rect::from_center_size(pos2(col_left, track.center().y), vec2(6.0, track.height())),
        ),
        (
            RulerHandle::MarginRight,
            Rect::from_center_size(pos2(col_right, track.center().y), vec2(6.0, track.height())),
        ),
        (
            RulerHandle::FirstLine,
            Rect::from_center_size(pos2(first_x, track.top() + 2.0), vec2(10.0, 7.0)),
        ),
        (
            RulerHandle::Hanging,
            Rect::from_center_size(pos2(left_x, track.bottom() - 6.0), vec2(10.0, 6.0)),
        ),
        (
            RulerHandle::Left,
            Rect::from_center_size(pos2(left_x, track.bottom() - 1.0), vec2(10.0, 5.0)),
        ),
        (
            RulerHandle::Right,
            Rect::from_center_size(pos2(right_x, track.bottom() - 4.0), vec2(10.0, 8.0)),
        ),
    ];
    let alt = ui.input(|i| i.modifiers.alt);
    // While only viewing, the markers show the indents and margins but do not move.
    // Pointer handles: never Tab stops (they would take the keyboard with no ring).
    let sense = if host.extras.read_only {
        Sense::hover()
    } else {
        Sense::DRAG
    };
    let mut any_dragging = false;
    for (handle, r) in handles {
        let id = Id::new(("axentra-word.ruler", handle as u8));
        let resp = ui.interact(r, id, sense);
        let resp = match handle {
            RulerHandle::MarginLeft | RulerHandle::MarginRight if host.extras.read_only => resp,
            RulerHandle::MarginLeft | RulerHandle::MarginRight => {
                resp.on_hover_cursor(CursorIcon::ResizeHorizontal)
            }
            _ => resp.on_hover_text(match handle {
                RulerHandle::FirstLine => "First Line Indent",
                RulerHandle::Hanging => "Hanging Indent",
                RulerHandle::Left => "Left Indent",
                _ => "Right Indent",
            }),
        };
        if resp.dragged() || resp.drag_stopped() {
            if let Some(p) = resp.interact_pointer_pos() {
                let pt = snap_ruler((p.x - page_rect.min.x) / px, alt).clamp(0.0, page.width);
                host.canvas.ruler_drag = Some(RulerDrag {
                    handle,
                    page: pi,
                    pos_pt: pt,
                });
            }
            any_dragging = true;
        }
        if resp.drag_stopped()
            && let Some(d) = host.canvas.ruler_drag.take()
        {
            apply_ruler_drag(host, d, column.x, column.right(), page);
            any_dragging = false;
        }
    }
    // Vertical ruler (top/bottom margins of the page).
    let vtrack = Rect::from_min_max(
        pos2(v.left() + 4.0, page_rect.top()),
        pos2(v.right() - 4.0, page_rect.bottom()),
    )
    .intersect(v);
    painter.rect_filled(vtrack, 0.0, margin_fill);
    let top_y = page_rect.min.y + page.body.y * px;
    let bottom_y = page_rect.min.y + page.body.bottom() * px;
    let top_y = pos_of(RulerHandle::MarginTop, top_y);
    let bottom_y = pos_of(RulerHandle::MarginBottom, bottom_y);
    let vtext = Rect::from_min_max(pos2(vtrack.left(), top_y), pos2(vtrack.right(), bottom_y))
        .intersect(vtrack);
    painter.rect_filled(vtext, 0.0, text_fill);
    let vp = painter.with_clip_rect(v);
    if unit > 0.5 {
        let mut j: i32 = -(((top_y - page_rect.top()) / unit).floor() as i32);
        let max_j = ((page_rect.bottom() - top_y) / unit).ceil() as i32;
        while j <= max_j && j < 20_000 {
            let y = top_y + j as f32 * unit;
            let n = per_label as i32;
            if y > v.bottom() + unit {
                break;
            }
            if j % n == 0 && j != 0 {
                vp.text(
                    pos2(vtrack.center().x, y),
                    Align2::CENTER_CENTER,
                    (j.abs() / n).to_string(),
                    font.clone(),
                    ink,
                );
            } else if j % (n / 2).max(1) == 0 && j != 0 {
                vp.hline(
                    (vtrack.center().x - 3.0)..=(vtrack.center().x + 3.0),
                    y,
                    Stroke::new(1.0, ink),
                );
            } else if j != 0 {
                vp.hline(
                    (vtrack.center().x - 1.0)..=(vtrack.center().x + 1.0),
                    y,
                    Stroke::new(1.0, ink),
                );
            }
            j += 1;
        }
    }
    for (handle, y) in [
        (RulerHandle::MarginTop, top_y),
        (RulerHandle::MarginBottom, bottom_y),
    ] {
        let r = Rect::from_center_size(pos2(vtrack.center().x, y), vec2(vtrack.width(), 6.0));
        if !r.intersects(v) {
            continue;
        }
        let id = Id::new(("axentra-word.vruler", handle as u8));
        let resp = ui.interact(r, id, sense);
        let resp = if host.extras.read_only {
            resp
        } else {
            resp.on_hover_cursor(CursorIcon::ResizeVertical)
        };
        if (resp.dragged() || resp.drag_stopped())
            && let Some(p) = resp.interact_pointer_pos()
        {
            let pt = snap_ruler((p.y - page_rect.min.y) / px, alt).clamp(0.0, page.height);
            host.canvas.ruler_drag = Some(RulerDrag {
                handle,
                page: pi,
                pos_pt: pt,
            });
            any_dragging = true;
        }
        if resp.drag_stopped()
            && let Some(d) = host.canvas.ruler_drag.take()
        {
            apply_ruler_drag(host, d, column.x, column.right(), page);
            any_dragging = false;
        }
    }
    if !any_dragging && !ui.input(|i| i.pointer.any_down()) {
        host.canvas.ruler_drag = None;
    }
}

/// Apply a finished ruler drag (indents in points relative to the column).
fn apply_ruler_drag(
    host: &mut EditorHost,
    d: RulerDrag,
    col_left: f32,
    col_right: f32,
    page: &aw_layout::Page,
) {
    if host.extras.read_only {
        // Viewing: nothing may change the document (the markers do not take drags then;
        // this guards a drag that was under way when the mode changed).
        return;
    }
    let para = host.ribbon.paragraph.clone();
    let tw = aw_model::pt_to_twips;
    let rel = d.pos_pt - col_left;
    let ed = &mut host.editor;
    match d.handle {
        RulerHandle::FirstLine => {
            let first = rel - para.indent_left;
            ed.apply_para_props(&|p| {
                if first >= 0.0 {
                    p.ind_first_line = Some(tw(first));
                    p.ind_hanging = None;
                } else {
                    p.ind_hanging = Some(tw(-first));
                    p.ind_first_line = None;
                }
            });
        }
        RulerHandle::Hanging => {
            // The first line stays where it is; the other lines move.
            let first_abs = para.indent_left + para.first_line;
            let left = rel;
            let first = first_abs - left;
            ed.apply_para_props(&|p| {
                p.ind_left = Some(tw(left));
                if first >= 0.0 {
                    p.ind_first_line = Some(tw(first));
                    p.ind_hanging = None;
                } else {
                    p.ind_hanging = Some(tw(-first));
                    p.ind_first_line = None;
                }
            });
        }
        RulerHandle::Left => {
            let left = rel;
            ed.apply_para_props(&|p| p.ind_left = Some(tw(left)));
        }
        RulerHandle::Right => {
            let right = col_right - d.pos_pt;
            ed.apply_para_props(&|p| p.ind_right = Some(tw(right)));
        }
        RulerHandle::MarginLeft => {
            let m = tw(d.pos_pt.clamp(0.0, page.width - 36.0));
            ed.apply_section_props(&|s| s.margin_left = m);
        }
        RulerHandle::MarginRight => {
            let m = tw((page.width - d.pos_pt).clamp(0.0, page.width - 36.0));
            ed.apply_section_props(&|s| s.margin_right = m);
        }
        RulerHandle::MarginTop => {
            let m = tw(d.pos_pt.clamp(0.0, page.height - 36.0));
            ed.apply_section_props(&|s| s.margin_top = m);
        }
        RulerHandle::MarginBottom => {
            let m = tw((page.height - d.pos_pt).clamp(0.0, page.height - 36.0));
            ed.apply_section_props(&|s| s.margin_bottom = m);
        }
    }
    host.refresh();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewing_mode_rulers_change_nothing() {
        use crate::command::{AppCommand, EditingMode};
        use crate::host::DocumentHost;
        let fonts = Arc::new(aw_text::FontSystem::new());
        let dir = crate::test_support::temp_dir("ruler-ro");
        let mut host = EditorHost::with_fonts(super::super::HostConfig::headless(dir), fonts);
        input::type_text(&mut host, "A paragraph at the margin.");
        host.refresh();
        let page = host.layout.current().pages[0].clone();
        let col = page.body;
        let drag = |handle| RulerDrag {
            handle,
            page: 0,
            pos_pt: col.x + 108.0,
        };
        let indent = |h: &EditorHost| {
            h.editor
                .doc
                .body
                .paragraph(&BlockPath::top(0))
                .unwrap()
                .props
                .ind_left
        };
        let margin = |h: &EditorHost| h.editor.doc.sections()[0].1.margin_left;
        let before = (indent(&host), margin(&host));
        host.apply(&AppCommand::SetEditingMode(EditingMode::Viewing));
        let rev = host.editor.revision();
        apply_ruler_drag(
            &mut host,
            drag(RulerHandle::Left),
            col.x,
            col.right(),
            &page,
        );
        apply_ruler_drag(
            &mut host,
            drag(RulerHandle::MarginLeft),
            col.x,
            col.right(),
            &page,
        );
        assert_eq!((indent(&host), margin(&host)), before);
        assert_eq!(host.editor.revision(), rev);
        // Editing again: the same drag re-indents the paragraph 1.5".
        host.apply(&AppCommand::SetEditingMode(EditingMode::Editing));
        apply_ruler_drag(
            &mut host,
            drag(RulerHandle::Left),
            col.x,
            col.right(),
            &page,
        );
        assert_eq!(indent(&host), Some(2160));
    }

    #[test]
    fn double_borders_hide_gridlines_but_underlines_do_not() {
        use aw_layout::{CellBox, Item, LineStyle, Page};
        let fonts = Arc::new(aw_text::FontSystem::new());
        let dir = crate::test_support::temp_dir("gridlines-synthetic");
        let host = EditorHost::with_fonts(super::super::HostConfig::headless(dir), fonts);
        let cell = |row, y| CellBox {
            story: StoryId::Body,
            table: BlockPath::top(0),
            row,
            cell: 0,
            rect: LRect::new(100.0, y, 100.0, 20.0),
        };
        let line = |x0, y0, x1, y1, width| Item::Line {
            x0,
            y0,
            x1,
            y1,
            width,
            color: 0,
            style: LineStyle::Solid,
        };
        let page = Page {
            index: 0,
            width: 612.0,
            height: 792.0,
            section: 0,
            number: 1,
            number_text: "1".into(),
            body: LRect::new(72.0, 72.0, 468.0, 648.0),
            header: LRect::new(0.0, 0.0, 612.0, 72.0),
            footer: LRect::new(0.0, 720.0, 612.0, 72.0),
            items: vec![
                // A double top border: two strokes either side of y = 100.
                line(100.0, 99.25, 200.0, 99.25, 0.75),
                line(100.0, 100.75, 200.0, 100.75, 0.75),
                // An underline just above the shared edge: not a border.
                line(105.0, 119.5, 150.0, 119.5, 0.75),
            ],
            lines: Vec::new(),
            objects: Vec::new(),
            cells: vec![cell(0, 100.0), cell(1, 120.0)],
        };
        let segs = table_gridlines(&page, &host.editor.doc);
        let mut h: Vec<(f32, f32, f32)> = segs
            .iter()
            .filter(|s| s.horizontal)
            .map(|s| (s.pos, s.a, s.b))
            .collect();
        h.sort_by(|a, b| a.0.total_cmp(&b.0));
        assert_eq!(h, vec![(120.0, 100.0, 200.0), (140.0, 100.0, 200.0)]);
        // The left and right edges run down both rows as one line each.
        let v: Vec<(f32, f32, f32)> = segs
            .iter()
            .filter(|s| !s.horizontal)
            .map(|s| (s.pos, s.a, s.b))
            .collect();
        assert_eq!(v.len(), 2, "{v:?}");
        assert!(v.iter().all(|&(_, a, b)| a == 100.0 && b == 140.0), "{v:?}");
    }

    #[test]
    fn gridlines_follow_the_cell_edges_without_borders() {
        use crate::command::{AppCommand, BorderChoice, TableSelectKind};
        use crate::host::DocumentHost;
        let fonts = Arc::new(aw_text::FontSystem::new());
        let dir = crate::test_support::temp_dir("gridlines");
        let mut host = EditorHost::with_fonts(super::super::HostConfig::headless(dir), fonts);
        host.apply(&AppCommand::InsertTable { rows: 2, cols: 3 });
        let grid = |host: &mut EditorHost| {
            host.refresh();
            let layout = host.layout.current().clone();
            let page = &layout.pages[0];
            let items = page.items.len();
            let segs = table_gridlines(page, &host.editor.doc);
            // Screen only: nothing is added to what is printed or exported.
            assert_eq!(page.items.len(), items);
            let h = segs.iter().filter(|s| s.horizontal).count();
            (h, segs.len() - h, segs)
        };
        // Table Grid has every border: no gridline shows.
        let (h, v, _) = grid(&mut host);
        assert_eq!((h, v), (0, 0));
        // No Border: every cell edge is a gridline, shared edges once, one line per
        // row boundary and column boundary across the table.
        host.apply(&AppCommand::TableSelect(TableSelectKind::Table));
        host.apply(&AppCommand::TableBorders(BorderChoice::None));
        let (h, v, segs) = grid(&mut host);
        assert_eq!((h, v), (3, 4), "{segs:?}");
        let cells = host.layout.current().pages[0].cells.clone();
        let left = cells.iter().map(|c| c.rect.x).fold(f32::INFINITY, f32::min);
        let right = cells.iter().map(|c| c.rect.right()).fold(0.0, f32::max);
        for s in segs.iter().filter(|s| s.horizontal) {
            assert!(
                (s.a - left).abs() < 0.1 && (s.b - right).abs() < 0.1,
                "{s:?}"
            );
            assert!(!s.header_footer);
        }
        // Outside borders: only the inside edges are gridlines.
        host.apply(&AppCommand::TableSelect(TableSelectKind::Table));
        host.apply(&AppCommand::TableBorders(BorderChoice::Outside));
        let (h, v, segs) = grid(&mut host);
        assert_eq!((h, v), (1, 2), "{segs:?}");
    }

    #[test]
    fn the_info_bar_stacks_messages_with_show_all() {
        assert_eq!(info_bar_rows(1, false), (1, None));
        assert_eq!(info_bar_rows(INFO_BAR_ROWS, false), (INFO_BAR_ROWS, None));
        // More than fit: the first ones and "Show all n messages"; then all and
        // "Show fewer".
        assert_eq!(info_bar_rows(5, false), (INFO_BAR_ROWS - 1, Some(false)));
        assert_eq!(info_bar_rows(5, true), (5, Some(true)));
    }

    #[test]
    fn pages_are_centred_with_gaps() {
        let p = place_pages(
            &[(612.0, 792.0), (612.0, 792.0)],
            96.0 / 72.0,
            1200.0,
            false,
        );
        assert_eq!(p.pages.len(), 2);
        let (a, b) = (p.pages[0], p.pages[1]);
        assert_eq!(a.width(), 816.0);
        assert_eq!(a.height(), 1056.0);
        assert_eq!(a.top(), PAGE_GAP);
        assert_eq!(b.top(), a.bottom() + PAGE_GAP);
        assert_eq!(a.left(), ((1200.0 - 816.0) / 2.0_f32).round());
        assert_eq!(p.content.x, 1200.0);
        assert_eq!(p.content.y, b.bottom() + PAGE_GAP);
        // Narrow viewport: horizontal scrolling, pages at the gap.
        let n = place_pages(&[(612.0, 792.0)], 96.0 / 72.0, 300.0, false);
        assert_eq!(n.pages[0].left(), PAGE_GAP);
        assert_eq!(n.content.x, 816.0 + 2.0 * PAGE_GAP);
    }

    #[test]
    fn zoomed_out_pages_sit_side_by_side() {
        let sizes = vec![(612.0, 792.0); 5];
        let px = 0.25 * 96.0 / 72.0; // 25%: 204 px wide pages
        let p = place_pages(&sizes, px, 1000.0, true);
        // (1000 - 16) / (204 + 16) = 4 per row.
        assert_eq!(p.pages[0].top(), p.pages[3].top());
        assert!(p.pages[4].top() > p.pages[0].bottom());
        assert!(p.pages[1].left() > p.pages[0].right());
        // Degenerate values never panic or produce NaN.
        let d = place_pages(&[(f32::NAN, -1.0)], f32::INFINITY, f32::NAN, true);
        assert!(d.pages[0].is_finite());
        let e = place_pages(&[], 1.0, 800.0, false);
        assert!(e.pages.is_empty() && e.content.y > 0.0);
    }

    #[test]
    fn reveal_scrolls_only_when_needed() {
        let view = vec2(800.0, 600.0);
        let inside = Rect::from_min_size(pos2(100.0, 300.0), vec2(2.0, 20.0));
        assert_eq!(reveal_offset(inside, Vec2::ZERO, view, 24.0), None);
        let below = Rect::from_min_size(pos2(100.0, 900.0), vec2(2.0, 20.0));
        let o = reveal_offset(below, Vec2::ZERO, view, 24.0).unwrap();
        assert_eq!(o.y, 920.0 - 600.0 + 24.0);
        let above = Rect::from_min_size(pos2(100.0, 50.0), vec2(2.0, 20.0));
        let o = reveal_offset(above, vec2(0.0, 400.0), view, 24.0).unwrap();
        assert_eq!(o.y, 26.0);
        let right = Rect::from_min_size(pos2(1000.0, 300.0), vec2(2.0, 20.0));
        let o = reveal_offset(right, Vec2::ZERO, view, 24.0).unwrap();
        assert_eq!(o.x, 1002.0 - 800.0 + 24.0);
    }

    #[test]
    fn geometry_maps_points_to_pages() {
        let g = Geometry {
            pages: vec![
                Rect::from_min_size(pos2(100.0, 16.0), vec2(816.0, 1056.0)),
                Rect::from_min_size(pos2(100.0, 1088.0), vec2(816.0, 1056.0)),
            ],
            px: 96.0 / 72.0,
            viewport: Rect::from_min_size(Pos2::ZERO, vec2(1000.0, 800.0)),
        };
        let (p, x, y) = g.to_page(pos2(100.0 + 96.0, 16.0 + 96.0)).unwrap();
        assert_eq!(p, 0);
        assert!((x - 72.0).abs() < 1e-3 && (y - 72.0).abs() < 1e-3);
        // In the gap between pages: the nearest page.
        assert_eq!(g.to_page(pos2(300.0, 1084.0)).unwrap().0, 1);
        assert_eq!(g.to_page(pos2(300.0, 1074.0)).unwrap().0, 0);
        let s = g.to_screen(1, 72.0, 72.0).unwrap();
        assert!((s.x - 196.0).abs() < 1e-3 && (s.y - 1184.0).abs() < 1e-3);
        assert!(Geometry::default().to_page(Pos2::ZERO).is_none());
    }

    /// QA: scrolled to the last page of a 12-page document with the caret on page 1, the
    /// status bar still said "Page 1 of 12"; Word's number follows the page in view.
    #[test]
    fn the_status_page_follows_scrolling_when_the_caret_is_out_of_view() {
        let page =
            |i: f32| Rect::from_min_size(pos2(100.0, 16.0 + i * 1072.0), vec2(816.0, 1056.0));
        let pages: Vec<Rect> = (0..4).map(|i| page(i as f32)).collect();
        let at = |top: f32| Geometry {
            pages: pages.clone(),
            px: 96.0 / 72.0,
            viewport: Rect::from_min_size(pos2(0.0, top), vec2(1000.0, 800.0)),
        };
        // Caret on page 1 at 1 inch, window at the top: page 1.
        let caret = Some((0, 72.0, 14.0));
        assert_eq!(at(0.0).status_page(caret), Some(0));
        // Scrolled to page 3 (the caret is far above): page 3.
        assert_eq!(at(2.0 * 1072.0 + 100.0).status_page(caret), Some(2));
        // Between pages 2 and 3, mostly page 3: page 3.
        assert_eq!(at(1072.0 + 700.0).status_page(caret), Some(2));
        // Mostly page 2: page 2.
        assert_eq!(at(1072.0 + 100.0).status_page(caret), Some(1));
        // The caret is in view on page 4 while page 3 fills more of the window: page 4.
        let g = at(3.0 * 1072.0 - 600.0);
        assert_eq!(g.status_page(Some((3, 72.0, 14.0))), Some(3));
        // No caret geometry (stale layout): the page in view.
        assert_eq!(g.status_page(None), Some(2));
        // A caret on a page that is no longer laid out falls back to the page in view.
        assert_eq!(g.status_page(Some((9, 0.0, 10.0))), Some(2));
        // Nothing on screen yet, or degenerate values: no opinion.
        assert_eq!(Geometry::default().status_page(caret), None);
        let mut bad = at(0.0);
        bad.px = f32::NAN;
        assert_eq!(bad.status_page(caret), None);
        assert_eq!(at(1.0e9).status_page(caret), None);
    }

    #[test]
    fn caret_x_lookup_and_ruler_math() {
        let line = LineBox {
            story: StoryId::Body,
            path: BlockPath::top(0),
            start: 0,
            end: 3,
            ends_paragraph: true,
            rect: LRect::new(72.0, 72.0, 468.0, 14.0),
            baseline: 84.0,
            text_top: 72.0,
            text_height: 14.0,
            carets: vec![(0, 72.0), (1, 78.0), (2, 84.0), (3, 90.0)],
            cell: None,
        };
        assert_eq!(x_at(&line, 2), 84.0);
        assert_eq!(x_at(&line, 9), 90.0);
        assert_eq!(snap_ruler(37.0, false), 36.0);
        assert_eq!(snap_ruler(37.0, true), 37.0);
        assert_eq!(ruler_steps(MeasurementUnit::Inches), (9.0, 8));
        assert_eq!(
            picture_handle_rects(Rect::from_min_size(Pos2::ZERO, vec2(10.0, 10.0))).len(),
            8
        );
    }
}
