//! Shared suite typography, surfaces and native window controls.
use eframe::egui::{
    self, Align, Align2, Color32, Context, CursorIcon, FontData, FontDefinitions, FontFamily,
    FontId, Id, LayerId, Order, PointerButton, Pos2, Rect, ResizeDirection, Response, Sense,
    Stroke, StrokeKind, TextureHandle, Ui, Vec2, ViewportCommand, WidgetInfo, WidgetType, pos2,
    vec2,
};
use std::sync::Arc;

use crate::ACCENT;
pub const CANVAS: Color32 = Color32::from_rgb(12, 18, 27);
pub const SURFACE: Color32 = Color32::from_rgb(19, 28, 40);
pub const SURFACE_HOVER: Color32 = Color32::from_rgb(25, 36, 50);
pub const LINE: Color32 = Color32::from_rgb(40, 54, 72);
pub const INK: Color32 = Color32::from_rgb(233, 239, 247);
pub const SOFT: Color32 = Color32::from_rgb(184, 198, 216);
pub const MUTED: Color32 = Color32::from_rgb(161, 177, 196);
pub const DIM: Color32 = Color32::from_rgb(134, 154, 177);

pub const TINT: Color32 = Color32::from_rgb(27, 58, 56);
pub const RED: Color32 = Color32::from_rgb(248, 157, 150);
const CLOSE_HOVER: Color32 = Color32::from_rgb(172, 58, 64);
const TITLE_HEIGHT: f32 = 46.0;
const CONTROL_WIDTH: f32 = 44.0;
const APP_ICON_SIZE: f32 = 36.0;
const RESIZE_MARGIN: f32 = 4.0;
const SEMIBOLD: &str = "semibold";

fn white(alpha: f32) -> Color32 {
    Color32::from_white_alpha((alpha * 255.0).round() as u8)
}

pub fn regular(size: f32) -> FontId {
    FontId::proportional(size)
}

pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(SEMIBOLD.into()))
}

/// Inter is the desktop's UI font (and what Lab Manager shows through GTK). It is read
/// from the system at start; egui's bundled font is the fallback.
fn install_fonts(ctx: &Context) {
    const FOLDERS: [&str; 4] = [
        "/usr/share/fonts/truetype/inter-zorin-os",
        "/usr/share/fonts/truetype/inter",
        "/usr/share/fonts/opentype/inter",
        "/usr/share/fonts/inter",
    ];
    let read = |stem: &str| {
        FOLDERS.iter().find_map(|folder| {
            ["ttf", "otf"]
                .iter()
                .find_map(|kind| std::fs::read(format!("{folder}/{stem}.{kind}")).ok())
        })
    };
    let mut fonts = FontDefinitions::default();
    let mut strong = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    if let Some(bytes) = read("Inter-Regular") {
        fonts
            .font_data
            .insert("inter".to_owned(), Arc::new(FontData::from_owned(bytes)));
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, "inter".to_owned());
        strong.insert(0, "inter".to_owned());
    }
    if let Some(bytes) = read("Inter-SemiBold") {
        fonts.font_data.insert(
            "inter-semibold".to_owned(),
            Arc::new(FontData::from_owned(bytes)),
        );
        strong.insert(0, "inter-semibold".to_owned());
    }
    fonts
        .families
        .insert(FontFamily::Name(SEMIBOLD.into()), strong);
    ctx.set_fonts(fonts);
}

pub fn configure(ctx: &Context) {
    install_fonts(ctx);
    ctx.set_theme(egui::Theme::Dark);
    ctx.global_style_mut(|style| {
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = CANVAS;
        visuals.window_fill = SURFACE_HOVER;
        visuals.window_stroke = Stroke::new(1.0, white(0.08));
        visuals.window_corner_radius = 8.into();
        visuals.extreme_bg_color = CANVAS;
        visuals.override_text_color = Some(INK);
        visuals.weak_text_color = Some(MUTED);
        visuals.selection.bg_fill = TINT;
        visuals.selection.stroke = Stroke::new(1.0, ACCENT);
        visuals.widgets.inactive.bg_fill = SURFACE_HOVER;
        visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, LINE);
        visuals.widgets.hovered.bg_fill = TINT;
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT);
        visuals.text_edit_bg_color = Some(CANVAS);
        style.visuals = visuals;
        style.interaction.selectable_labels = false;
        style.spacing.item_spacing = Vec2::ZERO;
        style
            .text_styles
            .insert(egui::TextStyle::Body, regular(13.0));
    });
}

#[derive(Clone, Copy)]
enum Control {
    Minimize,
    Maximize,
    Close,
}

/// The app draws its own title strip (the window has no system header): identity at
/// the left, window controls at the right, and the rest moves the window.
pub fn title_bar(ui: &mut Ui, mark_texture: &TextureHandle, maximized: bool) {
    let ctx = ui.ctx().clone();
    let (bar, _) = ui.allocate_exact_size(vec2(ui.available_width(), TITLE_HEIGHT), Sense::hover());
    let painter = ui.painter().clone();
    painter.rect_filled(bar, 0, SURFACE);
    painter.hline(
        bar.x_range(),
        bar.bottom() - 0.5,
        Stroke::new(1.0, white(0.06)),
    );

    let mut right = bar.right();
    for control in [Control::Close, Control::Maximize, Control::Minimize] {
        let rect = Rect::from_min_max(
            pos2(right - CONTROL_WIDTH, bar.top()),
            pos2(right, bar.bottom() - 1.0),
        );
        right -= CONTROL_WIDTH;
        let (name, id) = match control {
            Control::Minimize => ("Minimize", "window-minimize"),
            Control::Maximize if maximized => ("Restore", "window-maximize"),
            Control::Maximize => ("Maximize", "window-maximize"),
            Control::Close => ("Close", "window-close"),
        };
        // Clickable, but left out of the Tab order: the desktop's own shortcuts cover these.
        let response = ui.interact(rect, Id::new(id), Sense::CLICK);
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, name));
        let hot = response.hovered();
        if hot {
            let fill = match control {
                Control::Close => CLOSE_HOVER,
                _ => white(0.08),
            };
            painter.rect_filled(rect, 0, fill);
        }
        let ink = Stroke::new(1.0, if hot { Color32::WHITE } else { SOFT });
        let c = rect.center();
        match control {
            Control::Minimize => {
                painter.hline(c.x - 5.0..=c.x + 5.0, c.y + 0.5, ink);
            }
            Control::Maximize if maximized => {
                let back = Rect::from_min_size(pos2(c.x - 2.5, c.y - 5.5), Vec2::splat(8.0));
                let front = Rect::from_min_size(pos2(c.x - 5.5, c.y - 2.5), Vec2::splat(8.0));
                painter.rect_stroke(back, 1, ink, StrokeKind::Inside);
                let cover = if hot { white(0.0) } else { SURFACE };
                painter.rect(front, 1, cover, ink, StrokeKind::Inside);
            }
            Control::Maximize => {
                let square = Rect::from_center_size(c, Vec2::splat(10.0));
                painter.rect_stroke(square, 1, ink, StrokeKind::Inside);
            }
            Control::Close => {
                painter.line_segment([c + vec2(-5.0, -5.0), c + vec2(5.0, 5.0)], ink);
                painter.line_segment([c + vec2(5.0, -5.0), c + vec2(-5.0, 5.0)], ink);
            }
        }
        if response.clicked() {
            ctx.send_viewport_cmd(match control {
                Control::Minimize => ViewportCommand::Minimized(true),
                Control::Maximize => ViewportCommand::Maximized(!maximized),
                Control::Close => ViewportCommand::Close,
            });
        }
    }

    let handle = Rect::from_min_max(bar.min, pos2(right, bar.bottom()));
    let drag = ui.interact(handle, Id::new("window-move"), Sense::CLICK | Sense::DRAG);
    if drag.double_clicked() {
        ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
    } else if drag.drag_started_by(PointerButton::Primary) {
        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
    }

    let mark = Rect::from_center_size(
        pos2(bar.left() + 10.0 + APP_ICON_SIZE / 2.0, bar.center().y),
        Vec2::splat(APP_ICON_SIZE),
    );
    egui::Image::from_texture(mark_texture).paint_at(ui, mark);

    let left = mark.right() + 9.0;
    painter.text(
        pos2(left, bar.center().y - 7.5),
        Align2::LEFT_CENTER,
        "Axentra Space",
        semibold(14.0),
        INK,
    );
    painter.text(
        pos2(left, bar.center().y + 9.0),
        Align2::LEFT_CENTER,
        "Disk usage viewer",
        regular(10.5),
        MUTED,
    );
}
/// A thin outline, plus edges and corners that resize the undecorated window.
pub fn window_frame(ctx: &Context, window: Rect) {
    ctx.layer_painter(LayerId::new(Order::Foreground, Id::new("window-outline")))
        .rect_stroke(window, 0, Stroke::new(1.0, LINE), StrokeKind::Inside);

    let (pointer, pressed) = ctx.input(|input| {
        let p = &input.pointer;
        let pressed = p.primary_pressed();
        // Motion and the initial press can arrive in the same Wayland frame.
        let position = if pressed {
            p.press_origin()
        } else {
            p.hover_pos()
        };
        (position, pressed)
    });
    let Some(pointer) = pointer else { return };
    let near = |edge: f32, at: f32| (edge - at).abs() <= RESIZE_MARGIN;
    let (west, east) = (
        near(window.left(), pointer.x),
        near(window.right(), pointer.x),
    );
    let (north, south) = (
        near(window.top(), pointer.y),
        near(window.bottom(), pointer.y),
    );
    let (direction, cursor) = match (north, south, west, east) {
        (true, _, true, _) => (ResizeDirection::NorthWest, CursorIcon::ResizeNorthWest),
        (true, _, _, true) => (ResizeDirection::NorthEast, CursorIcon::ResizeNorthEast),
        (_, true, true, _) => (ResizeDirection::SouthWest, CursorIcon::ResizeSouthWest),
        (_, true, _, true) => (ResizeDirection::SouthEast, CursorIcon::ResizeSouthEast),
        (true, ..) => (ResizeDirection::North, CursorIcon::ResizeNorth),
        (_, true, ..) => (ResizeDirection::South, CursorIcon::ResizeSouth),
        (_, _, true, _) => (ResizeDirection::West, CursorIcon::ResizeWest),
        (_, _, _, true) => (ResizeDirection::East, CursorIcon::ResizeEast),
        _ => return,
    };
    ctx.set_cursor_icon(cursor);
    if pressed {
        ctx.send_viewport_cmd(ViewportCommand::BeginResize(direction));
    }
}

#[derive(Clone, Copy)]
pub enum Glyph {
    Folder,
    Blocks,
    Types,
    Drive,
    Broom,
}

pub fn glyph(ui: &Ui, icon: Glyph, c: Pos2, ink: Color32) {
    let p = ui.painter();
    let line = Stroke::new(1.3, ink);
    let box_at = |x, y, w, h| Rect::from_min_size(c + vec2(x, y), vec2(w, h));
    match icon {
        Glyph::Folder => {
            p.add(egui::Shape::closed_line(
                vec![
                    c + vec2(-7.0, -4.8),
                    c + vec2(-2.2, -4.8),
                    c + vec2(-0.3, -2.7),
                    c + vec2(7.0, -2.7),
                    c + vec2(7.0, 4.8),
                    c + vec2(-7.0, 4.8),
                ],
                line,
            ));
        }
        Glyph::Blocks => {
            p.rect_filled(box_at(-6.5, -5.8, 6.5, 11.6), 1, ink);
            p.rect_stroke(box_at(2.0, -5.8, 5.0, 5.0), 1, line, StrokeKind::Inside);
            p.rect_stroke(box_at(2.0, 1.1, 5.0, 4.7), 1, line, StrokeKind::Inside);
        }
        Glyph::Types => {
            for (row, width) in [13.0, 9.5, 6.0].into_iter().enumerate() {
                p.rect_filled(box_at(-6.5, -5.5 + row as f32 * 4.5, width, 2.0), 1, ink);
            }
        }
        Glyph::Broom => {
            p.line_segment([c + vec2(5.5, -6.5), c + vec2(-0.5, 0.5)], Stroke::new(1.6, ink));
            p.add(egui::Shape::convex_polygon(
                vec![c + vec2(-1.5, -0.5), c + vec2(1.5, 2.0), c + vec2(-1.0, 6.5), c + vec2(-7.0, 6.5), c + vec2(-6.5, 2.5)],
                ink,
                Stroke::NONE,
            ));
        }
        Glyph::Drive => {
            p.rect_stroke(box_at(-7.0, -4.8, 14.0, 9.6), 2, line, StrokeKind::Inside);
            p.circle_filled(c + vec2(3.8, 1.3), 1.0, ink);
        }
    }
}

pub fn panel(ui: &Ui, r: Rect) {
    ui.painter()
        .rect(r, 9, SURFACE, Stroke::new(1.0, LINE), StrokeKind::Inside);
    ui.painter().hline(
        r.left() + 9.0..=r.right() - 9.0,
        r.top() + 1.5,
        Stroke::new(1.0, white(0.035)),
    );
}

#[derive(Clone, Copy)]
pub enum Skin {
    Plain,
    Accent,
    Danger,
}

pub fn button(ui: &mut Ui, rect: Rect, label: &str, skin: Skin, enabled: bool) -> Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let resp = ui.interact(rect, ui.make_persistent_id(label), sense);
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, label));
    let hot = enabled && (resp.hovered() || resp.has_focus());
    let (fill, border, ink) = match skin {
        Skin::Plain if hot => (SURFACE_HOVER, DIM, INK),
        Skin::Plain => (SURFACE, LINE, SOFT),
        Skin::Accent if hot => (Color32::from_rgb(112, 215, 184), ACCENT, CANVAS),
        Skin::Accent => (ACCENT, ACCENT, CANVAS),
        Skin::Danger if hot => (Color32::from_rgb(85, 47, 53), RED, RED),
        Skin::Danger => (
            Color32::from_rgb(49, 34, 42),
            Color32::from_rgb(93, 59, 67),
            RED,
        ),
    };
    let (fill, border, ink) = if enabled {
        (fill, border, ink)
    } else {
        (SURFACE, LINE, Color32::from_rgb(112, 128, 149))
    };
    ui.painter().rect(
        rect,
        5,
        fill,
        Stroke::new(1.0, if resp.has_focus() { ACCENT } else { border }),
        StrokeKind::Inside,
    );
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        semibold(12.0),
        ink,
    );
    if enabled {
        resp.on_hover_cursor(CursorIcon::PointingHand)
    } else {
        resp
    }
}

pub fn text(ui: &Ui, pos: Pos2, value: impl ToString, font: FontId, ink: Color32) {
    ui.painter()
        .text(pos, Align2::LEFT_CENTER, value, font, ink);
}

pub fn label(ui: &Ui, r: Rect, value: &str, font: FontId, ink: Color32) {
    let mut job = egui::text::LayoutJob::simple_singleline(value.to_owned(), font, ink);
    job.wrap.max_width = r.width().max(1.0);
    job.wrap.max_rows = 1;
    let galley = ui.painter().layout_job(job);
    ui.painter()
        .with_clip_rect(r.intersect(ui.clip_rect()))
        .galley(
            pos2(r.left(), r.center().y - galley.size().y * 0.5),
            galley,
            ink,
        );
}

pub fn child(ui: &mut Ui, id: &str, rect: Rect) -> Ui {
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(id)
            .max_rect(rect)
            .layout(egui::Layout::top_down(Align::Min)),
    );
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    child
}
