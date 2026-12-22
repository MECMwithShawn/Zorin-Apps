//! Word's title bar (research/word-features.md §1.1): app icon, AutoSave switch, Quick
//! Access Toolbar (Save, Undo ▾, Redo, customise ⌄), document name with its saved state,
//! the centred command Search box ("Search (Alt+Q)"), the account badge and the caption
//! buttons. Empty space drags the window; double-click maximises.

use std::path::Path;

use eframe::egui::{
    self, Align2, Color32, Id, Popup, PopupCloseBehavior, Rect, Sense, Stroke, StrokeKind,
    TextureHandle, Ui, pos2, vec2,
};

use crate::command::{AppCommand, BackstagePage};
use crate::fonts;
use crate::host::RibbonState;
use crate::icons::IconCache;
use crate::keymap::Keymap;
use crate::ribbon::RibbonModel;
use crate::ribbon::model::{ColorTarget, ContextKind};
use crate::settings::RibbonSettings;
use crate::theme::Tokens;
use crate::ui_kit::{
    self, Dir, a11y_button, a11y_toggle, chevron, ink, paint_state, screen_tip, text_width,
};
use crate::window_chrome;

/// Title bar height.
pub const TITLE_HEIGHT: f32 = 40.0;
/// Id of the Search box (focused by Alt+Q).
pub const SEARCH_ID: &str = "titlebar.search";

/// What the title bar reads in one frame.
pub struct TitleCx<'a> {
    pub tokens: &'a Tokens,
    pub icons: &'a mut IconCache,
    pub keymap: &'a Keymap,
    pub model: &'a RibbonModel,
    pub state: &'a RibbonState,
    /// Document name ("Document1", "Report (Read-Only)").
    pub title: &'a str,
    /// The file is read-only: no "Saved to this PC" (it can only be saved elsewhere).
    pub read_only: bool,
    pub path: Option<&'a Path>,
    pub dirty: bool,
    pub autosave: bool,
    pub user_name: &'a str,
    pub user_initials: &'a str,
    pub qat: &'a mut RibbonSettings,
    /// Set when `qat` changed and settings should be saved.
    pub settings_changed: &'a mut bool,
    pub supports: &'a dyn Fn(&AppCommand) -> bool,
    /// What a colour button applies now (the last colour used), for the Search hits
    /// Font Color, Text Highlight Color and Shading.
    pub quick_color: &'a dyn Fn(ColorTarget) -> AppCommand,
    /// The Search box's KeyTip while Word's KeyTips show (Alt, Q is Search).
    pub search_key_tip: Option<&'static str>,
    /// The tabs' KeyTips show: the Quick Access Toolbar shows its numbers.
    pub qat_key_tips: bool,
    /// A modal dialog or question is up: the Search results list closes (it would stay
    /// drawn over the dialog's backdrop otherwise).
    pub modal: bool,
    pub out: &'a mut Vec<AppCommand>,
}

/// The KeyTips of the Quick Access Toolbar, in order (Word numbers them after a lone
/// Alt: 1, 2, 3 ...).
pub const QAT_KEY_TIPS: [&str; 9] = ["1", "2", "3", "4", "5", "6", "7", "8", "9"];

/// What the title bar's Quick Access Toolbar shows, in order (AutoSave first when it is
/// offered): what its KeyTips 1, 2, 3 ... run.
pub fn qat_commands(
    qat: &RibbonSettings,
    supports: &dyn Fn(&AppCommand) -> bool,
) -> Vec<AppCommand> {
    let mut out = Vec::new();
    if supports(&AppCommand::ToggleAutoSave) {
        out.push(AppCommand::ToggleAutoSave);
    }
    if qat.hide_quick_access {
        return out;
    }
    if qat.qat_new {
        out.push(AppCommand::NewDocument);
    }
    if qat.qat_open {
        out.push(AppCommand::ShowBackstage(BackstagePage::Open));
    }
    out.push(AppCommand::Save);
    if qat.qat_print {
        out.push(AppCommand::Print);
    }
    out.retain(|c| supports(c));
    out.push(AppCommand::Undo);
    out.push(AppCommand::Redo);
    out.truncate(QAT_KEY_TIPS.len());
    out
}

/// A button in a title-bar drop-down: Tab and the arrows stay among the drop-down's
/// buttons ([`ui_kit::menu_item`]).
fn menu_button(ui: &mut Ui, t: &Tokens, label: &str) -> egui::Response {
    let resp = ui_kit::secondary_button(ui, t, label, 80.0);
    ui_kit::menu_item(ui, &resp);
    resp
}

/// Title bar state.
#[derive(Default)]
pub struct TitleBar {
    search: String,
    selected: usize,
    focus_search: bool,
    app_icon: Option<TextureHandle>,
}

impl TitleBar {
    /// A title bar showing `app_icon` (the window icon) at the left.
    pub fn new(app_icon: Option<TextureHandle>) -> Self {
        Self {
            app_icon,
            ..Self::default()
        }
    }

    /// Focus the Search box on the next frame (Alt+Q).
    pub fn focus_search(&mut self) {
        self.focus_search = true;
    }

    /// Paint the bar into `ui`'s rect.
    pub fn show(&mut self, ui: &mut Ui, cx: &mut TitleCx) {
        let t = cx.tokens;
        let rect = ui.max_rect();
        ui.painter().rect_filled(rect, 0.0, t.ribbon);
        // The whole bar drags the window; widgets registered later sit on top of it.
        window_chrome::drag_area(ui, rect, Id::new("titlebar.drag"));

        let caption = window_chrome::caption_buttons(ui, rect, t);
        let mut x = rect.left() + 10.0;
        let cy = rect.center().y;

        // App icon.
        if let Some(tex) = &self.app_icon {
            let r = Rect::from_center_size(pos2(x + 10.0, cy), vec2(20.0, 20.0));
            ui.painter().image(
                tex.id(),
                r,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        x += 30.0;

        // The Quick Access Toolbar's KeyTips (1, 2, 3 ...), in qat_commands' order.
        let mut qat_tip = 0usize;
        let mut qat_badge = |ui: &Ui, r: Rect| {
            if cx.qat_key_tips
                && let Some(tip) = QAT_KEY_TIPS.get(qat_tip)
            {
                crate::ribbon::paint_key_tip(ui, r.translate(vec2(0.0, 8.0)), tip, t);
            }
            qat_tip += 1;
        };

        // AutoSave switch.
        if (cx.supports)(&AppCommand::ToggleAutoSave) {
            let font = fonts::ui(12.0);
            let lw = text_width(ui, "AutoSave", font.clone());
            let pill = Rect::from_min_size(pos2(x + lw + 8.0, cy - 10.0), vec2(42.0, 20.0));
            let area = Rect::from_min_max(
                pos2(x - 4.0, cy - 14.0),
                pos2(pill.right() + 4.0, cy + 14.0),
            );
            let resp = ui.interact(area, Id::new("titlebar.autosave"), Sense::click());
            if resp.hovered() {
                ui.painter().rect_filled(area, 4.0, t.hover);
            }
            ui_kit::focus_ring_if(ui, &resp, area.shrink(2.0), t);
            ui.painter()
                .text(pos2(x, cy), Align2::LEFT_CENTER, "AutoSave", font, t.text);
            let on = cx.autosave;
            if on {
                ui.painter().rect_filled(pill, 10.0, t.accent);
                ui.painter()
                    .circle_filled(pos2(pill.right() - 10.0, cy), 6.0, t.on_accent);
                ui.painter().text(
                    pos2(pill.left() + 8.0, cy),
                    Align2::LEFT_CENTER,
                    "On",
                    fonts::semibold(10.5),
                    t.on_accent,
                );
            } else {
                ui.painter()
                    .rect_stroke(pill, 10.0, Stroke::new(1.0, t.muted), StrokeKind::Inside);
                ui.painter()
                    .circle_filled(pos2(pill.left() + 10.0, cy), 5.0, t.muted);
                ui.painter().text(
                    pos2(pill.right() - 7.0, cy),
                    Align2::RIGHT_CENTER,
                    "Off",
                    fonts::ui(10.5),
                    t.text,
                );
            }
            a11y_toggle(&resp, "AutoSave", true, on, false);
            let resp = screen_tip(
                resp,
                "AutoSave",
                None,
                if cx.path.is_some() {
                    "Save your changes automatically a moment after you make them."
                } else {
                    "Save this document first, then changes are saved automatically."
                },
            );
            qat_badge(ui, pill);
            if resp.clicked() {
                cx.out.push(AppCommand::ToggleAutoSave);
            }
            x = area.right() + 6.0;
        }

        // Quick Access Toolbar.
        if !cx.qat.hide_quick_access {
            let mut qat: Vec<(&str, &str, AppCommand)> = Vec::new();
            if cx.qat.qat_new {
                qat.push(("New", "document_add", AppCommand::NewDocument));
            }
            if cx.qat.qat_open {
                qat.push((
                    "Open",
                    "folder_open",
                    AppCommand::ShowBackstage(BackstagePage::Open),
                ));
            }
            qat.push(("Save", "save", AppCommand::Save));
            if cx.qat.qat_print {
                qat.push(("Print Preview and Print", "print", AppCommand::Print));
            }
            for (label, icon, command) in qat {
                if !(cx.supports)(&command) {
                    continue;
                }
                let r = Rect::from_center_size(pos2(x + 15.0, cy), vec2(30.0, 28.0));
                let resp = ui_kit::icon_button(
                    ui,
                    cx.icons,
                    t,
                    Id::new(("qat", label)),
                    r,
                    icon,
                    16.0,
                    label,
                    false,
                    true,
                );
                qat_badge(ui, r);
                if screen_tip(resp, label, cx.keymap.shortcut_for(&command).as_deref(), "")
                    .clicked()
                {
                    cx.out.push(command);
                }
                x += 30.0;
            }
            // Undo split and Redo (greyed out while viewing, like the ribbon's).
            let viewing = cx.state.read_only;
            let can_undo = !viewing && cx.state.undo_label.is_some();
            let undo_r = Rect::from_min_size(pos2(x, cy - 14.0), vec2(28.0, 28.0));
            let arrow_r = Rect::from_min_size(pos2(undo_r.right(), cy - 14.0), vec2(12.0, 28.0));
            let undo = ui.interact(
                undo_r,
                Id::new("qat.undo"),
                if can_undo {
                    Sense::click()
                } else {
                    Sense::hover()
                },
            );
            let arrow = ui.interact(
                arrow_r,
                Id::new("qat.undo.arrow"),
                if can_undo {
                    Sense::click()
                } else {
                    Sense::hover()
                },
            );
            if undo.hovered() || arrow.hovered() {
                ui.painter().rect_stroke(
                    undo_r.union(arrow_r),
                    4.0,
                    Stroke::new(1.0, t.checked_border),
                    StrokeKind::Inside,
                );
            }
            paint_state(ui, undo_r, &undo, false, can_undo, t);
            paint_state(ui, arrow_r, &arrow, false, can_undo, t);
            qat_badge(ui, undo_r);
            cx.icons
                .paint(ui, undo_r, "arrow_undo", 16.0, ink(can_undo, t), t.accent);
            chevron(
                ui.painter(),
                arrow_r.center(),
                6.0,
                Dir::Down,
                ink(can_undo, t),
            );
            a11y_button(&undo, "Undo", can_undo);
            a11y_button(&arrow, "Undo history", can_undo);
            let undo_title = cx
                .state
                .undo_label
                .as_ref()
                .map_or_else(|| "Can't Undo".to_owned(), |l| format!("Undo {l}"));
            if screen_tip(undo, &undo_title, Some("Ctrl+Z"), "").clicked() {
                cx.out.push(AppCommand::Undo);
            }
            let arrow = screen_tip(
                arrow,
                "Undo",
                None,
                "See your recent actions and undo several at once.",
            );
            Popup::menu(&arrow).show(|ui| {
                ui.set_min_width(200.0);
                if cx.state.undo_history.is_empty() {
                    ui_kit::menu_row(ui, cx.icons, t, None, "Can't Undo", false, None, false);
                }
                for (i, label) in cx.state.undo_history.iter().take(20).enumerate() {
                    if ui_kit::menu_row(ui, cx.icons, t, None, label, false, None, true).clicked() {
                        cx.out.push(AppCommand::UndoMany(i + 1));
                    }
                }
            });
            x = arrow_r.right() + 2.0;
            let can_redo =
                !viewing && (cx.state.redo_label.is_some() || cx.state.repeat_label.is_some());
            let redo_r = Rect::from_min_size(pos2(x, cy - 14.0), vec2(30.0, 28.0));
            let redo = ui_kit::icon_button(
                ui,
                cx.icons,
                t,
                Id::new("qat.redo"),
                redo_r,
                "arrow_redo",
                16.0,
                "Redo",
                false,
                can_redo,
            );
            let redo_title = match (&cx.state.redo_label, &cx.state.repeat_label) {
                (Some(l), _) => format!("Redo {l}"),
                (None, Some(l)) => format!("Repeat {l}"),
                _ => "Can't Redo".to_owned(),
            };
            qat_badge(ui, redo_r);
            if screen_tip(redo, &redo_title, Some("Ctrl+Y"), "").clicked() {
                cx.out.push(AppCommand::Redo);
            }
            x = redo_r.right() + 2.0;
            // Customize Quick Access Toolbar.
            let custom_r = Rect::from_min_size(pos2(x, cy - 14.0), vec2(20.0, 28.0));
            let custom = ui.interact(custom_r, Id::new("qat.customize"), Sense::click());
            paint_state(ui, custom_r, &custom, false, true, t);
            chevron(ui.painter(), custom_r.center(), 7.0, Dir::Down, t.text);
            a11y_button(&custom, "Customize Quick Access Toolbar", true);
            let custom = screen_tip(custom, "Customize Quick Access Toolbar", None, "");
            Popup::menu(&custom).show(|ui| {
                ui.set_min_width(240.0);
                ui_kit::menu_header(ui, t, "Customize Quick Access Toolbar");
                for (label, flag) in [
                    ("New", &mut cx.qat.qat_new),
                    ("Open", &mut cx.qat.qat_open),
                    ("Print Preview and Print", &mut cx.qat.qat_print),
                ] {
                    if ui_kit::menu_row(ui, cx.icons, t, None, label, *flag, None, true).clicked() {
                        *flag = !*flag;
                        *cx.settings_changed = true;
                    }
                }
                ui_kit::menu_row(ui, cx.icons, t, None, "Save", true, None, false);
                ui_kit::menu_row(ui, cx.icons, t, None, "Undo", true, None, false);
                ui_kit::menu_row(ui, cx.icons, t, None, "Redo", true, None, false);
                ui_kit::menu_separator(ui, t);
                if ui_kit::menu_row(
                    ui,
                    cx.icons,
                    t,
                    None,
                    "Hide Quick Access Toolbar",
                    false,
                    None,
                    true,
                )
                .clicked()
                {
                    cx.qat.hide_quick_access = true;
                    *cx.settings_changed = true;
                }
            });
            x = custom_r.right() + 8.0;
        }

        // Search box, centred in the window and kept clear of the left cluster.
        let search_w = (rect.width() * 0.32).clamp(220.0, 480.0);
        let mut search_left = rect.center().x - search_w / 2.0;
        let account_w = 40.0;
        let right_limit = caption.left() - account_w - 12.0;
        // Document title between the QAT and the Search box.
        let title_font = fonts::ui(12.5);
        let status = if cx.path.is_some() && !cx.dirty && !cx.read_only {
            " \u{2022} Saved to this PC"
        } else {
            ""
        };
        let title_text = format!("{}{status}", cx.title);
        let title_w = text_width(ui, &title_text, title_font.clone()) + 22.0;
        if search_left < x + title_w + 16.0 {
            search_left = (x + title_w + 16.0).min(right_limit - search_w.min(220.0));
        }
        let search_w = search_w.min(right_limit - search_left).max(120.0);
        let title_space = search_left - x - 12.0;
        if title_space > 60.0 {
            let tw = title_w.min(title_space);
            let title_r = Rect::from_min_size(
                pos2(x + ((title_space - tw) / 2.0).max(0.0), cy - 13.0),
                vec2(tw, 26.0),
            );
            let resp = ui.interact(title_r, Id::new("titlebar.title"), Sense::click());
            if resp.hovered() {
                ui.painter().rect_filled(title_r, 4.0, t.hover);
            }
            ui_kit::focus_ring_if(ui, &resp, title_r.shrink(2.0), t);
            let clip = ui.painter().with_clip_rect(title_r.shrink2(vec2(4.0, 0.0)));
            clip.text(
                pos2(title_r.left() + 6.0, cy),
                Align2::LEFT_CENTER,
                &title_text,
                title_font,
                t.text,
            );
            chevron(
                ui.painter(),
                pos2(title_r.right() - 9.0, cy + 1.0),
                7.0,
                Dir::Down,
                t.text,
            );
            a11y_button(&resp, &format!("Document title: {}", cx.title), true);
            let resp = screen_tip(resp, cx.title, None, "File name and location");
            Popup::menu(&resp)
                .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
                .show(|ui| {
                    ui.set_min_width(300.0);
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new("File Name").font(fonts::semibold(12.0)));
                    ui.label(egui::RichText::new(cx.title).font(fonts::ui(13.0)));
                    ui.add_space(6.0);
                    ui.label(egui::RichText::new("Location").font(fonts::semibold(12.0)));
                    let location = cx
                        .path
                        .and_then(Path::parent)
                        .map_or_else(|| "Not saved yet".to_owned(), |p| p.display().to_string());
                    ui.label(
                        egui::RichText::new(location)
                            .font(fonts::ui(12.0))
                            .color(t.muted),
                    );
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if (cx.supports)(&AppCommand::RenameDocument)
                            && cx.path.is_some()
                            && menu_button(ui, t, "Rename").clicked()
                        {
                            cx.out.push(AppCommand::RenameDocument);
                            ui.close();
                        }
                        if menu_button(
                            ui,
                            t,
                            if cx.path.is_some() {
                                "Save a Copy"
                            } else {
                                "Save"
                            },
                        )
                        .clicked()
                        {
                            cx.out.push(if cx.path.is_some() {
                                AppCommand::SaveAs
                            } else {
                                AppCommand::Save
                            });
                            ui.close();
                        }
                    });
                });
        }

        let search_r = Rect::from_min_size(pos2(search_left, cy - 14.0), vec2(search_w, 28.0));
        self.search_box(ui, search_r, cx);

        // Account badge.
        let badge = Rect::from_center_size(pos2(caption.left() - 26.0, cy), vec2(28.0, 28.0));
        let resp = ui.interact(badge, Id::new("titlebar.account"), Sense::click());
        if resp.hovered() {
            ui.painter().rect_filled(badge.expand(2.0), 4.0, t.hover);
        }
        ui_kit::focus_ring_if(ui, &resp, badge, t);
        ui.painter().circle_filled(badge.center(), 13.0, t.accent);
        let initials: String = cx.user_initials.chars().take(2).collect();
        ui.painter().text(
            badge.center(),
            Align2::CENTER_CENTER,
            &initials,
            fonts::semibold(11.0),
            t.on_accent,
        );
        a11y_button(&resp, &format!("Account: {}", cx.user_name), true);
        if screen_tip(
            resp,
            cx.user_name,
            None,
            "Account settings and Office theme",
        )
        .clicked()
        {
            cx.out
                .push(AppCommand::ShowBackstage(BackstagePage::Account));
        }
    }

    fn search_box(&mut self, ui: &mut Ui, rect: Rect, cx: &mut TitleCx) {
        let t = cx.tokens;
        let id = Id::new(SEARCH_ID);
        let popup_id = Id::new("titlebar.search.popup");
        let focused = ui.memory(|m| m.has_focus(id));
        let hovered = ui.rect_contains_pointer(rect);
        let fill = if focused {
            t.field
        } else if hovered {
            t.hover
        } else {
            t.panel
        };
        ui.painter().rect_filled(rect, 6.0, fill);
        ui.painter().rect_stroke(
            rect,
            6.0,
            Stroke::new(1.0, if focused { t.accent } else { t.field_border }),
            StrokeKind::Inside,
        );
        cx.icons.paint(
            ui,
            Rect::from_center_size(pos2(rect.left() + 16.0, rect.center().y), vec2(16.0, 16.0)),
            "search",
            16.0,
            t.muted,
            t.accent,
        );
        let edit = egui::TextEdit::singleline(&mut self.search)
            .id(id)
            .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(4, 5)))
            .font(fonts::ui(12.5))
            .hint_text(egui::RichText::new("Search (Alt+Q)").color(t.muted))
            .desired_width(rect.width() - 40.0);
        let resp = ui.put(
            Rect::from_min_max(
                pos2(rect.left() + 28.0, rect.top()),
                pos2(rect.right() - 8.0, rect.bottom()),
            ),
            edit,
        );
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "Search"));
        if let Some(tip) = cx.search_key_tip {
            let icon = Rect::from_center_size(
                pos2(rect.left() + 16.0, rect.center().y + 6.0),
                vec2(16.0, 16.0),
            );
            crate::ribbon::paint_key_tip(ui, icon, tip, t);
        }
        if self.focus_search {
            resp.request_focus();
            self.focus_search = false;
        }
        // Also the contextual tabs on show (Table Layout > View Gridlines in a table);
        // hidden commands are dropped before the list is cut to eight.
        let context = cx.state.context;
        let hits = cx.model.search_in(&self.search, usize::MAX, &|c| match c {
            ContextKind::Table => context.table,
            ContextKind::HeaderFooter => context.header_footer,
            ContextKind::Picture => context.picture,
        });
        let hits: Vec<_> = hits
            .into_iter()
            .filter(|h| (cx.supports)(&h.command))
            .take(8)
            .collect();
        if resp.changed() {
            self.selected = 0;
            if self.search.trim().is_empty() {
                Popup::close_id(ui.ctx(), popup_id);
            } else {
                Popup::open_id(ui.ctx(), popup_id);
            }
        }
        if focused {
            ui.input(|i| {
                if i.key_pressed(egui::Key::ArrowDown) {
                    self.selected = (self.selected + 1).min(hits.len().saturating_sub(1));
                }
                if i.key_pressed(egui::Key::ArrowUp) {
                    self.selected = self.selected.saturating_sub(1);
                }
            });
        }
        // A colour button's hit applies the colour the button shows.
        let command_of = |h: &crate::ribbon::model::SearchHit| match h.color {
            Some(target) => (cx.quick_color)(target),
            None => h.command.clone(),
        };
        let mut run = None;
        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            run = hits.get(self.selected).map(command_of);
            if run.is_none() {
                // Nothing to run: the list closes and typing goes back to the page
                // (an open list would keep every key from reaching it).
                Popup::close_id(ui.ctx(), popup_id);
            }
        }
        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.search.clear();
            Popup::close_id(ui.ctx(), popup_id);
        }
        // Tab out of the box: the results close before they are drawn, so the keyboard
        // moves on to the next control (which shows it) instead of into a list that
        // shows nothing.
        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Tab)) {
            Popup::close_id(ui.ctx(), popup_id);
        }
        if cx.modal {
            Popup::close_id(ui.ctx(), popup_id);
        }
        Popup::new(popup_id, ui.ctx().clone(), rect, ui.layer_id())
            .open_memory(None)
            .kind(egui::PopupKind::Menu)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .width(rect.width())
            .show(|ui| {
                ui.set_min_width(rect.width() - 12.0);
                ui_kit::menu_header(ui, t, "Actions");
                if hits.is_empty() {
                    ui_kit::menu_row(
                        ui,
                        cx.icons,
                        t,
                        Some("search"),
                        "No matching commands",
                        false,
                        None,
                        false,
                    );
                }
                for (i, hit) in hits.iter().enumerate() {
                    // The row Enter runs is highlighted (not drawn checked, which looked
                    // like a check box on rows without an icon).
                    let backdrop = ui.painter().add(egui::Shape::Noop);
                    let row = ui_kit::menu_row(
                        ui,
                        cx.icons,
                        t,
                        hit.icon,
                        &hit.label,
                        false,
                        Some(&hit.location),
                        true,
                    );
                    if i == self.selected {
                        ui.painter().set(
                            backdrop,
                            egui::Shape::rect_filled(
                                row.rect.shrink2(vec2(2.0, 1.0)),
                                4.0,
                                t.menu_hover,
                            ),
                        );
                    }
                    if row.clicked() {
                        run = Some(command_of(hit));
                    }
                }
            });
        if let Some(command) = run {
            cx.out.push(command);
            self.search.clear();
            Popup::close_id(ui.ctx(), popup_id);
            ui.memory_mut(|m| m.surrender_focus(id));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enter_with_no_matching_command_closes_the_list() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let mut bar = TitleBar::default();
        let mut icons = IconCache::default();
        let model = RibbonModel::word();
        let keymap = Keymap::word();
        let state = RibbonState::default();
        let mut qat = RibbonSettings::default();
        let mut changed = false;
        let popup = Id::new("titlebar.search.popup");
        let key = |k: egui::Key| egui::Event::Key {
            key: k,
            physical_key: Some(k),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        let mut run = |bar: &mut TitleBar, events: Vec<egui::Event>| {
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 800.0))),
                events,
                ..Default::default()
            };
            let mut out = Vec::new();
            let mut full = ctx.run_ui(raw, |ui| {
                let tokens = Tokens::for_dark(false);
                let mut cx = TitleCx {
                    tokens,
                    icons: &mut icons,
                    keymap: &keymap,
                    model: &model,
                    state: &state,
                    title: "Document1",
                    read_only: false,
                    path: None,
                    dirty: false,
                    autosave: false,
                    user_name: "",
                    user_initials: "",
                    qat: &mut qat,
                    settings_changed: &mut changed,
                    supports: &|_| true,
                    quick_color: &|t| {
                        crate::ribbon::quick_color_command(t, 0xFF0000, "yellow", None)
                    },
                    search_key_tip: None,
                    qat_key_tips: false,
                    modal: false,
                    out: &mut out,
                };
                let rect = Rect::from_min_size(pos2(400.0, 4.0), vec2(300.0, 30.0));
                bar.search_box(ui, rect, &mut cx);
            });
            full.textures_delta.clear();
            out
        };
        bar.focus_search();
        run(&mut bar, vec![]);
        run(&mut bar, vec![egui::Event::Text("zzqq".into())]);
        run(&mut bar, vec![]);
        assert!(egui::Popup::is_id_open(&ctx, popup), "No matching commands");
        let out = run(&mut bar, vec![key(egui::Key::Enter)]);
        assert!(out.is_empty());
        run(&mut bar, vec![]);
        assert!(!egui::Popup::is_any_open(&ctx), "the list closed");
        assert!(
            ctx.memory(|m| m.focused()).is_none(),
            "typing goes to the page"
        );
    }

    #[test]
    fn search_finds_the_table_commands_while_the_caret_is_in_a_table() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let mut icons = IconCache::default();
        let model = RibbonModel::word();
        let keymap = Keymap::word();
        let mut qat = RibbonSettings::default();
        let mut changed = false;
        let mut search = |in_table: bool, query: &str| {
            let mut state = RibbonState::default();
            state.context.table = in_table;
            let mut bar = TitleBar::default();
            bar.focus_search();
            let mut out = Vec::new();
            let events = [
                vec![],
                vec![egui::Event::Text(query.into())],
                vec![],
                vec![egui::Event::Key {
                    key: egui::Key::Enter,
                    physical_key: Some(egui::Key::Enter),
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
            ];
            for events in events {
                let raw = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 800.0))),
                    events,
                    ..Default::default()
                };
                let mut full = ctx.run_ui(raw, |ui| {
                    let mut cx = TitleCx {
                        tokens: Tokens::for_dark(false),
                        icons: &mut icons,
                        keymap: &keymap,
                        model: &model,
                        state: &state,
                        title: "Document1",
                        read_only: false,
                        path: None,
                        dirty: false,
                        autosave: false,
                        user_name: "",
                        user_initials: "",
                        qat: &mut qat,
                        settings_changed: &mut changed,
                        supports: &|_| true,
                        quick_color: &|t| {
                            crate::ribbon::quick_color_command(t, 0x00B050, "green", None)
                        },
                        search_key_tip: None,
                        qat_key_tips: false,
                        modal: false,
                        out: &mut out,
                    };
                    let rect = Rect::from_min_size(pos2(400.0, 4.0), vec2(300.0, 30.0));
                    bar.search_box(ui, rect, &mut cx);
                });
                full.textures_delta.clear();
            }
            out
        };
        assert_eq!(search(true, "merge cells"), [AppCommand::MergeCells]);
        assert!(
            search(false, "merge cells").is_empty(),
            "no table, no Layout tab"
        );
        assert_eq!(
            search(false, "view gridl"),
            [AppCommand::ToggleTableGridlines]
        );
        // The colour buttons are found and apply the colour they show (the last used).
        assert_eq!(
            search(false, "font color"),
            [AppCommand::FontColor(crate::command::ColorChoice::Rgb(
                0x00B050
            ))]
        );
        assert_eq!(
            search(false, "highlight"),
            [AppCommand::Highlight(aw_model::Highlight::BrightGreen)]
        );
        assert_eq!(
            search(false, "shading"),
            [AppCommand::Shading(crate::command::ColorChoice::NoColor)]
        );
    }
}
