//! Small painting and widget helpers shared by the chrome, ribbon, Backstage, status bar
//! and dialogs, so every surface draws hover, pressed and checked states the same way.

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Pos2, Rect, Response, Sense, Stroke, StrokeKind,
    Ui, pos2, vec2,
};

use crate::fonts;
use crate::icons::IconCache;
use crate::theme::Tokens;

/// Chevron direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    Down,
    Up,
    Left,
    Right,
}

/// Draw a chevron (the ▾ of drop-downs) centred at `c`, `w` wide.
pub fn chevron(painter: &egui::Painter, c: Pos2, w: f32, dir: Dir, color: Color32) {
    let h = w * 0.5;
    let stroke = Stroke::new(1.1, color);
    let pts = match dir {
        Dir::Down => [
            c + vec2(-w / 2.0, -h / 2.0),
            c + vec2(0.0, h / 2.0),
            c + vec2(w / 2.0, -h / 2.0),
        ],
        Dir::Up => [
            c + vec2(-w / 2.0, h / 2.0),
            c + vec2(0.0, -h / 2.0),
            c + vec2(w / 2.0, h / 2.0),
        ],
        Dir::Right => [
            c + vec2(-h / 2.0, -w / 2.0),
            c + vec2(h / 2.0, 0.0),
            c + vec2(-h / 2.0, w / 2.0),
        ],
        Dir::Left => [
            c + vec2(h / 2.0, -w / 2.0),
            c + vec2(-h / 2.0, 0.0),
            c + vec2(h / 2.0, w / 2.0),
        ],
    };
    painter.line_segment([pts[0], pts[1]], stroke);
    painter.line_segment([pts[1], pts[2]], stroke);
}

/// Width of `text` in `font`.
pub fn text_width(ui: &Ui, text: &str, font: FontId) -> f32 {
    ui.painter()
        .layout_no_wrap(text.to_owned(), font, Color32::WHITE)
        .size()
        .x
}

/// [`text_width`] of a label that may mark an access key with `&` (the marker takes no
/// room).
pub fn label_width(ui: &Ui, label: &str, font: FontId) -> f32 {
    text_width(ui, &access_key_parts(label).0, font)
}

/// A label with a Windows access key marked by `&` ("Fi&nd what:" is Find what with N):
/// the text to show, and the character index of the key. `&&` is a plain `&`, and an `&`
/// before a space (Header & Footer) is just text.
pub fn access_key_parts(label: &str) -> (String, Option<usize>) {
    if !label.contains('&') {
        return (label.to_owned(), None);
    }
    let mut out = String::with_capacity(label.len());
    let mut key = None;
    let mut chars = label.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, chars.peek()) {
            ('&', Some('&')) => {
                out.push('&');
                chars.next();
            }
            ('&', Some(next)) if next.is_alphanumeric() || next.is_ascii_punctuation() => {
                if key.is_none() {
                    key = Some(out.chars().count());
                }
            }
            _ => out.push(c),
        }
    }
    (out, key)
}

/// Whether access keys are underlined now: while Alt is held, as Windows shows them.
pub fn show_access_keys(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.modifiers.alt && !i.modifiers.ctrl && !i.modifiers.command)
}

/// Paint `label` (which may mark an access key with `&`) at `pos` aligned by `align`, its
/// access key underlined while Alt is held. Returns the text's rectangle.
pub fn paint_access_text(
    ui: &Ui,
    pos: Pos2,
    align: Align2,
    label: &str,
    font: FontId,
    color: Color32,
) -> Rect {
    let (text, key) = access_key_parts(label);
    let key = key.filter(|_| show_access_keys(ui.ctx()));
    paint_underlined_text(ui, pos, align, &text, font, color, key)
}

/// Background for a flat control: checked, pressed, hovered or nothing, and the focus
/// ring while the keyboard is on it (Tab, or a KeyTip that moved there).
pub fn paint_state(ui: &Ui, rect: Rect, resp: &Response, checked: bool, enabled: bool, t: &Tokens) {
    let r = CornerRadius::same(4);
    let painter = ui.painter();
    if checked {
        let fill = if enabled && resp.hovered() {
            t.pressed
        } else {
            t.checked
        };
        painter.rect_filled(rect, r, fill);
        painter.rect_stroke(
            rect,
            r,
            Stroke::new(1.0, t.checked_border),
            StrokeKind::Inside,
        );
    } else if enabled && resp.is_pointer_button_down_on() {
        painter.rect_filled(rect, r, t.pressed);
    } else if enabled && resp.hovered() {
        painter.rect_filled(rect, r, t.hover);
    }
    if resp.has_focus() {
        focus_ring(ui, rect.shrink(2.0), t);
    }
}

/// Text colour for a control.
pub fn ink(enabled: bool, t: &Tokens) -> Color32 {
    if enabled { t.text } else { t.disabled }
}

/// Attach a Word-style ScreenTip: bold title with the shortcut, then a description.
pub fn screen_tip(
    resp: Response,
    title: &str,
    shortcut: Option<&str>,
    description: &str,
) -> Response {
    if title.is_empty() {
        return resp;
    }
    let title = match shortcut {
        Some(s) if !s.is_empty() => format!("{title} ({s})"),
        _ => title.to_owned(),
    };
    let description = description.to_owned();
    resp.on_hover_ui(move |ui| {
        ui.set_max_width(280.0);
        ui.label(egui::RichText::new(&title).font(fonts::semibold(12.5)));
        if !description.is_empty() {
            ui.add_space(2.0);
            ui.label(egui::RichText::new(&description).font(fonts::ui(12.0)));
        }
    })
}

/// Accessible name and role for a custom-painted button.
pub fn a11y_button(resp: &Response, label: &str, enabled: bool) {
    let label = label.to_owned();
    resp.widget_info(move || egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, &label));
}

/// Accessible name, role and state for a toggle or check box.
pub fn a11y_toggle(resp: &Response, label: &str, enabled: bool, checked: bool, checkbox: bool) {
    let label = label.to_owned();
    let typ = if checkbox {
        egui::WidgetType::Checkbox
    } else {
        egui::WidgetType::Button
    };
    resp.widget_info(move || egui::WidgetInfo::selected(typ, enabled, checked, &label));
}

/// A flat icon button of `size` with an optional checked state.
#[allow(clippy::too_many_arguments)]
pub fn icon_button(
    ui: &mut Ui,
    icons: &mut IconCache,
    t: &Tokens,
    id: egui::Id,
    rect: Rect,
    icon: &str,
    icon_size: f32,
    label: &str,
    checked: bool,
    enabled: bool,
) -> Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let resp = ui.interact(rect, id, sense);
    paint_state(ui, rect, &resp, checked, enabled, t);
    icons.paint(
        ui,
        rect,
        icon,
        icon_size,
        ink(enabled, t),
        if enabled { t.accent } else { t.disabled },
    );
    a11y_toggle(&resp, label, enabled, checked, false);
    resp
}

/// Check-box glyph in `rect` (14 × 14).
pub fn check_glyph(painter: &egui::Painter, rect: Rect, checked: bool, enabled: bool, t: &Tokens) {
    let r = CornerRadius::same(3);
    if checked {
        let fill = if enabled { t.accent } else { t.disabled };
        painter.rect_filled(rect, r, fill);
        let c = rect.center();
        let stroke = Stroke::new(1.6, t.on_accent);
        painter.line_segment([c + vec2(-3.5, 0.2), c + vec2(-1.0, 2.8)], stroke);
        painter.line_segment([c + vec2(-1.0, 2.8), c + vec2(3.8, -2.6)], stroke);
    } else {
        painter.rect_filled(rect, r, t.field);
        painter.rect_stroke(
            rect,
            r,
            Stroke::new(1.0, if enabled { t.muted } else { t.disabled }),
            StrokeKind::Inside,
        );
    }
}

/// A check box with a label, laid out in `ui`'s flow.
pub fn checkbox(ui: &mut Ui, t: &Tokens, value: &mut bool, label: &str) -> Response {
    checkbox_enabled(ui, t, value, label, true)
}

/// Select all of the text box `id`'s `text`, so typing replaces it (Word selects a box's
/// contents when the keyboard moves into it).
pub fn select_all_text(ctx: &egui::Context, id: egui::Id, text: &str) {
    let mut state = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    let range = egui::text::CCursorRange::two(
        egui::text::CCursor::new(0),
        egui::text::CCursor::new(text.chars().count()),
    );
    state.cursor.set_char_range(Some(range));
    state.store(ctx, id);
}

/// A dotted-looking focus ring around a control the keyboard is on (Tab). Callers draw it
/// for the focused control only.
pub fn focus_ring(ui: &Ui, rect: Rect, t: &Tokens) {
    ui.painter().rect_stroke(
        rect.expand(2.0),
        3.0,
        Stroke::new(1.0, t.text),
        StrokeKind::Outside,
    );
    if let Some(id) = ui.memory(|m| m.focused()) {
        mark_focus_shown(ui.ctx(), id);
    }
}

/// [`focus_ring`] around `rect` when the keyboard is on `resp`.
pub fn focus_ring_if(ui: &Ui, resp: &Response, rect: Rect, t: &Tokens) {
    if resp.has_focus() {
        focus_ring(ui, rect, t);
    }
}

/// A focus ring in `color` around `rect` when the keyboard is on `resp` (for controls on
/// a coloured background, such as Backstage's rail).
pub fn focus_ring_colored(ui: &Ui, resp: &Response, rect: Rect, color: Color32) {
    if resp.has_focus() {
        ui.painter()
            .rect_stroke(rect, 3.0, Stroke::new(1.5, color), StrokeKind::Inside);
        mark_focus_shown(ui.ctx(), resp.id);
    }
}

/// Temp-data key of [`mark_focus_shown`].
const FOCUS_SHOWN: &str = "axentra.focus_shown";

/// Note that the focused control `id` showed the keyboard focus this pass (a focus ring,
/// a highlighted menu row). Tests use it to check that Tab never rests on a control that
/// shows nothing (round 5: an invisible focus on the title bar's Close).
pub fn mark_focus_shown(ctx: &egui::Context, id: egui::Id) {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(FOCUS_SHOWN), (pass, id)));
}

/// The control that showed the keyboard focus in the pass now drawing (or, between
/// passes, the one just drawn), if any ([`mark_focus_shown`]).
pub fn focus_shown(ctx: &egui::Context) -> Option<egui::Id> {
    let pass = ctx.cumulative_pass_nr();
    ctx.data(|d| d.get_temp::<(u64, egui::Id)>(egui::Id::new(FOCUS_SHOWN)))
        .filter(|(p, _)| *p + 1 >= pass)
        .map(|(_, id)| id)
}

/// The focusable controls drawn so far this pass on `layer` inside `area`, in Tab order.
pub fn focusable_in(ctx: &egui::Context, layer: egui::LayerId, area: Rect) -> Vec<egui::Id> {
    ctx.viewport(|v| {
        v.this_pass
            .widgets
            .get_layer(layer)
            .filter(|w| w.enabled && w.sense.is_focusable() && area.intersects(w.rect))
            .map(|w| w.id)
            .collect()
    })
}

/// The Tab stops of the open drop-down or menu, from the last pass, in Tab order: the
/// popup layer that has the keyboard, else the open one. `None` when no popup is open
/// (`Some` of an empty list when the open one has no stops). Called before a pass.
pub fn popup_tab_ring(ctx: &egui::Context) -> Option<Vec<egui::Id>> {
    if !egui::Popup::is_any_open(ctx) {
        return None;
    }
    let focused = ctx.memory(|m| m.focused());
    let layers: Vec<(egui::LayerId, Vec<egui::Id>)> = ctx.viewport(|v| {
        v.prev_pass
            .widgets
            .layers()
            .filter(|(layer, _)| layer.order == egui::Order::Foreground)
            .map(|(layer, widgets)| {
                // The popup's own area takes clicks (egui makes it focusable too); it is
                // no item.
                let area = layer.id.with("move");
                let ids = widgets
                    .iter()
                    .filter(|w| w.enabled && w.sense.is_focusable() && w.id != area)
                    .map(|w| w.id)
                    .collect::<Vec<_>>();
                (*layer, ids)
            })
            .filter(|(_, ids)| !ids.is_empty())
            .collect()
    });
    let ring = layers
        .iter()
        .find(|(_, ids)| focused.is_some_and(|f| ids.contains(&f)))
        .or_else(|| {
            layers
                .iter()
                .find(|(layer, _)| egui::Popup::is_id_open(ctx, layer.id))
        })
        .map(|(_, ids)| ids.clone());
    Some(ring.unwrap_or_default())
}

/// Keep `layer` (a surface that opens drop-downs, drawn on egui's popup level: the
/// collapsed ribbon shown over the page) under the drop-downs it opens. egui raises an
/// area that is pressed on, and when that press opens a drop-down shown before, the two
/// keep their old order and the drop-down's first items are hidden under the surface.
/// Call it every frame the surface is drawn.
pub fn keep_under_popups(ctx: &egui::Context, layer: egui::LayerId) {
    let base = egui::LayerId::new(
        layer.order,
        egui::Id::new("axentra.under_popups").with(layer),
    );
    ctx.set_sublayer(base, layer);
}

/// The layer of the drop-down or menu that is open (egui keeps one open), when it is
/// drawn and is not `except` (the surface asking: a collapsed group's drop-down).
pub fn open_popup_layer(ctx: &egui::Context, except: egui::Id) -> Option<egui::LayerId> {
    ctx.memory(|m| m.areas().visible_layer_ids())
        .into_iter()
        .find(|l| {
            l.order == egui::PopupKind::Menu.order()
                && l.id != except
                && egui::Popup::is_id_open(ctx, l.id)
        })
}

/// Before egui sees a frame's input: while a drop-down or menu is open, Tab and Shift+Tab
/// go round its own items ([`keep_tab_in_ring`]); one with no items takes no Tab at all.
/// A text box outside it keeps its Tab (the Font box with its list open, Search with its
/// results: the keyboard moves on and the list closes, as in Word). Returns whether a
/// popup is open (it then had the say over Tab).
pub fn keep_tab_in_popup(ctx: &egui::Context, events: &mut Vec<egui::Event>) -> bool {
    let Some(ring) = popup_tab_ring(ctx) else {
        return false;
    };
    let focused = ctx.memory(|m| m.focused());
    let text_box_outside =
        focused.is_some_and(|f| !ring.contains(&f) && egui::TextEdit::load_state(ctx, f).is_some());
    if text_box_outside {
        return true;
    }
    if ring.is_empty() {
        events.retain(|e| !is_tab_key(e));
    } else {
        keep_tab_in_ring(ctx, events, &ring);
    }
    true
}

/// Before egui sees a frame's input: when the keyboard rests on one of egui's own Tab
/// stops that show nothing (`invisible`: a panel's resize edge), it goes on past it the
/// way the last Tab went (`last_shift` follows the Tab keys).
pub fn skip_invisible_stops(
    ctx: &egui::Context,
    events: &mut Vec<egui::Event>,
    invisible: &[egui::Id],
    last_shift: &mut bool,
) {
    if let Some(shift) = events.iter().rev().find_map(|e| match e {
        egui::Event::Key { modifiers, .. } if is_tab_key(e) => Some(modifiers.shift),
        _ => None,
    }) {
        *last_shift = shift;
        return;
    }
    if ctx
        .memory(|m| m.focused())
        .is_some_and(|f| invisible.contains(&f))
    {
        let modifiers = if *last_shift {
            egui::Modifiers::SHIFT
        } else {
            egui::Modifiers::NONE
        };
        events.push(egui::Event::Key {
            key: egui::Key::Tab,
            physical_key: Some(egui::Key::Tab),
            pressed: true,
            repeat: false,
            modifiers,
        });
        ctx.request_repaint();
    }
}

/// Whether `e` is a Tab or Shift+Tab press (no Ctrl or Alt).
pub fn is_tab_key(e: &egui::Event) -> bool {
    matches!(
        e,
        egui::Event::Key {
            key: egui::Key::Tab,
            pressed: true,
            modifiers,
            ..
        } if !(modifiers.ctrl || modifiers.alt || modifiers.command)
    )
}

/// Before egui sees a frame's input: keep Tab and Shift+Tab inside `ring` (the Tab stops of
/// one surface, in order, from the last frame): from its last stop Tab goes round to the
/// first, from the first Shift+Tab to the last, and from anywhere outside it (or from
/// nothing) into it. Returns whether a key was taken.
pub fn keep_tab_in_ring(
    ctx: &egui::Context,
    events: &mut Vec<egui::Event>,
    ring: &[egui::Id],
) -> bool {
    let (Some(&first), Some(&last)) = (ring.first(), ring.last()) else {
        return false;
    };
    let Some((at, shift)) = events.iter().enumerate().find_map(|(i, e)| match e {
        egui::Event::Key { modifiers, .. } if is_tab_key(e) => Some((i, modifiers.shift)),
        _ => None,
    }) else {
        return false;
    };
    let focused = ctx.memory(|m| m.focused());
    let inside = focused.is_some_and(|f| ring.contains(&f));
    let to = match (inside, shift) {
        (false, false) => first,
        (false, true) => last,
        (true, false) if focused == Some(last) => first,
        (true, true) if focused == Some(first) => last,
        _ => return false,
    };
    events.remove(at);
    ctx.memory_mut(|m| m.request_focus(to));
    true
}

/// [`checkbox`] that is greyed out (and cannot be changed) unless `enabled`.
pub fn checkbox_enabled(
    ui: &mut Ui,
    t: &Tokens,
    value: &mut bool,
    label: &str,
    enabled: bool,
) -> Response {
    let font = fonts::ui(12.5);
    let w = 14.0 + 6.0 + label_width(ui, label, font.clone());
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, mut resp) = ui.allocate_exact_size(vec2(w, 20.0), sense);
    if enabled && toggled(ui, &resp) {
        *value = !*value;
        resp.mark_changed();
    }
    let boxr = Rect::from_min_size(pos2(rect.left(), rect.center().y - 7.0), vec2(14.0, 14.0));
    check_glyph(ui.painter(), boxr, *value, enabled, t);
    if enabled && resp.hovered() {
        ui.painter()
            .rect_stroke(boxr, 3.0, Stroke::new(1.0, t.accent), StrokeKind::Inside);
    }
    paint_access_text(
        ui,
        pos2(boxr.right() + 6.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        font,
        ink(enabled, t),
    );
    if resp.has_focus() {
        focus_ring(ui, rect, t);
    }
    a11y_toggle(&resp, &access_key_parts(label).0, enabled, *value, true);
    resp
}

/// Whether a check box, option button or dialog tab was clicked, or pressed with Space
/// while the keyboard is on it. Enter is not a press there: in a dialog it is the default
/// button (OK), for what the dialog shows (Word).
pub fn toggled(ui: &Ui, resp: &Response) -> bool {
    resp.clicked()
        && !(activated_by_keyboard(ui, resp) && ui.input(|i| i.key_pressed(egui::Key::Enter)))
}

/// A radio button with a label.
pub fn radio(ui: &mut Ui, t: &Tokens, selected: bool, label: &str) -> Response {
    let font = fonts::ui(12.5);
    let w = 14.0 + 6.0 + label_width(ui, label, font.clone());
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 20.0), Sense::click());
    let c = pos2(rect.left() + 7.0, rect.center().y);
    let p = ui.painter();
    p.circle_stroke(
        c,
        6.5,
        Stroke::new(1.0, if resp.hovered() { t.accent } else { t.muted }),
    );
    if selected {
        p.circle_filled(c, 3.5, t.accent);
    }
    paint_access_text(
        ui,
        pos2(rect.left() + 20.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        font,
        t.text,
    );
    if resp.has_focus() {
        focus_ring(ui, rect, t);
    }
    let label = access_key_parts(label).0;
    resp.widget_info(move || {
        egui::WidgetInfo::selected(egui::WidgetType::RadioButton, true, selected, &label)
    });
    resp
}

/// A filled accent button ("Print", "Save", "OK").
pub fn primary_button(ui: &mut Ui, t: &Tokens, label: &str, min_width: f32) -> Response {
    let font = fonts::semibold(13.0);
    let w = (label_width(ui, label, font.clone()) + 28.0).max(min_width);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 30.0), Sense::click());
    let fill = if resp.is_pointer_button_down_on() {
        t.accent_strong
    } else if resp.hovered() {
        blend(t.accent, t.accent_strong, 0.5)
    } else {
        t.accent
    };
    ui.painter().rect_filled(rect, 4.0, fill);
    paint_access_text(
        ui,
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        font,
        t.on_accent,
    );
    if resp.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(2.0),
            5.0,
            Stroke::new(1.5, t.text),
            StrokeKind::Outside,
        );
        mark_focus_shown(ui.ctx(), resp.id);
    }
    a11y_button(&resp, &access_key_parts(label).0, true);
    resp
}

/// An outlined secondary button ("Cancel", "Don't Save").
pub fn secondary_button(ui: &mut Ui, t: &Tokens, label: &str, min_width: f32) -> Response {
    let font = fonts::ui(13.0);
    let w = (label_width(ui, label, font.clone()) + 28.0).max(min_width);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 30.0), Sense::click());
    let fill = if resp.is_pointer_button_down_on() {
        t.pressed
    } else if resp.hovered() {
        t.hover
    } else {
        t.field
    };
    ui.painter().rect_filled(rect, 4.0, fill);
    ui.painter().rect_stroke(
        rect,
        4.0,
        Stroke::new(1.0, t.field_border),
        StrokeKind::Inside,
    );
    paint_access_text(
        ui,
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        font,
        t.text,
    );
    if resp.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(2.0),
            5.0,
            Stroke::new(1.5, t.accent),
            StrokeKind::Outside,
        );
        mark_focus_shown(ui.ctx(), resp.id);
    }
    a11y_button(&resp, &access_key_parts(label).0, true);
    resp
}

/// The runnable items of one open menu (a popup layer), in the order they were drawn.
#[derive(Clone, Default)]
struct MenuNav {
    pass: u64,
    /// This pass's items so far.
    items: Vec<(egui::Id, Rect)>,
    /// The previous pass's items: what this pass's keys move between.
    prev: Vec<(egui::Id, Rect)>,
    /// An item the keyboard just moved to, to scroll into view when it is drawn.
    reveal: Option<egui::Id>,
    /// The menu was opened from the keyboard (a KeyTip): its rows show KeyTips too.
    key_tips: bool,
    /// This pass's row KeyTips so far ([`menu_key_tip`]).
    tips: Vec<(egui::Id, char)>,
    /// The previous pass's: what this pass's letter keys pick.
    prev_tips: Vec<(egui::Id, char)>,
}

/// Keyboard for open menus (Word). Call it for every item of a drop-down or context
/// menu that can run, in drawing order (menu rows, swatches, buttons). With nothing in
/// the menu highlighted, Down, Home or Tab highlights the first item and Up, End or
/// Shift+Tab the last; then the arrows, Tab and Shift+Tab move between the menu's own
/// items, wrapping at either end, and Enter or Space runs the highlighted one. The keys
/// never move the highlight out of the menu onto the ribbon or the page behind it.
pub fn menu_item(ui: &Ui, resp: &Response) {
    if ui.layer_id().order != egui::Order::Foreground
        || !(resp.enabled() && resp.sense.senses_click())
    {
        return;
    }
    let key = egui::Id::new("axentra.menu.nav").with(ui.layer_id());
    let pass = ui.ctx().cumulative_pass_nr();
    let (first, prev, reveal) = ui.data_mut(|d| {
        let nav = d.get_temp_mut_or_default::<MenuNav>(key);
        let first = nav.pass != pass;
        if first {
            if nav.pass + 3 < pass {
                // Not drawn for a while: this is a new opening of the menu.
                nav.key_tips = false;
                nav.tips.clear();
            }
            nav.prev = std::mem::take(&mut nav.items);
            nav.prev_tips = std::mem::take(&mut nav.tips);
            nav.pass = pass;
        }
        nav.items.push((resp.id, resp.rect));
        let reveal = nav.reveal == Some(resp.id);
        if reveal {
            nav.reveal = None;
        }
        (first, first.then(|| nav.prev.clone()), reveal)
    });
    if reveal {
        resp.scroll_to_me(None);
    }
    if resp.has_focus() {
        // The menu handles these keys itself: egui must not move the focus on its own.
        ui.memory_mut(|m| m.set_focus_lock_filter(resp.id, MENU_KEYS));
    }
    if first {
        menu_key_tip_keys(ui, key);
    }
    if first && let Some(target) = menu_nav_target(ui, prev.as_deref().unwrap_or(&[]), resp.id) {
        ui.memory_mut(|m| {
            m.request_focus(target);
            m.move_focus(egui::FocusDirection::None);
        });
        if target == resp.id {
            resp.scroll_to_me(None);
        } else {
            ui.data_mut(|d| d.get_temp_mut_or_default::<MenuNav>(key).reveal = Some(target));
        }
    }
    // A menu opened from the keyboard (a KeyTip) starts with an item highlighted.
    let pending_key = egui::Id::new(MENU_FOCUS);
    if let Some((at, preferred)) = ui.data(|d| d.get_temp::<(u64, Option<egui::Id>)>(pending_key)) {
        if pass > at + 4 {
            ui.data_mut(|d| d.remove::<(u64, Option<egui::Id>)>(pending_key));
        } else if preferred.is_none_or(|p| p == resp.id) {
            ui.data_mut(|d| {
                d.remove::<(u64, Option<egui::Id>)>(pending_key);
                d.get_temp_mut_or_default::<MenuNav>(key).key_tips = true;
            });
            ui.memory_mut(|m| {
                m.request_focus(resp.id);
                // From the next frame on the arrows are the menu's (egui would move the
                // focus with them before this item is drawn again).
                m.set_focus_lock_filter(resp.id, MENU_KEYS);
            });
            resp.scroll_to_me(None);
        }
    }
}

/// A menu opened from the keyboard marks a KeyTip letter on each row (Word's second-level
/// KeyTips: Alt, H, B, then B Bottom Border ...), underlined in the row's text as Word's
/// menus show it. The letter is the first one of the row's words not yet taken in the
/// menu, else any other of its letters. Call after [`menu_item`] with the row's label;
/// returns which character of the shown label (without `&`) to underline.
pub fn menu_key_tip(ui: &Ui, resp: &Response, label: &str) -> Option<usize> {
    if ui.layer_id().order != egui::Order::Foreground
        || !(resp.enabled() && resp.sense.senses_click())
    {
        return None;
    }
    let key = egui::Id::new("axentra.menu.nav").with(ui.layer_id());
    ui.data_mut(|d| {
        let nav = d.get_temp_mut_or_default::<MenuNav>(key);
        if !nav.key_tips {
            return None;
        }
        let chars: Vec<char> = access_key_parts(label).0.chars().collect();
        let starts = (0..chars.len())
            .filter(|&i| chars[i].is_alphanumeric() && (i == 0 || !chars[i - 1].is_alphanumeric()));
        let at = starts
            .chain(0..chars.len())
            .filter(|&i| chars[i].is_ascii_alphanumeric())
            .find(|&i| {
                let c = chars[i].to_ascii_uppercase();
                !nav.tips.iter().any(|(_, t)| *t == c)
            })?;
        nav.tips.push((resp.id, chars[at].to_ascii_uppercase()));
        Some(at)
    })
}

/// Paint `text` at `pos` aligned by `align`, its `underline`-th character underlined (a
/// menu row's KeyTip letter, an access key). Returns the text's rectangle.
pub fn paint_underlined_text(
    ui: &Ui,
    pos: Pos2,
    align: Align2,
    text: &str,
    font: FontId,
    color: Color32,
    underline: Option<usize>,
) -> Rect {
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, color);
    let rect = align.anchor_size(pos, galley.size());
    if let Some(k) = underline {
        let a = galley.pos_from_cursor(egui::text::CCursor::new(k));
        let b = galley.pos_from_cursor(egui::text::CCursor::new(k + 1));
        let y = rect.top() + a.bottom() - 1.0;
        ui.painter().hline(
            (rect.left() + a.left())..=(rect.left() + b.left()),
            y,
            Stroke::new(1.0, color),
        );
    }
    ui.painter().galley(rect.min, galley, color);
    rect
}

/// With a KeyTip menu open, a letter picks its row: the keyboard goes there and the next
/// frame presses Enter on it ([`take_menu_enter`]). Other letters do nothing (Word).
fn menu_key_tip_keys(ui: &Ui, key: egui::Id) {
    let (on, tips) = ui.data(|d| {
        d.get_temp::<MenuNav>(key)
            .map(|n| (n.key_tips, n.prev_tips.clone()))
            .unwrap_or_default()
    });
    if !on || tips.is_empty() {
        return;
    }
    let picked = ui.input_mut(|i| {
        let mut picked = None;
        let mut drop_text = false;
        i.events.retain(|e| match e {
            egui::Event::Key {
                key,
                pressed,
                modifiers,
                ..
            } if !(modifiers.ctrl || modifiers.alt || modifiers.command) => {
                let name = key.name();
                let letter = (name.len() == 1)
                    .then(|| name.chars().next())
                    .flatten()
                    .filter(char::is_ascii_alphanumeric);
                match letter {
                    Some(c) => {
                        if *pressed {
                            picked = picked.or_else(|| {
                                tips.iter()
                                    .find(|(_, t)| *t == c.to_ascii_uppercase())
                                    .map(|(id, _)| *id)
                            });
                            drop_text = true;
                        }
                        false
                    }
                    None => true,
                }
            }
            egui::Event::Text(_) if drop_text => false,
            _ => true,
        });
        picked
    });
    if let Some(id) = picked {
        ui.memory_mut(|m| {
            m.request_focus(id);
            m.move_focus(egui::FocusDirection::None);
        });
        ui.data_mut(|d| d.insert_temp(egui::Id::new(MENU_ENTER), true));
        ui.ctx().request_repaint();
    }
}

/// Temp-data key of [`take_menu_enter`].
const MENU_ENTER: &str = "axentra.menu.enter";

/// Whether a menu row's KeyTip was picked: the shell then adds an Enter to the next
/// frame's input, which runs that row.
pub fn take_menu_enter(ctx: &egui::Context) -> bool {
    ctx.data_mut(|d| d.remove_temp::<bool>(egui::Id::new(MENU_ENTER)))
        .unwrap_or(false)
}

/// Temp-data key of [`focus_menu_on_open`].
const MENU_FOCUS: &str = "axentra.menu.focus_on_open";

/// The next menu drawn (in this pass or the next two) starts with the keyboard on an
/// item, as a menu opened from the keyboard does in Word: `preferred` if it has it (the
/// current style in the Styles gallery), else its first item.
pub fn focus_menu_on_open(ctx: &egui::Context, preferred: Option<egui::Id>) {
    let pass = ctx.cumulative_pass_nr();
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(MENU_FOCUS), (pass, preferred)));
}

/// Whether [`focus_menu_on_open`] is waiting for its menu.
pub fn menu_focus_pending(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<(u64, Option<egui::Id>)>(egui::Id::new(MENU_FOCUS)))
        .is_some()
}

/// The keys a highlighted menu item leaves to the menu ([`menu_item`]), not to egui.
const MENU_KEYS: egui::EventFilter = egui::EventFilter {
    tab: true,
    horizontal_arrows: true,
    vertical_arrows: true,
    escape: false,
};

/// A key that moves the highlight in a menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuKey {
    Up,
    Down,
    Left,
    Right,
    Next,
    Previous,
    Home,
    End,
}

/// Where this pass's key moves the highlight of the menu whose items were `items` last
/// pass (`first` is this pass's first item), consuming the key; `None` leaves it alone.
fn menu_nav_target(ui: &Ui, items: &[(egui::Id, Rect)], first: egui::Id) -> Option<egui::Id> {
    use egui::{Key, Modifiers};
    let focused = ui.memory(|m| m.focused());
    let in_menu = focused.and_then(|f| items.iter().position(|(id, _)| *id == f));
    if in_menu.is_none()
        && let Some(f) = focused
    {
        // A text box keeps its keys (the font name box with its list open, the
        // Search box with its results), and so does another open menu (a submenu).
        let text_box = egui::text_edit::TextEditState::load(ui.ctx(), f).is_some();
        let other_menu = ui
            .ctx()
            .read_response(f)
            .is_some_and(|r| r.layer_id.order == egui::Order::Foreground);
        if text_box || other_menu {
            return None;
        }
    }
    let pressed = ui.input_mut(|i| {
        let mut take = |m: Modifiers, k: Key| i.consume_key(m, k);
        [
            (Modifiers::NONE, Key::ArrowDown, MenuKey::Down),
            (Modifiers::NONE, Key::ArrowUp, MenuKey::Up),
            (Modifiers::NONE, Key::ArrowLeft, MenuKey::Left),
            (Modifiers::NONE, Key::ArrowRight, MenuKey::Right),
            (Modifiers::NONE, Key::Tab, MenuKey::Next),
            (Modifiers::SHIFT, Key::Tab, MenuKey::Previous),
            (Modifiers::NONE, Key::Home, MenuKey::Home),
            (Modifiers::NONE, Key::End, MenuKey::End),
        ]
        .into_iter()
        .filter(|&(m, k, mk)| {
            // Left/Right only act inside the menu (they belong to the page or the ribbon
            // otherwise). Tab and Shift+Tab always stay in an open menu: from outside it
            // they go to its first or last item, never on to the controls behind it (the
            // title bar's caption buttons among them).
            let inside_only = matches!(mk, MenuKey::Left | MenuKey::Right);
            (in_menu.is_some() || !inside_only) && take(m, k)
        })
        .map(|(_, _, mk)| mk)
        .last()
    })?;
    let last = items.last().map_or(first, |(id, _)| *id);
    let Some(cur) = in_menu else {
        return Some(match pressed {
            MenuKey::Up | MenuKey::End | MenuKey::Previous => last,
            _ => first,
        });
    };
    let n = items.len();
    Some(match pressed {
        MenuKey::Home => items[0].0,
        MenuKey::End => last,
        MenuKey::Next => items[(cur + 1) % n].0,
        MenuKey::Previous => items[(cur + n - 1) % n].0,
        dir => match nearest_in_direction(items, cur, dir) {
            Some(i) => items[i].0,
            // Past either end the highlight wraps round (Word).
            None => match dir {
                MenuKey::Down => items[0].0,
                MenuKey::Up => last,
                _ => items[cur].0,
            },
        },
    })
}

/// The item nearest to `items[cur]` in `dir` (rows below or above; swatches in a grid).
fn nearest_in_direction(items: &[(egui::Id, Rect)], cur: usize, dir: MenuKey) -> Option<usize> {
    let from = items[cur].1;
    let overlap =
        |a: egui::Rangef, b: egui::Rangef| a.intersection(b).span() >= 0.5 * a.span().min(b.span());
    items
        .iter()
        .enumerate()
        .filter(|&(i, _)| i != cur)
        .filter_map(|(i, (_, r))| {
            let (ahead, along, across) = match dir {
                MenuKey::Down => (r.center().y - from.center().y, r.x_range(), from.x_range()),
                MenuKey::Up => (from.center().y - r.center().y, r.x_range(), from.x_range()),
                MenuKey::Right => (r.center().x - from.center().x, r.y_range(), from.y_range()),
                MenuKey::Left => (from.center().x - r.center().x, r.y_range(), from.y_range()),
                _ => return None,
            };
            if ahead < 1.0 {
                return None;
            }
            let sideways = if overlap(along, across) {
                0.0
            } else {
                (along.center() - across.center()).abs()
            };
            // Left and Right stay on the same row of a grid.
            if matches!(dir, MenuKey::Left | MenuKey::Right) && sideways > 0.0 {
                return None;
            }
            Some((i, ahead + 4.0 * sideways))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(i, _)| i)
}

/// Whether a menu row was run from the keyboard (Enter or Space on the highlighted row):
/// the menu then closes as it does for a click.
pub fn activated_by_keyboard(ui: &Ui, resp: &Response) -> bool {
    resp.clicked() && !ui.input(|i| i.pointer.any_click())
}

/// One row in a drop-down menu: icon/check column, label, optional shortcut and submenu
/// arrow. Returns the click response.
#[allow(clippy::too_many_arguments)]
pub fn menu_row(
    ui: &mut Ui,
    icons: &mut IconCache,
    t: &Tokens,
    icon: Option<&str>,
    label: &str,
    checked: bool,
    shortcut: Option<&str>,
    enabled: bool,
) -> Response {
    let font = fonts::ui(12.5);
    let label_w = text_width(ui, label, font.clone());
    let short_w = shortcut.map_or(0.0, |s| text_width(ui, s, font.clone()) + 24.0);
    let w = fill_width(ui, 32.0 + label_w + short_w + 16.0);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 26.0), sense);
    menu_item(ui, &resp);
    if activated_by_keyboard(ui, &resp) {
        ui.close();
    }
    let tip = menu_key_tip(ui, &resp, label);
    if enabled && (resp.hovered() || resp.has_focus()) {
        ui.painter()
            .rect_filled(rect.shrink2(vec2(2.0, 1.0)), 4.0, t.menu_hover);
    }
    if resp.has_focus() {
        mark_focus_shown(ui.ctx(), resp.id);
    }
    let icon_rect =
        Rect::from_center_size(pos2(rect.left() + 16.0, rect.center().y), vec2(20.0, 20.0));
    if checked {
        ui.painter()
            .rect_filled(icon_rect.shrink(1.0), 3.0, t.checked);
        ui.painter().rect_stroke(
            icon_rect.shrink(1.0),
            3.0,
            Stroke::new(1.0, t.checked_border),
            StrokeKind::Inside,
        );
    }
    match icon {
        Some(name) => {
            icons.paint(ui, icon_rect, name, 16.0, ink(enabled, t), t.accent);
        }
        None if checked => {
            icons.paint(ui, icon_rect, "checkmark", 14.0, ink(enabled, t), t.accent);
        }
        None => {}
    }
    paint_underlined_text(
        ui,
        pos2(rect.left() + 32.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        font.clone(),
        ink(enabled, t),
        tip,
    );
    if let Some(s) = shortcut {
        ui.painter().text(
            pos2(rect.right() - 12.0, rect.center().y),
            Align2::RIGHT_CENTER,
            s,
            font,
            t.muted,
        );
    }
    if checked {
        a11y_toggle(&resp, label, enabled, true, false);
    } else {
        a11y_button(&resp, label, enabled);
    }
    resp
}

/// A muted section heading inside a menu ("Theme Colors").
pub fn menu_header(ui: &mut Ui, t: &Tokens, text: &str) {
    let natural = text_width(ui, text, fonts::semibold(12.0)) + 24.0;
    let (rect, _) = ui.allocate_exact_size(
        vec2(fill_width(ui, natural.max(120.0)), 24.0),
        Sense::hover(),
    );
    ui.painter()
        .rect_filled(rect.shrink2(vec2(2.0, 1.0)), 2.0, t.panel);
    ui.painter().text(
        pos2(rect.left() + 8.0, rect.center().y),
        Align2::LEFT_CENTER,
        text,
        fonts::semibold(12.0),
        t.text,
    );
}

/// A thin horizontal separator inside a menu.
pub fn menu_separator(ui: &mut Ui, t: &Tokens) {
    let (rect, _) = ui.allocate_exact_size(vec2(fill_width(ui, 60.0), 7.0), Sense::hover());
    ui.painter().hline(
        rect.x_range().shrink(6.0),
        rect.center().y,
        Stroke::new(1.0, t.divider),
    );
}

/// Width for a full-width menu row: the natural width during a popup's sizing pass (so
/// the popup takes the width of its widest row), else the full available width.
pub fn fill_width(ui: &Ui, natural: f32) -> f32 {
    if ui.is_sizing_pass() {
        natural
    } else {
        natural.max(ui.available_width())
    }
}

/// The dialog-launcher glyph (↘ in a corner bracket).
pub fn launcher_glyph(painter: &egui::Painter, rect: Rect, color: Color32) {
    let s = Stroke::new(1.0, color);
    let r = Rect::from_center_size(rect.center(), vec2(8.0, 8.0));
    painter.line_segment([r.left_top(), r.left_bottom()], s);
    painter.line_segment([r.left_top(), r.right_top()], s);
    painter.line_segment([r.left_top() + vec2(2.5, 2.5), r.right_bottom()], s);
    painter.line_segment([r.right_bottom(), r.right_bottom() + vec2(-3.5, 0.0)], s);
    painter.line_segment([r.right_bottom(), r.right_bottom() + vec2(0.0, -3.5)], s);
}

/// Mix two colours (`f` = 0 gives `a`).
pub fn blend(a: Color32, b: Color32, f: f32) -> Color32 {
    let f = f.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| (f32::from(x) * (1.0 - f) + f32::from(y) * f).round() as u8;
    Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}

/// `0xRRGGBB` as a colour.
pub fn rgb(v: u32) -> Color32 {
    crate::theme::hex(v)
}

/// A colour swatch with hover outline.
pub fn swatch(
    ui: &mut Ui,
    t: &Tokens,
    id: egui::Id,
    rect: Rect,
    color: Color32,
    tooltip: &str,
) -> Response {
    let resp = ui.interact(rect, id, Sense::click());
    menu_item(ui, &resp);
    if activated_by_keyboard(ui, &resp) {
        ui.close();
    }
    ui.painter().rect_filled(rect, 0.0, color);
    let edge = if t.dark {
        Color32::from_white_alpha(40)
    } else {
        Color32::from_black_alpha(36)
    };
    ui.painter()
        .rect_stroke(rect, 0.0, Stroke::new(1.0, edge), StrokeKind::Inside);
    if resp.has_focus() {
        mark_focus_shown(ui.ctx(), resp.id);
    }
    if resp.hovered() || resp.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(1.0),
            0.0,
            Stroke::new(1.0, t.text),
            StrokeKind::Outside,
        );
        ui.painter().rect_stroke(
            rect,
            0.0,
            Stroke::new(1.0, Color32::WHITE),
            StrokeKind::Inside,
        );
    }
    a11y_button(&resp, tooltip, true);
    resp.on_hover_text(tooltip)
}

/// A rounded frame for text boxes.
pub fn field_frame(ui: &Ui, rect: Rect, focused: bool, hovered: bool, t: &Tokens) {
    ui.painter().rect_filled(rect, 4.0, t.field);
    let stroke = if focused {
        Stroke::new(1.0, t.accent)
    } else if hovered {
        Stroke::new(1.0, t.muted)
    } else {
        Stroke::new(1.0, t.field_border)
    };
    ui.painter()
        .rect_stroke(rect, 4.0, stroke, StrokeKind::Inside);
    if focused {
        let line = Rect::from_min_max(
            pos2(rect.left() + 1.0, rect.bottom() - 2.0),
            pos2(rect.right() - 1.0, rect.bottom() - 1.0),
        );
        ui.painter().rect_filled(line, 0.0, t.accent);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The collapsed ribbon over the page: a drop-down opened from it with a quick click
    /// (press and release in one frame) is drawn over it, the second time too.
    #[test]
    fn a_surface_on_the_popup_level_stays_under_its_drop_downs() {
        for keep in [false, true] {
            let ctx = egui::Context::default();
            let button = egui::Id::new("test.button");
            let popup = button.with("popup");
            // The surface comes and goes (the collapsed ribbon is shown again by each
            // click on a tab).
            let frame = |events: Vec<egui::Event>, visible: bool| {
                let raw = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
                    events,
                    ..Default::default()
                };
                let mut out = ctx.run_ui(raw, |ui| {
                    if !visible {
                        return;
                    }
                    let shown = egui::Area::new(egui::Id::new("test.surface"))
                        .order(egui::Order::Foreground)
                        .fixed_pos(pos2(0.0, 40.0))
                        .show(ui.ctx(), |ui| {
                            let (r, _) = ui.allocate_exact_size(vec2(400.0, 100.0), Sense::hover());
                            let b = ui.interact(
                                Rect::from_min_size(r.min + vec2(20.0, 20.0), vec2(30.0, 20.0)),
                                button,
                                Sense::click(),
                            );
                            // A click on it opens the menu (and closes it again).
                            egui::Popup::menu(&b).show(|ui| {
                                ui.allocate_exact_size(vec2(200.0, 150.0), Sense::hover());
                            });
                        });
                    if keep {
                        keep_under_popups(ui.ctx(), shown.response.layer_id);
                    }
                });
                out.textures_delta.clear();
            };
            let at = pos2(35.0, 70.0);
            let press = |pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            let mut on_top = Vec::new();
            for _ in 0..2 {
                frame(vec![], true);
                frame(vec![egui::Event::PointerMoved(at)], true);
                frame(vec![press(true), press(false)], true);
                frame(vec![], true);
                frame(vec![], true);
                assert!(egui::Popup::is_id_open(&ctx, popup));
                // Inside both: just under the button.
                on_top.push(ctx.layer_id_at(pos2(40.0, 95.0)).map(|l| l.id) == Some(popup));
                egui::Popup::close_all(&ctx);
                frame(vec![], false);
                frame(vec![], false);
            }
            if keep {
                assert_eq!(on_top, [true, true], "the drop-down is on top each time");
            } else {
                assert_eq!(on_top, [true, false], "egui alone hides it the second time");
            }
        }
    }

    #[test]
    fn menus_take_the_arrow_keys_and_enter() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let mut icons = IconCache::default();
        let t = Tokens::for_dark(false);
        let popup = egui::Id::new("test.menu");
        egui::Popup::open_id(&ctx, popup);
        let key = |k: egui::Key| egui::Event::Key {
            key: k,
            physical_key: Some(k),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let mut run = |events: Vec<egui::Event>| {
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
                events,
                ..Default::default()
            };
            let mut clicked = Vec::new();
            let mut focused = None;
            let mut behind_focused = false;
            let mut out = ctx.run_ui(raw, |ui| {
                // A ribbon button behind the menu, right next to its rows: egui's own
                // arrow-key focus moves would jump to it.
                let behind = ui.put(
                    Rect::from_min_size(pos2(250.0, 30.0), vec2(80.0, 30.0)),
                    egui::Button::new("Replace"),
                );
                behind_focused = behind.has_focus();
                egui::Popup::new(
                    popup,
                    ui.ctx().clone(),
                    egui::PopupAnchor::Position(pos2(10.0, 10.0)),
                    ui.layer_id(),
                )
                .kind(egui::PopupKind::Menu)
                .show(|ui| {
                    for (i, (label, enabled)) in [
                        ("Cut", false),
                        ("Bottom Border", true),
                        ("Top Border", true),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        let r = menu_row(ui, &mut icons, t, None, label, false, None, enabled);
                        if r.has_focus() {
                            focused = Some(i);
                        }
                        if r.clicked() {
                            clicked.push(i);
                        }
                    }
                });
            });
            out.textures_delta.clear();
            assert!(!behind_focused, "the arrows left the menu");
            (focused, clicked)
        };
        run(vec![]);
        run(vec![]);
        // Down: the first row that can run takes the highlight (not the disabled one).
        run(vec![key(egui::Key::ArrowDown)]);
        assert_eq!(run(vec![]).0, Some(1));
        // Down again: the next row.
        run(vec![key(egui::Key::ArrowDown)]);
        assert_eq!(run(vec![]).0, Some(2));
        // Past the last row the highlight wraps to the first one that can run, and Up
        // from there wraps back to the last (Word); it never leaves the menu.
        run(vec![key(egui::Key::ArrowDown)]);
        assert_eq!(run(vec![]).0, Some(1));
        run(vec![key(egui::Key::ArrowUp)]);
        assert_eq!(run(vec![]).0, Some(2));
        for k in [egui::Key::ArrowRight, egui::Key::ArrowLeft] {
            run(vec![key(k)]);
            assert_eq!(run(vec![]).0, Some(2));
        }
        // Tab moves like Down.
        run(vec![key(egui::Key::Tab)]);
        assert_eq!(run(vec![]).0, Some(1));
        run(vec![key(egui::Key::Tab)]);
        assert_eq!(run(vec![]).0, Some(2));
        // Enter runs it and closes the menu.
        let (_, clicked) = run(vec![key(egui::Key::Enter)]);
        assert_eq!(clicked, vec![2]);
        run(vec![]);
        assert!(!egui::Popup::is_id_open(&ctx, popup));
    }

    #[test]
    fn up_in_a_fresh_menu_starts_at_the_last_item() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let mut icons = IconCache::default();
        let t = Tokens::for_dark(false);
        let popup = egui::Id::new("test.menu.up");
        egui::Popup::open_id(&ctx, popup);
        let mut run = |events: Vec<egui::Event>| {
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 600.0))),
                events,
                ..Default::default()
            };
            let mut focused = None;
            let mut out = ctx.run_ui(raw, |ui| {
                egui::Popup::new(
                    popup,
                    ui.ctx().clone(),
                    egui::PopupAnchor::Position(pos2(10.0, 10.0)),
                    ui.layer_id(),
                )
                .kind(egui::PopupKind::Menu)
                .show(|ui| {
                    for (i, label) in ["Editing", "Viewing"].into_iter().enumerate() {
                        let r = menu_row(ui, &mut icons, t, None, label, false, None, true);
                        if r.has_focus() {
                            focused = Some(i);
                        }
                    }
                });
            });
            out.textures_delta.clear();
            focused
        };
        run(vec![]);
        run(vec![]);
        run(vec![egui::Event::Key {
            key: egui::Key::ArrowUp,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert_eq!(run(vec![]), Some(1));
    }

    #[test]
    fn access_keys_are_marked_with_an_ampersand() {
        assert_eq!(
            access_key_parts("Fi&nd what:"),
            ("Find what:".to_owned(), Some(2))
        );
        assert_eq!(access_key_parts("&Yes"), ("Yes".to_owned(), Some(0)));
        assert_eq!(
            access_key_parts("Do&n't Save"),
            ("Don't Save".to_owned(), Some(2))
        );
        assert_eq!(
            access_key_parts("<< &Less"),
            ("<< Less".to_owned(), Some(3))
        );
        assert_eq!(
            access_key_parts("Header & Footer"),
            ("Header & Footer".to_owned(), None)
        );
        assert_eq!(access_key_parts("R&&D"), ("R&D".to_owned(), None));
        assert_eq!(access_key_parts("Cancel"), ("Cancel".to_owned(), None));
        // The underline shows while Alt is held, and only then.
        let ctx = egui::Context::default();
        let mut shown = Vec::new();
        for alt in [false, true] {
            let m = if alt {
                egui::Modifiers::ALT
            } else {
                egui::Modifiers::NONE
            };
            let raw = egui::RawInput {
                events: vec![egui::Event::ModifiersChanged(m)],
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| shown.push(show_access_keys(ui.ctx())));
            out.textures_delta.clear();
        }
        assert_eq!(shown, [false, true]);
    }

    #[test]
    fn notes_too_long_for_the_status_bar_end_in_an_ellipsis() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let msg = "P1-legacy-pid1 could not be opened yet: another window is opening a recovered document. Try again in a moment.";
        let mut got = Vec::new();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            for w in [200.0, 2000.0] {
                let (g, cut) =
                    crate::statusbar::fit_note(ui, msg, fonts::ui(12.0), w, Color32::WHITE);
                got.push((g.text().to_owned(), g.size().x, cut));
            }
        });
        out.textures_delta.clear();
        let (_, width, cut) = &got[0];
        assert!(*cut, "cut off, with egui's \u{2026}");
        assert!(*width <= 200.5, "{width}");
        let (full, _, cut) = &got[1];
        assert!(!cut);
        assert_eq!(full, msg);
    }

    #[test]
    fn blend_endpoints() {
        assert_eq!(blend(Color32::BLACK, Color32::WHITE, 0.0), Color32::BLACK);
        assert_eq!(blend(Color32::BLACK, Color32::WHITE, 1.0), Color32::WHITE);
        assert_eq!(
            blend(Color32::BLACK, Color32::WHITE, 0.5),
            Color32::from_rgb(128, 128, 128)
        );
    }
}
