//! The status bar (research/word-features.md §1.6): Page X of Y, word count, proofing
//! book, language and optional items on the left; Focus, view shortcuts, the zoom slider
//! (10–500 %, 100 % in the middle) and the zoom percentage on the right. Right-click opens
//! "Customize Status Bar".

use eframe::egui::{
    self, Align2, Id, Popup, PopupCloseBehavior, Rect, Sense, Stroke, Ui, pos2, vec2,
};

use crate::command::{AppCommand, ViewMode, ZoomCommand};
use crate::fonts;
use crate::host::{DocStatus, ProofingStatus, ViewState};
use crate::icons::IconCache;
use crate::settings::StatusBarSettings;
use crate::theme::Tokens;
use crate::ui_kit::{self, a11y_button, a11y_toggle, paint_state, screen_tip, text_width};

/// Status bar height.
pub const STATUS_HEIGHT: f32 = 26.0;

/// Map a zoom percentage to the slider position (0..1): 10–100 % fills the left half and
/// 100–500 % the right half, as in Word.
pub fn zoom_to_slider(percent: f32) -> f32 {
    let p = percent.clamp(10.0, 500.0);
    if p <= 100.0 {
        (p - 10.0) / 90.0 * 0.5
    } else {
        0.5 + (p - 100.0) / 400.0 * 0.5
    }
}

/// Inverse of [`zoom_to_slider`], snapping to 100 % near the centre tick.
pub fn slider_to_zoom(pos: f32) -> u16 {
    let pos = pos.clamp(0.0, 1.0);
    if (pos - 0.5).abs() < 0.015 {
        return 100;
    }
    let p = if pos <= 0.5 {
        10.0 + pos / 0.5 * 90.0
    } else {
        100.0 + (pos - 0.5) / 0.5 * 400.0
    };
    p.round().clamp(10.0, 500.0) as u16
}

/// Group thousands like Word ("1,234").
pub fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// "0 words", "1 word", "56 of 1,234 words".
pub fn word_count_text(words: u64, selected: Option<u64>) -> String {
    let unit = if words == 1 && selected.is_none() {
        "word"
    } else {
        "words"
    };
    match selected {
        Some(sel) => format!("{} of {} {unit}", thousands(sel), thousands(words)),
        None => format!("{} {unit}", thousands(words)),
    }
}

/// What the status bar reads in one frame.
pub struct StatusCx<'a> {
    pub tokens: &'a Tokens,
    pub icons: &'a mut IconCache,
    pub status: &'a DocStatus,
    pub view: &'a ViewState,
    pub items: &'a mut StatusBarSettings,
    pub settings_changed: &'a mut bool,
    /// A transient shell message ("Saved", "Opening ...").
    pub message: Option<&'a str>,
    pub track_changes: bool,
    pub supports: &'a dyn Fn(&AppCommand) -> bool,
    pub out: &'a mut Vec<AppCommand>,
}

/// Paint the status bar into `ui`'s rect.
pub fn show(ui: &mut Ui, cx: &mut StatusCx) {
    let t = cx.tokens;
    let rect = ui.max_rect();
    ui.painter().rect_filled(rect, 0.0, t.status_bar);
    ui.painter().hline(
        rect.x_range(),
        rect.top() + 0.5,
        Stroke::new(1.0, t.divider),
    );
    // The bar's background only takes the right-click (Customize Status Bar); it is no
    // keyboard control.
    let bg = ui.interact(rect, Id::new("statusbar.bg"), Sense::CLICK);
    customize_menu(&bg, cx);

    let font = fonts::ui(12.0);
    let cy = rect.center().y;
    let mut x = rect.left() + 8.0;
    let s = cx.status;
    let items = cx.items.clone();

    if items.page_number {
        text_item(
            ui,
            cx,
            &mut x,
            rect,
            format!("Page {} of {}", s.page, s.pages),
            "Page number in document. Click to open the Navigation pane.",
            Some(AppCommand::ToggleNavigationPane),
        );
    }
    if items.section {
        text_item(
            ui,
            cx,
            &mut x,
            rect,
            format!("Section: {}", s.section),
            "Section number of the cursor position.",
            Some(AppCommand::GoTo),
        );
    }
    if items.line_number {
        text_item(
            ui,
            cx,
            &mut x,
            rect,
            format!("Line: {}", s.line),
            "Line number of the cursor position.",
            Some(AppCommand::GoTo),
        );
    }
    if items.column {
        text_item(
            ui,
            cx,
            &mut x,
            rect,
            format!("Column: {}", s.column),
            "Column of the cursor position.",
            None,
        );
    }
    if items.word_count {
        text_item(
            ui,
            cx,
            &mut x,
            rect,
            word_count_text(s.words, s.selection_words),
            "Number of words in the document. Click to open the Word Count dialog.",
            Some(AppCommand::WordCount),
        );
    }
    if items.character_count {
        text_item(
            ui,
            cx,
            &mut x,
            rect,
            format!("{} characters", thousands(s.characters)),
            "Characters (with spaces) in the document.",
            Some(AppCommand::WordCount),
        );
    }
    if items.spelling {
        let r = Rect::from_min_size(pos2(x, rect.top() + 2.0), vec2(28.0, rect.height() - 3.0));
        let resp = ui.interact(r, Id::new("statusbar.proofing"), Sense::click());
        paint_state(ui, r, &resp, false, true, t);
        let icon_r = Rect::from_center_size(r.center(), vec2(16.0, 16.0));
        cx.icons
            .paint(ui, icon_r, "book_open", 16.0, t.text, t.accent);
        let (label, color) = match s.proofing {
            ProofingStatus::NoErrors => ("No proofing errors", t.success),
            ProofingStatus::Errors => (
                "Proofing errors were found. Click to correct them.",
                t.danger,
            ),
            ProofingStatus::Checking => ("Checking...", t.muted),
            ProofingStatus::Off => ("Proofing is off", t.muted),
        };
        let mark = pos2(icon_r.right() - 2.0, icon_r.bottom() - 3.0);
        let p = ui.painter();
        p.circle_filled(mark, 4.5, t.status_bar);
        match s.proofing {
            ProofingStatus::NoErrors => {
                p.line_segment(
                    [mark + vec2(-2.5, 0.0), mark + vec2(-0.8, 1.8)],
                    Stroke::new(1.4, color),
                );
                p.line_segment(
                    [mark + vec2(-0.8, 1.8), mark + vec2(2.8, -2.2)],
                    Stroke::new(1.4, color),
                );
            }
            ProofingStatus::Errors => {
                p.line_segment(
                    [mark + vec2(-2.2, -2.2), mark + vec2(2.2, 2.2)],
                    Stroke::new(1.4, color),
                );
                p.line_segment(
                    [mark + vec2(2.2, -2.2), mark + vec2(-2.2, 2.2)],
                    Stroke::new(1.4, color),
                );
            }
            _ => {
                p.circle_filled(mark, 1.5, color);
            }
        }
        a11y_button(&resp, label, true);
        let resp = screen_tip(resp, "Proofing", Some("F7"), label);
        customize_menu(&resp, cx);
        if resp.clicked() {
            cx.out.push(AppCommand::Spelling);
        }
        x += 30.0;
    }
    if items.language {
        text_item(
            ui,
            cx,
            &mut x,
            rect,
            s.language.clone(),
            "Language of the text. Click to choose the proofing language.",
            Some(AppCommand::LanguageDialog),
        );
    }
    // Track Changes can't be turned on in this build: no status-bar switch for it.
    if items.track_changes && (cx.supports)(&AppCommand::TrackChanges) {
        text_item(
            ui,
            cx,
            &mut x,
            rect,
            format!(
                "Track Changes: {}",
                if cx.track_changes { "On" } else { "Off" }
            ),
            "Turn Track Changes on or off.",
            Some(AppCommand::TrackChanges),
        );
    }
    if items.overtype && s.overtype {
        text_item(
            ui,
            cx,
            &mut x,
            rect,
            "Overtype".into(),
            "Typing replaces the characters after the cursor.",
            None,
        );
    }
    let message_left = x + 8.0;

    // Right side, laid out right to left.
    let mut right = rect.right() - 8.0;
    let view = cx.view;
    if items.zoom {
        let label = format!("{}%", view.zoom_percent());
        let w = text_width(ui, "500%", font.clone()) + 14.0;
        let r = Rect::from_min_size(
            pos2(right - w, rect.top() + 2.0),
            vec2(w, rect.height() - 3.0),
        );
        let resp = ui.interact(r, Id::new("statusbar.zoom-percent"), Sense::click());
        paint_state(ui, r, &resp, false, true, t);
        ui.painter().text(
            r.center(),
            Align2::CENTER_CENTER,
            &label,
            font.clone(),
            t.text,
        );
        a11y_button(&resp, &format!("Zoom {label}"), true);
        if screen_tip(
            resp,
            "Zoom",
            None,
            "Zoom level. Click to open the Zoom dialog.",
        )
        .clicked()
        {
            cx.out.push(AppCommand::ZoomDialog);
        }
        right = r.left() - 2.0;
    }
    if items.zoom_slider {
        // + button, slider, - button.
        let plus = Rect::from_min_size(pos2(right - 20.0, cy - 9.0), vec2(20.0, 18.0));
        let resp = ui.interact(plus, Id::new("statusbar.zoom-in"), Sense::click());
        paint_state(ui, plus, &resp, false, true, t);
        ui.painter().hline(
            (plus.center().x - 4.5)..=(plus.center().x + 4.5),
            cy,
            Stroke::new(1.2, t.text),
        );
        ui.painter().vline(
            plus.center().x,
            (cy - 4.5)..=(cy + 4.5),
            Stroke::new(1.2, t.text),
        );
        a11y_button(&resp, "Zoom In", true);
        if screen_tip(resp, "Zoom In", Some("Ctrl+Plus"), "").clicked() {
            cx.out.push(AppCommand::Zoom(ZoomCommand::In));
        }
        let track_w = 104.0;
        let track = Rect::from_min_size(
            pos2(plus.left() - 4.0 - track_w, cy - 8.0),
            vec2(track_w, 16.0),
        );
        // A pointer control: the keyboard zooms with Zoom In/Out and the Zoom box.
        let resp = ui.interact(
            track,
            Id::new("statusbar.zoom-slider"),
            Sense::CLICK | Sense::DRAG,
        );
        ui.painter()
            .hline(track.x_range(), cy, Stroke::new(1.0, t.muted));
        ui.painter().vline(
            track.center().x,
            (cy - 4.0)..=(cy + 4.0),
            Stroke::new(1.0, t.muted),
        );
        let pos = zoom_to_slider(f32::from(view.zoom_percent()));
        let thumb = Rect::from_center_size(
            pos2(track.left() + pos * track.width(), cy),
            vec2(6.0, 14.0),
        );
        ui.painter().rect_filled(
            thumb,
            2.0,
            if resp.hovered() || resp.dragged() {
                t.accent
            } else {
                t.text
            },
        );
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Slider, true, "Zoom"));
        if (resp.dragged() || resp.clicked())
            && let Some(p) = resp.interact_pointer_pos()
        {
            let z = slider_to_zoom((p.x - track.left()) / track.width());
            if z != view.zoom_percent() {
                cx.out.push(AppCommand::Zoom(ZoomCommand::Percent(z)));
            }
        }
        let minus = Rect::from_min_size(pos2(track.left() - 24.0, cy - 9.0), vec2(20.0, 18.0));
        let resp = ui.interact(minus, Id::new("statusbar.zoom-out"), Sense::click());
        paint_state(ui, minus, &resp, false, true, t);
        ui.painter().hline(
            (minus.center().x - 4.5)..=(minus.center().x + 4.5),
            cy,
            Stroke::new(1.2, t.text),
        );
        a11y_button(&resp, "Zoom Out", true);
        if screen_tip(resp, "Zoom Out", Some("Ctrl+Minus"), "").clicked() {
            cx.out.push(AppCommand::Zoom(ZoomCommand::Out));
        }
        right = minus.left() - 8.0;
    }
    if items.view_shortcuts {
        for (mode, icon, label) in [
            (ViewMode::WebLayout, "globe", "Web Layout"),
            (ViewMode::PrintLayout, "document_one_page", "Print Layout"),
            (ViewMode::ReadMode, "immersive_reader", "Read Mode"),
        ] {
            let cmd = AppCommand::SetView(mode);
            if !(cx.supports)(&cmd) {
                continue;
            }
            let r = Rect::from_min_size(
                pos2(right - 26.0, rect.top() + 2.0),
                vec2(26.0, rect.height() - 3.0),
            );
            let resp = ui_kit::icon_button(
                ui,
                cx.icons,
                t,
                Id::new(("statusbar.view", label)),
                r,
                icon,
                16.0,
                label,
                view.mode == mode,
                true,
            );
            if screen_tip(resp, label, None, "").clicked() {
                cx.out.push(cmd);
            }
            right = r.left() - 1.0;
        }
        right -= 6.0;
    }
    if items.focus && (cx.supports)(&AppCommand::Focus) {
        let label = "Focus";
        let w = 16.0 + 6.0 + text_width(ui, label, font.clone()) + 12.0;
        let r = Rect::from_min_size(
            pos2(right - w, rect.top() + 2.0),
            vec2(w, rect.height() - 3.0),
        );
        right = r.left() - 2.0;
        let resp = ui.interact(r, Id::new("statusbar.focus"), Sense::click());
        paint_state(ui, r, &resp, view.focus_mode, true, t);
        cx.icons.paint(
            ui,
            Rect::from_center_size(pos2(r.left() + 13.0, cy), vec2(16.0, 16.0)),
            "focus_mode",
            16.0,
            t.text,
            t.accent,
        );
        ui.painter().text(
            pos2(r.left() + 25.0, cy),
            Align2::LEFT_CENTER,
            label,
            font,
            t.text,
        );
        a11y_toggle(&resp, label, true, view.focus_mode, false);
        if screen_tip(
            resp,
            label,
            None,
            "Remove distractions and focus on your document.",
        )
        .clicked()
        {
            cx.out.push(AppCommand::Focus);
        }
    }

    // The note in the space left between the two sides, cut off with "…" when it does
    // not fit (the whole note shows when the pointer rests on it).
    if let Some(msg) = cx.message.or(s.message.as_deref()) {
        let r = Rect::from_min_max(
            pos2(message_left, rect.top()),
            pos2(right - 8.0, rect.bottom()),
        );
        if r.width() > 24.0 {
            let (galley, cut) = fit_note(ui, msg, fonts::ui(12.0), r.width(), t.muted);
            ui.painter().with_clip_rect(r).galley(
                pos2(r.left(), cy - galley.size().y / 2.0),
                galley,
                t.muted,
            );
            if cut {
                let _ = ui
                    .interact(r, Id::new("statusbar.message"), Sense::hover())
                    .on_hover_text(msg);
            }
        }
    }
}

/// `msg` on one line no wider than `width`, ending in "…" when it had to be cut. Returns
/// the galley and whether it was cut.
pub fn fit_note(
    ui: &Ui,
    msg: &str,
    font: egui::FontId,
    width: f32,
    color: egui::Color32,
) -> (std::sync::Arc<egui::Galley>, bool) {
    let mut job = egui::text::LayoutJob::simple_singleline(msg.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping {
        max_width: width,
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('\u{2026}'),
    };
    let galley = ui.painter().layout_job(job);
    let cut = galley.elided;
    (galley, cut)
}

/// One clickable text item on the left side.
fn text_item(
    ui: &mut Ui,
    cx: &mut StatusCx,
    x: &mut f32,
    rect: Rect,
    label: String,
    tip: &str,
    command: Option<AppCommand>,
) {
    let t = cx.tokens;
    let font = fonts::ui(12.0);
    let w = text_width(ui, &label, font.clone()) + 14.0;
    let r = Rect::from_min_size(pos2(*x, rect.top() + 2.0), vec2(w, rect.height() - 3.0));
    let clickable = command.as_ref().is_some_and(|c| (cx.supports)(c));
    let resp = ui.interact(
        r,
        Id::new(("statusbar.item", label.as_str())),
        if clickable {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    paint_state(ui, r, &resp, false, clickable, t);
    ui.painter()
        .text(r.center(), Align2::CENTER_CENTER, &label, font, t.text);
    a11y_button(&resp, &label, clickable);
    let resp = screen_tip(resp, &label, None, tip);
    customize_menu(&resp, cx);
    if resp.clicked()
        && let Some(c) = command
    {
        cx.out.push(c);
    }
    *x += w + 2.0;
}

fn customize_menu(resp: &egui::Response, cx: &mut StatusCx) {
    let t = cx.tokens;
    Popup::context_menu(resp)
        .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
        .show(|ui| {
            ui.set_min_width(260.0);
            ui_kit::menu_header(ui, t, "Customize Status Bar");
            let s = cx.status;
            let tracking = (cx.supports)(&AppCommand::TrackChanges);
            let i = &mut *cx.items;
            let rows: [(&str, String, &mut bool); 13] = [
                ("Section", s.section.to_string(), &mut i.section),
                (
                    "Page Number",
                    format!("{} of {}", s.page, s.pages),
                    &mut i.page_number,
                ),
                ("Line Number", s.line.to_string(), &mut i.line_number),
                ("Column", s.column.to_string(), &mut i.column),
                ("Word Count", thousands(s.words), &mut i.word_count),
                (
                    "Character Count (with spaces)",
                    thousands(s.characters),
                    &mut i.character_count,
                ),
                ("Spelling and Grammar Check", String::new(), &mut i.spelling),
                ("Language", s.language.clone(), &mut i.language),
                (
                    "Track Changes",
                    if cx.track_changes {
                        "On".into()
                    } else {
                        "Off".into()
                    },
                    &mut i.track_changes,
                ),
                (
                    "Overtype",
                    if s.overtype {
                        "Overtype".into()
                    } else {
                        "Insert".into()
                    },
                    &mut i.overtype,
                ),
                ("Focus", String::new(), &mut i.focus),
                ("View Shortcuts", String::new(), &mut i.view_shortcuts),
                ("Zoom Slider", String::new(), &mut i.zoom_slider),
            ];
            for (label, value, flag) in rows {
                // Overtype mode is not built: no Insert/Overtype indicator to offer.
                if (label == "Track Changes" && !tracking) || label == "Overtype" {
                    continue;
                }
                let shortcut = (!value.is_empty()).then_some(value);
                if ui_kit::menu_row(
                    ui,
                    cx.icons,
                    t,
                    None,
                    label,
                    *flag,
                    shortcut.as_deref(),
                    true,
                )
                .clicked()
                {
                    *flag = !*flag;
                    *cx.settings_changed = true;
                }
            }
            if ui_kit::menu_row(
                ui,
                cx.icons,
                t,
                None,
                "Zoom",
                i.zoom,
                Some(&format!("{}%", cx.view.zoom_percent())),
                true,
            )
            .clicked()
            {
                i.zoom = !i.zoom;
                *cx.settings_changed = true;
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slider_maps_halves_like_word() {
        assert!((zoom_to_slider(100.0) - 0.5).abs() < 1e-6);
        assert_eq!(zoom_to_slider(10.0), 0.0);
        assert_eq!(zoom_to_slider(500.0), 1.0);
        assert!((zoom_to_slider(55.0) - 0.25).abs() < 1e-6);
        assert!((zoom_to_slider(300.0) - 0.75).abs() < 1e-6);
        assert_eq!(slider_to_zoom(0.5), 100);
        assert_eq!(slider_to_zoom(0.505), 100, "snaps to 100%");
        assert_eq!(slider_to_zoom(0.0), 10);
        assert_eq!(slider_to_zoom(1.0), 500);
        assert_eq!(slider_to_zoom(0.75), 300);
        for p in [10u16, 37, 100, 250, 500] {
            assert_eq!(slider_to_zoom(zoom_to_slider(f32::from(p))), p);
        }
    }

    #[test]
    fn word_counts_read_like_word() {
        assert_eq!(word_count_text(0, None), "0 words");
        assert_eq!(word_count_text(1, None), "1 word");
        assert_eq!(word_count_text(1234, None), "1,234 words");
        assert_eq!(word_count_text(1234, Some(56)), "56 of 1,234 words");
        assert_eq!(thousands(1_234_567), "1,234,567");
        assert_eq!(thousands(999), "999");
    }
}
