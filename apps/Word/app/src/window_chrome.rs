//! Integrated window controls (suite rule: main windows have no separate OS title bar).
//!
//! Adapted from Axentra USB's `window_chrome.rs`: caption buttons with accessible labels,
//! drag to move, double-click to maximise, edge/corner resize grips, and the
//! `AXENTRA_CHROME_REPORT` hook the suite's `native-window-chrome.py` smoke test clicks
//! from. Every window action goes through egui viewport commands, so the close guard and
//! platform behaviour stay intact (Close sends `ViewportCommand::Close`, which raises
//! `close_requested` like any other close).
//!
//! Sizes follow Word / Fluent: 46 px wide caption buttons, Close hover `#C42B1C`.

use eframe::egui::{
    self, Color32, CursorIcon, Id, Rect, ResizeDirection, Sense, Stroke, StrokeKind,
    ViewportCommand, pos2, vec2,
};

use crate::identity;
use crate::theme::Tokens;

/// Width of one caption button.
pub const CAPTION_WIDTH: f32 = 46.0;
/// Resize edge thickness and corner size.
const EDGE: f32 = 5.0;
const CORNER: f32 = 10.0;

/// The three caption buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Caption {
    Minimize,
    Maximize,
    Close,
}

/// The egui id of a caption button (`label`: "Close", "Maximize", "Restore", "Minimize").
pub fn caption_id(label: &str) -> Id {
    Id::new(("caption", label))
}

/// Whether the window is maximised.
pub fn is_maximized(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.viewport().maximized.unwrap_or(false))
}

/// Paint Minimize, Maximize/Restore and Close right-aligned inside `area` (full title-bar
/// height) and handle their clicks. Returns the rect they occupy.
pub fn caption_buttons(ui: &mut egui::Ui, area: Rect, t: &Tokens) -> Rect {
    let ctx = ui.ctx().clone();
    let maximized = is_maximized(&ctx);
    let mut boxes = serde_json::Map::new();
    let mut x = area.right();
    for kind in [Caption::Close, Caption::Maximize, Caption::Minimize] {
        let label = match kind {
            Caption::Close => "Close",
            Caption::Maximize if maximized => "Restore",
            Caption::Maximize => "Maximize",
            Caption::Minimize => "Minimize",
        };
        let rect = Rect::from_min_max(pos2(x - CAPTION_WIDTH, area.top()), pos2(x, area.bottom()));
        x -= CAPTION_WIDTH;
        boxes.insert(
            label.to_owned(),
            serde_json::json!({"x": rect.min.x, "y": rect.min.y, "width": rect.width(), "height": rect.height()}),
        );
        // Never a Tab stop: Word's caption buttons are not in the keyboard order, and a
        // focused Close with no focus ring would close the window on Enter or Space.
        let response = ui.interact(rect, caption_id(label), Sense::CLICK);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, label));
        let hovered = response.hovered();
        let pressed = response.is_pointer_button_down_on();
        if kind == Caption::Close && (hovered || pressed) {
            let fill = if pressed {
                Color32::from_rgb(0x94, 0x1C, 0x10)
            } else {
                t.caption_close_hover
            };
            ui.painter().rect_filled(rect, 0.0, fill);
        } else if pressed {
            ui.painter().rect_filled(rect, 0.0, t.pressed);
        } else if hovered {
            ui.painter().rect_filled(rect, 0.0, t.hover);
        }
        let ink = if kind == Caption::Close && hovered {
            Color32::WHITE
        } else {
            t.text
        };
        let c = rect.center();
        let stroke = Stroke::new(1.0, ink);
        let px = ctx.pixels_per_point();
        let snap = |v: f32| (v * px).round() / px + 0.5 / px;
        match kind {
            Caption::Close => {
                ui.painter()
                    .line_segment([c + vec2(-5.0, -5.0), c + vec2(5.0, 5.0)], stroke);
                ui.painter()
                    .line_segment([c + vec2(5.0, -5.0), c + vec2(-5.0, 5.0)], stroke);
            }
            Caption::Maximize => {
                let r = Rect::from_center_size(pos2(snap(c.x), snap(c.y)), vec2(10.0, 10.0));
                if maximized {
                    let back = r.translate(vec2(2.0, -2.0));
                    ui.painter()
                        .line_segment([back.left_top(), back.right_top()], stroke);
                    ui.painter()
                        .line_segment([back.right_top(), back.right_bottom()], stroke);
                    ui.painter().rect_stroke(
                        r.shrink(1.0).translate(vec2(-1.0, 1.0)),
                        1.0,
                        stroke,
                        StrokeKind::Middle,
                    );
                } else {
                    ui.painter().rect_stroke(r, 1.0, stroke, StrokeKind::Middle);
                }
            }
            Caption::Minimize => {
                ui.painter().line_segment(
                    [pos2(c.x - 5.0, snap(c.y)), pos2(c.x + 5.0, snap(c.y))],
                    stroke,
                );
            }
        }
        if response.clicked() {
            ctx.send_viewport_cmd(match kind {
                Caption::Close => ViewportCommand::Close,
                Caption::Maximize => ViewportCommand::Maximized(!maximized),
                Caption::Minimize => ViewportCommand::Minimized(true),
            });
        }
        let _ = response.on_hover_text(label);
    }
    write_chrome_report(&ctx, maximized, boxes);
    Rect::from_min_max(pos2(x, area.top()), area.max)
}

/// The suite's smoke-test hook: when `AXENTRA_CHROME_REPORT=<file>` is set, write the
/// caption button rectangles atomically and keep repainting every 100 ms.
fn write_chrome_report(
    ctx: &egui::Context,
    maximized: bool,
    controls: serde_json::Map<String, serde_json::Value>,
) {
    let Some(path) = std::env::var_os(identity::CHROME_REPORT_ENV) else {
        return;
    };
    let path = std::path::PathBuf::from(path);
    let value = serde_json::json!({
        "maximized": maximized,
        "pixels_per_point": ctx.pixels_per_point(),
        "controls": controls,
    });
    if let Err(e) = crate::paths::write_atomic(&path, value.to_string().as_bytes()) {
        log::warn!("chrome report {}: {e}", path.display());
    }
    ctx.request_repaint_after(std::time::Duration::from_millis(100));
}

/// Make `rect` a window drag area: drag moves the window, double-click toggles maximise.
pub fn drag_area(ui: &mut egui::Ui, rect: Rect, id: Id) -> egui::Response {
    // Not focusable: the drag area is no keyboard control.
    let response = ui.interact(rect, id, Sense::CLICK | Sense::DRAG);
    if response.drag_started_by(egui::PointerButton::Primary) {
        ui.ctx().send_viewport_cmd(ViewportCommand::StartDrag);
    }
    if response.double_clicked() {
        let max = is_maximized(ui.ctx());
        ui.ctx().send_viewport_cmd(ViewportCommand::Maximized(!max));
    }
    response
}

/// Edge and corner resize zones (disabled while maximised). Panels are separate child UIs
/// whose hit regions cover parent widgets, so this reads the pointer directly and starts
/// the native resize on button-down.
pub fn resize_grips(ctx: &egui::Context, window: Rect) {
    use ResizeDirection::*;
    if is_maximized(ctx) {
        return;
    }
    let r = window;
    let zones = [
        (
            Rect::from_min_size(r.left_top(), vec2(CORNER, CORNER)),
            NorthWest,
            CursorIcon::ResizeNwSe,
        ),
        (
            Rect::from_min_size(pos2(r.right() - CORNER, r.top()), vec2(CORNER, CORNER)),
            NorthEast,
            CursorIcon::ResizeNeSw,
        ),
        (
            Rect::from_min_size(pos2(r.left(), r.bottom() - CORNER), vec2(CORNER, CORNER)),
            SouthWest,
            CursorIcon::ResizeNeSw,
        ),
        (
            Rect::from_min_size(
                pos2(r.right() - CORNER, r.bottom() - CORNER),
                vec2(CORNER, CORNER),
            ),
            SouthEast,
            CursorIcon::ResizeNwSe,
        ),
        (
            Rect::from_min_max(
                pos2(r.left() + CORNER, r.top()),
                pos2(r.right() - CORNER, r.top() + EDGE),
            ),
            North,
            CursorIcon::ResizeVertical,
        ),
        (
            Rect::from_min_max(
                pos2(r.left() + CORNER, r.bottom() - EDGE),
                pos2(r.right() - CORNER, r.bottom()),
            ),
            South,
            CursorIcon::ResizeVertical,
        ),
        (
            Rect::from_min_max(
                pos2(r.left(), r.top() + CORNER),
                pos2(r.left() + EDGE, r.bottom() - CORNER),
            ),
            West,
            CursorIcon::ResizeHorizontal,
        ),
        (
            Rect::from_min_max(
                pos2(r.right() - EDGE, r.top() + CORNER),
                pos2(r.right(), r.bottom() - CORNER),
            ),
            East,
            CursorIcon::ResizeHorizontal,
        ),
    ];
    let Some(point) = ctx.input(|i| i.pointer.hover_pos()) else {
        return;
    };
    for (rect, dir, cursor) in zones {
        if rect.contains(point) {
            ctx.set_cursor_icon(cursor);
            if ctx.input(|i| i.pointer.button_pressed(egui::PointerButton::Primary)) {
                ctx.send_viewport_cmd(ViewportCommand::BeginResize(dir));
            }
            break;
        }
    }
}

/// A 1 px frame around the undecorated window so it stays distinct from what is behind it.
pub fn window_border(ctx: &egui::Context, window: Rect, t: &Tokens) {
    if is_maximized(ctx) {
        return;
    }
    let painter = ctx.layer_painter(egui::LayerId::new(
        egui::Order::Foreground,
        Id::new("window-border"),
    ));
    painter.rect_stroke(
        window,
        0.0,
        Stroke::new(
            1.0,
            if t.dark {
                Color32::from_gray(0x3A)
            } else {
                Color32::from_gray(0xB8)
            },
        ),
        StrokeKind::Inside,
    );
}
