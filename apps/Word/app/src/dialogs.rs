//! Dialogs: a small modal framework (title bar with ✕, content, right-aligned buttons; Esc
//! or the backdrop cancels) and Word's P0 dialogs (research/word-features.md §6): Font,
//! Paragraph, Page Setup, Insert Table, Find and Replace (modeless, as in Word), Word
//! Count, Zoom, Symbol, Insert Hyperlink, Language, Word Options, About, Keyboard
//! Shortcuts, the "Want to save your changes?" prompt, and plain messages.
//!
//! Dialogs never touch the document: OK produces the matching "apply" command
//! ([`AppCommand::ApplyFont`] ...) for the shell to dispatch.

use std::path::PathBuf;

use eframe::egui::{
    self, Align, Align2, Color32, Frame, Id, Layout, Margin, Rect, RichText, Sense, Stroke,
    StrokeKind, Ui, pos2, vec2,
};

use aw_model::{Justify, SectionStart, UnderlineStyle};

use crate::command::{
    AppCommand, ApplyTo, AutoFitKind, ColorChoice, FindQuery, FontSettings, GoToKind, GoToTarget,
    HyperlinkSpec, LineSpacingRule, LinkDialogInit, Orientation, PageSetupSettings, PaperSize,
    ParagraphSettings, ReplaceQuery, SaveFormat, SpecialIndent, VerticalAlignment, ZoomCommand,
};
use crate::fonts;
use crate::host::{
    FONT_SIZES, PreviewFace, RibbonState, ViewState, WordCountStats, parse_font_size,
};
use crate::icons::IconCache;
use crate::keymap::Keymap;
use crate::settings::{AutoCorrectSettings, MeasurementUnit, Settings, ThemeMode};
use crate::theme::Tokens;
use crate::ui_kit;

/// The save prompt's answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveChoice {
    Save,
    DontSave,
    Cancel,
}

/// What a dialog asks the shell to do.
#[derive(Clone, Debug, PartialEq)]
pub enum DialogOutcome {
    Command(AppCommand),
    SaveChoice(SaveChoice),
    /// Word Options OK: the edited settings.
    Settings(Box<Settings>),
    /// Answer to a confirmation (`token` identifies it).
    Confirmed {
        token: ConfirmToken,
        yes: bool,
    },
    /// A confirmation closed with Esc or its ✕: neither Yes nor No, so whatever asked
    /// (a save) does not go ahead.
    ConfirmCancelled {
        token: ConfirmToken,
    },
    /// Browse for a file for the hyperlink address.
    BrowseForLink,
}

/// What a confirmation is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConfirmToken {
    /// Replace an existing file on Save As.
    Overwrite { path: PathBuf, format: SaveFormat },
    /// Keep using plain text although formatting is lost (No: save as a Word document).
    KeepPlainText { path: PathBuf },
    /// Save without the document's macros (No: cancel the save).
    SaveWithoutMacros { path: PathBuf, format: SaveFormat },
    /// Replace All finished the selection and the rest of the document has more: search
    /// the remainder (Yes sends [`AppCommand::ReplaceRemainder`], which replaces in the
    /// rest of the document; No leaves it, and the next Replace All searches the
    /// selection again and asks again).
    SearchRemainder { query: ReplaceQuery },
    /// Save a Windows-1252 text file holding characters it can't as Unicode (UTF-8);
    /// No keeps the encoding, with those characters saved as "?".
    TextEncoding { path: PathBuf },
}

/// Word's question after a Replace All limited to the selection, as (title, text):
/// "Microsoft Word has finished searching the selection. 2 replacements were made. Do
/// you want to search the remainder of the document?"
pub fn search_remainder_question(replaced: usize) -> (String, String) {
    let made = match replaced {
        1 => "1 replacement was made".to_owned(),
        n => format!("{n} replacements were made"),
    };
    (
        crate::identity::PRODUCT_NAME.to_owned(),
        format!(
            "{} has finished searching the selection. {made}. Do you want to search the remainder of the document?",
            crate::identity::PRODUCT_NAME
        ),
    )
}

/// Which dialog to open.
#[derive(Clone, Debug, PartialEq)]
pub enum DialogRequest {
    Font,
    Paragraph,
    PageSetup {
        tab: usize,
    },
    InsertTable,
    FindReplace {
        tab: usize,
    },
    /// Word Count: the document without and with footnotes and endnotes.
    WordCount {
        body: WordCountStats,
        with_notes: WordCountStats,
    },
    Zoom,
    Symbol,
    Hyperlink,
    SaveChanges {
        name: String,
    },
    Language {
        dictionaries: Vec<String>,
    },
    Options,
    About,
    KeyboardShortcuts,
    Message {
        title: String,
        text: String,
    },
    Confirm {
        title: String,
        text: String,
        token: ConfirmToken,
    },
}

impl DialogRequest {
    /// Parse a CLI name for `--dialog` screenshots.
    pub fn parse(name: &str) -> Option<Self> {
        Some(
            match name
                .to_ascii_lowercase()
                .replace(['-', '_', ' '], "")
                .as_str()
            {
                "font" => Self::Font,
                "paragraph" => Self::Paragraph,
                "pagesetup" => Self::PageSetup { tab: 0 },
                "inserttable" | "table" => Self::InsertTable,
                "find" | "findreplace" | "replace" => Self::FindReplace { tab: 1 },
                "goto" => Self::FindReplace { tab: 2 },
                "wordcount" => Self::WordCount {
                    body: WordCountStats::default(),
                    with_notes: WordCountStats::default(),
                },
                "zoom" => Self::Zoom,
                "symbol" => Self::Symbol,
                "hyperlink" | "link" => Self::Hyperlink,
                "save" | "savechanges" => Self::SaveChanges {
                    name: "Document1".into(),
                },
                "language" => Self::Language {
                    dictionaries: crate::desktop::installed_dictionaries(),
                },
                "options" => Self::Options,
                "about" => Self::About,
                "shortcuts" | "keyboardshortcuts" => Self::KeyboardShortcuts,
                _ => return None,
            },
        )
    }
}

/// What dialogs read in one frame.
pub struct DialogCx<'a> {
    pub tokens: &'a Tokens,
    pub icons: &'a mut IconCache,
    pub state: &'a RibbonState,
    pub view: &'a ViewState,
    pub settings: &'a Settings,
    pub keymap: &'a Keymap,
    pub font_families: &'a [String],
    /// Whether this build has a command (Keyboard Shortcuts lists only those).
    pub supports: &'a dyn Fn(&AppCommand) -> bool,
    /// Where the selection is on screen (Find and Replace moves off it).
    pub selection_rect: Option<Rect>,
    pub out: &'a mut Vec<DialogOutcome>,
}

enum Modal {
    Font(FontDialog),
    Paragraph(ParagraphDialog),
    PageSetup(PageSetupDialog),
    InsertTable(InsertTableDialog),
    WordCount {
        body: WordCountStats,
        with_notes: WordCountStats,
        include: bool,
    },
    Zoom(u16),
    Symbol(SymbolDialog),
    Hyperlink(LinkDialog),
    SaveChanges(String),
    Language(Vec<String>, String),
    Options(OptionsDialog),
    About,
    Shortcuts(String),
    Message(String, String),
    Confirm(String, String, ConfirmToken),
}

/// Open dialogs: at most one modal plus the modeless Find and Replace window.
#[derive(Default)]
pub struct Dialogs {
    modal: Option<Modal>,
    find: Option<FindDialog>,
    /// Insert Table's "Remember dimensions for new tables" (this window's session).
    table_defaults: Option<InsertTableDialog>,
    /// A modal was just opened: its first field takes the keyboard on its first frame.
    focus_pending: bool,
    /// Find and Replace as it was last closed: Word keeps the search text, the
    /// replacement and the options for the session.
    find_last: Option<FindDialog>,
}

/// Temp-data key: the open modal's first field should take keyboard focus.
const INITIAL_FOCUS: &str = "dialog.initial_focus";

/// Give `resp` (a dialog's first field) the keyboard on the dialog's first frame, as
/// Word does (the Font box in Font, Address in Insert Hyperlink, Columns in Insert
/// Table ...). The field's `text` is selected, so typing replaces it. A number box
/// (`DragValue`) turns into its text field on the next frame with this selection.
fn initial_focus(resp: &egui::Response, text: Option<&str>) {
    let flag = Id::new(INITIAL_FOCUS);
    if !resp
        .ctx
        .data_mut(|d| d.remove_temp::<bool>(flag))
        .unwrap_or(false)
    {
        return;
    }
    resp.request_focus();
    if let Some(text) = text {
        select_all_text(&resp.ctx, resp.id, text);
    }
}

/// Word's keys on a closed drop-down list: with it focused, Down and Up choose the next
/// or previous value (stopping at either end) instead of moving to another field, and
/// Alt+Down opens the list. Returns whether the value changed.
fn combo_keys<T: PartialEq + Clone>(resp: &egui::Response, value: &mut T, values: &[T]) -> bool {
    let ctx = &resp.ctx;
    if !resp.has_focus() || egui::ComboBox::is_open(ctx, resp.id) || values.is_empty() {
        return false;
    }
    // From the next frame on egui leaves Up and Down to the box (Tab still moves on).
    ctx.memory_mut(|m| {
        m.set_focus_lock_filter(
            resp.id,
            egui::EventFilter {
                vertical_arrows: true,
                ..Default::default()
            },
        )
    });
    let (down, up, open) = ctx.input(|i| {
        let plain = !i.modifiers.any();
        (
            plain && i.key_pressed(egui::Key::ArrowDown),
            plain && i.key_pressed(egui::Key::ArrowUp),
            i.modifiers.alt && i.key_pressed(egui::Key::ArrowDown),
        )
    });
    if open {
        egui::Popup::open_id(ctx, resp.id.with("popup"));
        return false;
    }
    if !(up || down) {
        return false;
    }
    // ... and on this frame the focus does not move either.
    ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
    let last = values.len() - 1;
    let next = match values.iter().position(|v| v == value) {
        Some(i) if down => (i + 1).min(last),
        Some(i) => i.saturating_sub(1),
        None => 0,
    };
    if values[next] == *value {
        return false;
    }
    *value = values[next].clone();
    true
}

use crate::ui_kit::select_all_text;

/// A text box the keyboard moved into (Tab or Shift+Tab, not a click) has all its text
/// selected, as Windows edit boxes do, so typing replaces it.
fn select_when_tabbed_into(resp: &egui::Response, text: &str) {
    if resp.gained_focus()
        && !resp
            .ctx
            .input(|i| i.pointer.any_pressed() || i.pointer.any_down())
    {
        select_all_text(&resp.ctx, resp.id, text);
    }
}

impl Dialogs {
    /// Whether a modal dialog is open (keyboard shortcuts are suspended).
    pub fn modal_open(&self) -> bool {
        self.modal.is_some()
    }

    /// Whether the save prompt is showing.
    pub fn save_prompt_open(&self) -> bool {
        matches!(self.modal, Some(Modal::SaveChanges(_)))
    }

    /// Close everything (used after the window commits to closing).
    pub fn close_all(&mut self) {
        self.modal = None;
        self.find = None;
    }

    /// Set the hyperlink address (after Browse).
    pub fn set_link_address(&mut self, address: String) {
        if let Some(Modal::Hyperlink(d)) = &mut self.modal {
            if d.spec.text_to_display.is_empty() && !d.init.display_locked {
                d.spec.text_to_display = address.clone();
            }
            d.spec.address = address;
        }
    }

    /// Start the open Find and Replace from the selection: Word's "Find what" takes the
    /// selected text when it is a short piece of one paragraph (`seed`), else it keeps
    /// the last search. Either way its text is selected, so typing replaces it.
    pub fn seed_find(&mut self, seed: Option<String>) {
        if let Some(f) = &mut self.find
            && f.tab < 2
            && let Some(text) = seed
        {
            f.query.text = text;
        }
    }

    /// Start the open Insert Hyperlink dialog from the selection or the link at the
    /// caret (Word fills Text to display, and Address when editing a link).
    pub fn prefill_link(&mut self, init: LinkDialogInit) {
        if let Some(Modal::Hyperlink(d)) = &mut self.modal {
            d.spec = init.spec.clone();
            d.init = init;
        }
    }

    /// Open a dialog, initialised from the current state.
    pub fn open(
        &mut self,
        request: DialogRequest,
        state: &RibbonState,
        view: &ViewState,
        settings: &Settings,
    ) {
        let modal = match request {
            DialogRequest::Font => Modal::Font(FontDialog::from_state(state)),
            DialogRequest::Paragraph => Modal::Paragraph(ParagraphDialog::from_state(state)),
            DialogRequest::PageSetup { tab } => {
                Modal::PageSetup(PageSetupDialog::from_state(state, tab))
            }
            DialogRequest::InsertTable => {
                Modal::InsertTable(self.table_defaults.clone().unwrap_or_default())
            }
            DialogRequest::FindReplace { tab } => {
                let last = &self.find_last;
                let f = self.find.get_or_insert_with(|| {
                    last.as_ref()
                        .map_or_else(FindDialog::default, |l| FindDialog {
                            tab: l.tab,
                            query: l.query.clone(),
                            replace: l.replace.clone(),
                            more: l.more,
                            goto_kind: l.goto_kind,
                            goto_value: l.goto_value.clone(),
                            ..FindDialog::default()
                        })
                });
                f.tab = tab.min(2);
                f.focus = true;
                return;
            }
            DialogRequest::WordCount { body, with_notes } => Modal::WordCount {
                body,
                with_notes,
                include: settings.proofing.word_count_include_notes,
            },
            DialogRequest::Zoom => Modal::Zoom(view.zoom_percent()),
            DialogRequest::Symbol => Modal::Symbol(SymbolDialog::default()),
            DialogRequest::Hyperlink => Modal::Hyperlink(LinkDialog::default()),
            DialogRequest::SaveChanges { name } => Modal::SaveChanges(name),
            DialogRequest::Language { dictionaries } => {
                let current = settings.proofing.language.clone();
                Modal::Language(dictionaries, current)
            }
            DialogRequest::Options => Modal::Options(OptionsDialog {
                page: 0,
                draft: Box::new(settings.clone()),
                folder_text: None,
            }),
            DialogRequest::About => Modal::About,
            DialogRequest::KeyboardShortcuts => Modal::Shortcuts(String::new()),
            DialogRequest::Message { title, text } => Modal::Message(title, text),
            DialogRequest::Confirm { title, text, token } => Modal::Confirm(title, text, token),
        };
        self.modal = Some(modal);
        self.focus_pending = true;
    }

    /// Whether the modeless Find and Replace window has the user's attention (one of
    /// its fields has focus, or the last click was in it): Esc then closes it.
    pub fn find_active(&self) -> bool {
        self.find.as_ref().is_some_and(|f| f.active)
    }

    /// Close Find and Replace (Esc while it is active).
    pub fn close_find(&mut self) {
        if let Some(f) = self.find.take() {
            self.find_last = Some(f);
        }
    }

    /// Whether the modeless Find and Replace window is open.
    pub fn find_open(&self) -> bool {
        self.find.is_some()
    }

    /// Whether Find and Replace has the keyboard: one of its boxes, buttons or check
    /// boxes is focused. The document's shortcuts then stay out, as they do while a box
    /// has the keyboard.
    pub fn find_has_keyboard(&self, ctx: &egui::Context) -> bool {
        self.find
            .as_ref()
            .is_some_and(|f| f.has_keyboard(ctx, ctx.memory(|m| m.focused())))
    }

    /// Before egui sees a frame's input: Tab on Find and Replace's last control (Cancel,
    /// or Close on Go To) goes round to its first (the Find tab), and Shift+Tab there goes
    /// to the last, so the keyboard stays in the window as in Word (egui would move on to
    /// the main window's title bar).
    pub fn keep_tab_in_find(&mut self, ctx: &egui::Context, events: &mut Vec<egui::Event>) {
        if self.modal.is_some() {
            return;
        }
        let Some((first, last)) = self.find.as_ref().and_then(|f| f.tab_ring) else {
            return;
        };
        let Some(focused) = ctx.memory(|m| m.focused()) else {
            return;
        };
        let Some((at, shift)) = events.iter().enumerate().find_map(|(i, e)| match e {
            egui::Event::Key {
                key: egui::Key::Tab,
                pressed: true,
                modifiers,
                ..
            } if !(modifiers.ctrl || modifiers.alt || modifiers.command) => {
                Some((i, modifiers.shift))
            }
            _ => None,
        }) else {
            return;
        };
        let to = match shift {
            false if focused == last => first,
            true if focused == first => last,
            _ => return,
        };
        events.remove(at);
        ctx.memory_mut(|m| m.request_focus(to));
    }

    /// Put the keyboard back in Find what (its text selected), as after Word's
    /// "search the remainder" question.
    pub fn focus_find(&mut self) {
        if let Some(f) = &mut self.find {
            f.focus = true;
            f.active = true;
        }
    }

    /// Paint open dialogs.
    pub fn show(&mut self, ctx: &egui::Context, cx: &mut DialogCx) {
        if let Some(find) = &mut self.find
            && !find.show(ctx, cx, self.modal.is_some())
        {
            self.close_find();
        }
        let Some(mut modal) = self.modal.take() else {
            return;
        };
        let focus_id = Id::new(INITIAL_FOCUS);
        if std::mem::take(&mut self.focus_pending) {
            // Nothing behind the dialog keeps the keyboard (a ribbon box, the search).
            ctx.memory_mut(|m| {
                if let Some(f) = m.focused() {
                    m.surrender_focus(f);
                }
            });
            ctx.data_mut(|d| d.insert_temp(focus_id, true));
        }
        let keep = match &mut modal {
            Modal::Font(d) => d.show(ctx, cx),
            Modal::Paragraph(d) => d.show(ctx, cx),
            Modal::PageSetup(d) => d.show(ctx, cx),
            Modal::InsertTable(d) => {
                let keep = d.show(ctx, cx);
                if !keep && d.inserted {
                    self.table_defaults = d.remember.then(|| InsertTableDialog {
                        inserted: false,
                        ..d.clone()
                    });
                }
                keep
            }
            Modal::WordCount {
                body,
                with_notes,
                include,
            } => word_count(ctx, cx, body, with_notes, include),
            Modal::Zoom(percent) => zoom(ctx, cx, percent),
            Modal::Symbol(d) => d.show(ctx, cx),
            Modal::Hyperlink(d) => hyperlink(ctx, cx, d),
            Modal::SaveChanges(name) => save_changes(ctx, cx, name),
            Modal::Language(list, current) => language(ctx, cx, list, current),
            Modal::Options(d) => d.show(ctx, cx),
            Modal::About => about(ctx, cx),
            Modal::Shortcuts(filter) => shortcuts(ctx, cx, filter),
            Modal::Message(title, text) => message(ctx, cx, title, text),
            Modal::Confirm(title, text, token) => confirm(ctx, cx, title, text, token),
        };
        // A dialog without a field to focus leaves the flag unused.
        ctx.data_mut(|d| d.remove::<bool>(focus_id));
        if keep && self.modal.is_none() {
            self.modal = Some(modal);
        } else if !keep && self.modal.is_none() {
            // Its fields are gone: the document takes the keyboard on the next frame, so
            // keys typed right after OK are not lost.
            ctx.memory_mut(|m| {
                if let Some(f) = m.focused() {
                    m.surrender_focus(f);
                }
            });
        }
    }
}

// ---------------------------------------------------------------------------------------
// Framework
// ---------------------------------------------------------------------------------------

/// Show a modal with Word's dialog chrome. `content` returns `false` to close. Esc, the
/// title-bar ✕ and a backdrop click close too. Returns whether the dialog stays open.
fn modal(
    ctx: &egui::Context,
    id: &str,
    title: &str,
    width: f32,
    t: &Tokens,
    content: impl FnOnce(&mut Ui) -> bool,
) -> bool {
    let mut keep = true;
    let frame = Frame::new()
        .fill(t.window)
        .stroke(Stroke::new(1.0, t.menu_border))
        .corner_radius(8)
        .inner_margin(Margin::ZERO)
        .shadow(egui::Shadow {
            offset: [0, 8],
            blur: 28,
            spread: 0,
            color: Color32::from_black_alpha(if t.dark { 150 } else { 70 }),
        });
    let resp = egui::Modal::new(Id::new(id))
        .frame(frame)
        .backdrop_color(Color32::from_black_alpha(if t.dark { 90 } else { 40 }))
        .show(ctx, |ui| {
            ui.set_width(width);
            // Title bar.
            let (bar, _) = ui.allocate_exact_size(vec2(width, 38.0), Sense::hover());
            ui.painter().rect_filled(
                Rect::from_min_max(bar.min, bar.max),
                egui::CornerRadius {
                    nw: 8,
                    ne: 8,
                    sw: 0,
                    se: 0,
                },
                t.ribbon,
            );
            ui.painter().text(
                pos2(bar.left() + 16.0, bar.center().y),
                Align2::LEFT_CENTER,
                title,
                fonts::semibold(13.5),
                t.text,
            );
            let close =
                Rect::from_center_size(pos2(bar.right() - 22.0, bar.center().y), vec2(32.0, 28.0));
            // Not a Tab stop (Word's dialogs start at their first field).
            let x = ui.interact(close, Id::new((id, "close")), Sense::CLICK);
            if x.hovered() {
                ui.painter().rect_filled(close, 4.0, t.caption_close_hover);
            }
            let ink = if x.hovered() { Color32::WHITE } else { t.text };
            let c = close.center();
            ui.painter().line_segment(
                [c + vec2(-5.0, -5.0), c + vec2(5.0, 5.0)],
                Stroke::new(1.0, ink),
            );
            ui.painter().line_segment(
                [c + vec2(5.0, -5.0), c + vec2(-5.0, 5.0)],
                Stroke::new(1.0, ink),
            );
            ui_kit::a11y_button(&x, "Close", true);
            if x.clicked() {
                keep = false;
            }
            ui.painter()
                .hline(bar.x_range(), bar.bottom(), Stroke::new(1.0, t.divider));
            Frame::new()
                .inner_margin(Margin::symmetric(18, 14))
                .show(ui, |ui| {
                    ui.set_width(width - 36.0);
                    if !content(ui) {
                        keep = false;
                    }
                });
        });
    if resp.should_close() {
        keep = false;
    }
    keep
}

/// Right-aligned dialog buttons; the first is the default (filled). Returns the clicked
/// index.
fn buttons(ui: &mut Ui, t: &Tokens, labels: &[&str]) -> Option<usize> {
    let mut clicked = None;
    ui.add_space(12.0);
    // A row of its own height: centring in whatever height is left would push the
    // buttons down (and keep the dialog tall) when the content above shrinks.
    let row = vec2(ui.available_width(), 32.0);
    // Right-aligned, but made left to right so Tab goes Save, Don't Save, Cancel (Word).
    ui.allocate_ui_with_layout(row, Layout::left_to_right(Align::Center), |ui| {
        let gap = ui.spacing().item_spacing.x;
        let total: f32 = labels
            .iter()
            .enumerate()
            .map(|(i, l)| {
                let font = if i == 0 {
                    fonts::semibold(13.0)
                } else {
                    fonts::ui(13.0)
                };
                (ui_kit::label_width(ui, l, font) + 28.0).max(84.0) + gap
            })
            .sum::<f32>()
            - gap;
        ui.add_space((ui.available_width() - total).max(0.0));
        for (i, label) in labels.iter().enumerate() {
            let resp = if i == 0 {
                ui_kit::primary_button(ui, t, label, 84.0)
            } else {
                ui_kit::secondary_button(ui, t, label, 84.0)
            };
            if i == 0 {
                // A dialog with no field to start in starts on its default button.
                initial_focus(&resp, None);
            }
            if resp.clicked() {
                clicked = Some(i);
            }
        }
    });
    // Enter accepts, as in Word.
    if clicked.is_none() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
        clicked = Some(0);
    }
    clicked
}

fn section(ui: &mut Ui, t: &Tokens, text: &str) {
    ui.add_space(6.0);
    ui.label(
        RichText::new(text)
            .font(fonts::semibold(12.5))
            .color(t.text),
    );
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 6.0), Sense::hover());
    ui.painter()
        .hline(r.x_range(), r.center().y, Stroke::new(1.0, t.divider));
}

/// A dialog label; an `&` marks its access key, underlined while Alt is held.
fn label(ui: &mut Ui, t: &Tokens, text: &str) {
    let (shown, key) = ui_kit::access_key_parts(text);
    if key.is_none() {
        ui.label(RichText::new(text).font(fonts::ui(12.5)).color(t.text));
        return;
    }
    let font = fonts::ui(12.5);
    let size = vec2(
        ui_kit::text_width(ui, &shown, font.clone()),
        ui.text_style_height(&egui::TextStyle::Body).max(16.0),
    );
    let (r, _) = ui.allocate_exact_size(size, Sense::hover());
    ui_kit::paint_access_text(ui, r.left_center(), Align2::LEFT_CENTER, text, font, t.text);
}

/// A dialog's tab strip. Returns the first tab's id (the first control in Tab order).
fn tabs(ui: &mut Ui, t: &Tokens, current: &mut usize, labels: &[&str]) -> Option<Id> {
    let mut first = None;
    ui.horizontal(|ui| {
        for (i, l) in labels.iter().enumerate() {
            let selected = *current == i;
            let font = if selected {
                fonts::semibold(13.0)
            } else {
                fonts::ui(13.0)
            };
            let w = ui_kit::label_width(ui, l, font.clone()) + 18.0;
            let (r, resp) = ui.allocate_exact_size(vec2(w, 28.0), Sense::click());
            first.get_or_insert(resp.id);
            if resp.hovered() && !selected {
                ui.painter().rect_filled(r, 4.0, t.hover);
            }
            if resp.has_focus() {
                ui.painter()
                    .rect_stroke(r, 4.0, Stroke::new(1.5, t.accent), StrokeKind::Inside);
                ui_kit::mark_focus_shown(ui.ctx(), resp.id);
            }
            ui_kit::paint_access_text(ui, r.center(), Align2::CENTER_CENTER, l, font, t.text);
            if selected {
                ui.painter().rect_filled(
                    Rect::from_center_size(
                        pos2(r.center().x, r.bottom() - 1.5),
                        vec2(w - 12.0, 3.0),
                    ),
                    1.5,
                    t.accent,
                );
            }
            ui_kit::a11y_toggle(&resp, &ui_kit::access_key_parts(l).0, true, selected, false);
            if ui_kit::toggled(ui, &resp) {
                *current = i;
            }
        }
    });
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter()
        .hline(r.x_range(), r.center().y, Stroke::new(1.0, t.divider));
    ui.add_space(8.0);
    first
}

/// What [`list_box`] did this frame.
#[derive(Default)]
struct ListBox {
    /// The row the user picked (click, or the arrow keys on the list).
    picked: Option<usize>,
    /// The list's own response (its one Tab stop).
    response: Option<egui::Response>,
}

/// Rows of a [`list_box`] in one Page Up / Page Down.
const LIST_PAGE: usize = 6;

/// The row `selected` moves to on this frame's Up, Down, Home, End, Page Up or Page Down
/// (stopping at either end), consuming the key; `None` when there is none.
fn list_key(ui: &Ui, selected: Option<usize>, len: usize) -> Option<usize> {
    use egui::{Key, Modifiers};
    if len == 0 {
        return None;
    }
    let last = len - 1;
    let moved = ui.input_mut(|i| {
        let mut to = None;
        let cur = selected.map(|s| s.min(last));
        for (key, step) in [
            (Key::ArrowDown, 1isize),
            (Key::ArrowUp, -1),
            (Key::PageDown, LIST_PAGE as isize),
            (Key::PageUp, -(LIST_PAGE as isize)),
        ] {
            while i.consume_key(Modifiers::NONE, key) {
                let from = to.or(cur);
                to = Some(match from {
                    None => 0,
                    Some(c) => (c as isize + step).clamp(0, last as isize) as usize,
                });
            }
        }
        if i.consume_key(Modifiers::NONE, Key::Home) {
            to = Some(0);
        }
        if i.consume_key(Modifiers::NONE, Key::End) {
            to = Some(last);
        }
        to
    });
    if moved.is_some() {
        // ... and egui does not move the focus with that key as well (on a control's
        // first frame with the keyboard its key filter does not hold yet).
        ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
    }
    moved
}

/// Word's list box (the Font, Font style and Size lists, Go To what, Language ...): one
/// Tab stop, not one per row. With the keyboard on it, Up and Down (Home, End, Page Up,
/// Page Down) move the selection, which stays in view, and Enter is the dialog's default
/// button for what the dialog shows. A click selects a row and puts the keyboard there.
/// `scroll`: bring the selected row into view this frame (it changed elsewhere, such as
/// in the box above the list).
fn list_box(
    ui: &mut Ui,
    t: &Tokens,
    id: Id,
    items: &[String],
    selected: Option<usize>,
    height: f32,
    scroll: bool,
) -> ListBox {
    list_box_with(ui, t, id, items, None, selected, height, scroll)
}

/// [`list_box`] with a second, right-aligned column (`details`, one per row: the
/// shortcut keys of the Symbol dialog's special characters).
#[allow(clippy::too_many_arguments)]
fn list_box_with(
    ui: &mut Ui,
    t: &Tokens,
    id: Id,
    items: &[String],
    details: Option<&[String]>,
    selected: Option<usize>,
    height: f32,
    scroll: bool,
) -> ListBox {
    let row_h = 20.0;
    let width = ui.available_width();
    let shown_h = height.min(items.len().max(1) as f32 * row_h + 4.0);
    // The selection is in view when the list first shows (12 in Size, not 8).
    let first_show = ui.ctx().read_response(id).is_none();
    let (rect, _) = ui.allocate_exact_size(vec2(width, shown_h), Sense::hover());
    let list = ui.interact(rect, id, Sense::click());
    let focused = list.has_focus();
    let mut out = ListBox::default();
    if focused {
        // The list takes Up and Down (egui would move the focus to another control).
        keep_vertical_arrows(ui, list.id);
        out.picked = list_key(ui, selected, items.len());
        ui_kit::mark_focus_shown(ui.ctx(), list.id);
    }
    let current = out.picked.or(selected);
    let reveal = scroll || first_show || out.picked.is_some();
    ui.painter().rect_filled(rect, 2.0, t.field);
    ui.painter().rect_stroke(
        rect,
        2.0,
        Stroke::new(1.0, if focused { t.accent } else { t.field_border }),
        StrokeKind::Inside,
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect.shrink(2.0))
            .id_salt(id),
    );
    let mut clicked = None;
    egui::ScrollArea::vertical()
        .id_salt(id.with("scroll"))
        .auto_shrink(false)
        .max_height(rect.height() - 4.0)
        .show(&mut child, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let w = ui.available_width();
            for (i, item) in items.iter().enumerate() {
                // Rows are not Tab stops: the list is one.
                let (r, row) = ui.allocate_exact_size(vec2(w, row_h), Sense::CLICK);
                let on = current == Some(i);
                if on {
                    ui.painter()
                        .rect_filled(r, 0.0, if focused { t.accent } else { t.checked });
                    if focused {
                        ui_kit::focus_ring(ui, r.shrink(3.0), t);
                    }
                    if reveal {
                        ui.scroll_to_rect(r, None);
                    }
                } else if row.hovered() {
                    ui.painter().rect_filled(r, 0.0, t.hover);
                }
                let ink = if on && focused { t.on_accent } else { t.text };
                ui.painter().with_clip_rect(r).text(
                    pos2(r.left() + 6.0, r.center().y),
                    Align2::LEFT_CENTER,
                    item,
                    fonts::ui(12.5),
                    ink,
                );
                if let Some(detail) = details.and_then(|d| d.get(i)) {
                    ui.painter().with_clip_rect(r).text(
                        pos2(r.right() - 6.0, r.center().y),
                        Align2::RIGHT_CENTER,
                        detail,
                        fonts::ui(12.0),
                        if on && focused { t.on_accent } else { t.muted },
                    );
                }
                if row.clicked() {
                    clicked = Some(i);
                }
            }
        });
    if let Some(i) = clicked {
        out.picked = Some(i);
        list.request_focus();
    }
    let label = current
        .and_then(|i| items.get(i))
        .cloned()
        .unwrap_or_default();
    list.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Other, true, true, &label));
    out.response = Some(list);
    out
}

/// While `id` has the keyboard, Up and Down are its own: egui does not move the focus
/// with them (a list box, or the box above a list, which moves the list's selection).
fn keep_vertical_arrows(ui: &Ui, id: Id) {
    ui.memory_mut(|m| {
        m.set_focus_lock_filter(
            id,
            egui::EventFilter {
                vertical_arrows: true,
                horizontal_arrows: true,
                ..Default::default()
            },
        )
    });
}

/// A text box over a list (Word's Font and Size boxes): with the keyboard in the box, Up
/// and Down move the list's selection and put its text in the box, selected. Call before
/// the box is drawn; returns the row moved to.
fn box_over_list(ui: &Ui, box_id: Id, selected: Option<usize>, len: usize) -> Option<usize> {
    if !ui.memory(|m| m.has_focus(box_id)) {
        return None;
    }
    keep_vertical_arrows(ui, box_id);
    list_key(ui, selected, len)
}

/// The row of `items` a box's `text` names: the one it is, else the first that starts
/// with it (ignoring case), as Word's lists follow what is typed.
fn list_match(items: &[String], text: &str) -> Option<usize> {
    items.iter().position(|n| n == text).or_else(|| {
        let t = text.trim().to_lowercase();
        (!t.is_empty())
            .then(|| items.iter().position(|n| n.to_lowercase().starts_with(&t)))
            .flatten()
    })
}

/// A length spin box in the user's unit (points stored).
fn length(
    ui: &mut Ui,
    value: &mut f32,
    units: MeasurementUnit,
    range: std::ops::RangeInclusive<f32>,
    step_pt: f32,
) -> egui::Response {
    ui.add(
        egui::DragValue::new(value)
            .range(range)
            .speed(step_pt / 4.0)
            .custom_formatter(move |v, _| units.format(v as f32))
            .custom_parser(move |s| units.parse_length(s).map(f64::from)),
    )
}

// ---------------------------------------------------------------------------------------
// Font
// ---------------------------------------------------------------------------------------

struct FontDialog {
    tab: usize,
    family: String,
    style: usize,
    size_text: String,
    color: ColorChoice,
    underline: UnderlineStyle,
    strike: bool,
    dstrike: bool,
    superscript: bool,
    subscript: bool,
    small_caps: bool,
    all_caps: bool,
    hidden: bool,
    scale: u16,
    spacing_kind: usize,
    spacing: f32,
    position_kind: usize,
    position: f32,
    kerning: bool,
    kerning_pt: f32,
    initial: FontSettings,
}

const FONT_STYLES: [&str; 4] = ["Regular", "Italic", "Bold", "Bold Italic"];
const UNDERLINES: [(UnderlineStyle, &str); 9] = [
    (UnderlineStyle::None, "(none)"),
    (UnderlineStyle::Words, "Words only"),
    (UnderlineStyle::Single, "Single"),
    (UnderlineStyle::Double, "Double"),
    (UnderlineStyle::Thick, "Thick"),
    (UnderlineStyle::Dotted, "Dotted"),
    (UnderlineStyle::Dash, "Dashed"),
    (UnderlineStyle::DotDash, "Dot-dash"),
    (UnderlineStyle::Wave, "Wave"),
];

impl FontDialog {
    fn from_state(s: &RibbonState) -> Self {
        let style = usize::from(s.italic) + 2 * usize::from(s.bold);
        let family = s.font_name.clone().unwrap_or_default();
        let d = Self {
            tab: 0,
            family: family_display(&crate::ribbon::theme_font_alias(&family)),
            style,
            size_text: s
                .font_size
                .map(crate::ribbon::format_size)
                .unwrap_or_default(),
            color: ColorChoice::Automatic,
            underline: s.underline.clone().unwrap_or(UnderlineStyle::None),
            strike: s.strikethrough,
            dstrike: false,
            superscript: s.superscript,
            subscript: s.subscript,
            small_caps: s.small_caps,
            all_caps: s.all_caps,
            hidden: false,
            scale: 100,
            spacing_kind: 0,
            spacing: 0.0,
            position_kind: 0,
            position: 0.0,
            kerning: true,
            kerning_pt: 1.0,
            initial: FontSettings::default(),
        };
        Self {
            initial: d.settings(),
            ..d
        }
    }

    fn settings(&self) -> FontSettings {
        FontSettings {
            family: Some(crate::ribbon::theme_font_alias(&self.family)).filter(|f| !f.is_empty()),
            size: parse_font_size(&self.size_text),
            bold: Some(self.style >= 2),
            italic: Some(self.style % 2 == 1),
            underline: Some(self.underline.clone()),
            underline_color: None,
            color: Some(self.color),
            strikethrough: Some(self.strike),
            double_strikethrough: Some(self.dstrike),
            superscript: Some(self.superscript),
            subscript: Some(self.subscript),
            small_caps: Some(self.small_caps),
            all_caps: Some(self.all_caps),
            hidden: Some(self.hidden),
            scale_percent: Some(self.scale),
            spacing: Some(match self.spacing_kind {
                1 => self.spacing.abs(),
                2 => -self.spacing.abs(),
                _ => 0.0,
            }),
            position: Some(match self.position_kind {
                1 => self.position.abs(),
                2 => -self.position.abs(),
                _ => 0.0,
            }),
            kerning_min: Some(self.kerning.then_some(self.kerning_pt)),
        }
    }

    /// Only the fields the user changed, so mixed selections keep their values.
    fn changed_settings(&self) -> FontSettings {
        let now = self.settings();
        let i = &self.initial;
        macro_rules! keep {
            ($f:ident) => {
                if now.$f == i.$f { None } else { now.$f.clone() }
            };
        }
        FontSettings {
            family: keep!(family),
            size: keep!(size),
            bold: keep!(bold),
            italic: keep!(italic),
            underline: keep!(underline),
            underline_color: None,
            color: keep!(color),
            strikethrough: keep!(strikethrough),
            double_strikethrough: keep!(double_strikethrough),
            superscript: keep!(superscript),
            subscript: keep!(subscript),
            small_caps: keep!(small_caps),
            all_caps: keep!(all_caps),
            hidden: keep!(hidden),
            scale_percent: keep!(scale_percent),
            spacing: keep!(spacing),
            position: keep!(position),
            kerning_min: keep!(kerning_min),
        }
    }

    fn show(&mut self, ctx: &egui::Context, cx: &mut DialogCx) -> bool {
        let t = cx.tokens;
        let mut result = None;
        let keep = modal(ctx, "dialog.font", "Font", 520.0, t, |ui| {
            tabs(ui, t, &mut self.tab, &["Font", "Advanced"]);
            if self.tab == 0 {
                ui.columns(3, |cols| {
                    // Each list is one Tab stop: Tab goes Font box, Font list, Font style
                    // list, Size box, Size list; in a list (or the box above it) Up and Down
                    // change the selection, and Enter is OK with what the dialog shows.
                    label(&mut cols[0], t, "Font:");
                    let names: Vec<String> = ["+Body", "+Headings"]
                        .iter()
                        .map(|s| family_display(s))
                        .chain(cx.font_families.iter().cloned())
                        .take(500)
                        .collect();
                    let family_id = Id::new("font.family");
                    let shown = list_match(&names, &self.family);
                    let mut scroll = false;
                    if let Some(i) = box_over_list(&cols[0], family_id, shown, names.len()) {
                        self.family = names[i].clone();
                        select_all_text(cols[0].ctx(), family_id, &self.family);
                        scroll = true;
                    }
                    let r = cols[0].add(
                        egui::TextEdit::singleline(&mut self.family)
                            .id(family_id)
                            .desired_width(f32::INFINITY),
                    );
                    initial_focus(&r, Some(&self.family));
                    if r.has_focus() {
                        keep_vertical_arrows(&cols[0], family_id);
                    }
                    scroll |= r.changed() || r.gained_focus();
                    let shown = list_match(&names, &self.family);
                    let list = list_box(
                        &mut cols[0],
                        t,
                        Id::new("font.list"),
                        &names,
                        shown,
                        110.0,
                        scroll,
                    );
                    if let Some(i) = list.picked {
                        self.family = names[i].clone();
                    }
                    label(&mut cols[1], t, "Font style:");
                    cols[1].add(
                        egui::TextEdit::singleline(&mut FONT_STYLES[self.style].to_owned())
                            .interactive(false)
                            .desired_width(f32::INFINITY),
                    );
                    let styles: Vec<String> = FONT_STYLES.iter().map(|s| (*s).to_owned()).collect();
                    let list = list_box(
                        &mut cols[1],
                        t,
                        Id::new("font.styles"),
                        &styles,
                        Some(self.style),
                        110.0,
                        false,
                    );
                    if let Some(i) = list.picked {
                        self.style = i;
                    }
                    label(&mut cols[2], t, "Size:");
                    let sizes: Vec<String> = FONT_SIZES
                        .iter()
                        .map(|s| crate::ribbon::format_size(*s))
                        .collect();
                    let size_id = Id::new("font.size");
                    let shown = sizes.iter().position(|s| *s == self.size_text);
                    let mut scroll = false;
                    if let Some(i) = box_over_list(&cols[2], size_id, shown, sizes.len()) {
                        self.size_text = sizes[i].clone();
                        select_all_text(cols[2].ctx(), size_id, &self.size_text);
                        scroll = true;
                    }
                    let r = cols[2].add(
                        egui::TextEdit::singleline(&mut self.size_text)
                            .id(size_id)
                            .desired_width(f32::INFINITY),
                    );
                    if r.has_focus() {
                        keep_vertical_arrows(&cols[2], size_id);
                    }
                    scroll |= r.changed() || r.gained_focus();
                    let list = list_box(
                        &mut cols[2],
                        t,
                        Id::new("font.sizes"),
                        &sizes,
                        sizes.iter().position(|s| *s == self.size_text),
                        110.0,
                        scroll,
                    );
                    if let Some(i) = list.picked {
                        self.size_text = sizes[i].clone();
                    }
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        label(ui, t, "Font color:");
                        let mut c = self.color.rgb().map_or(Color32::BLACK, ui_kit::rgb);
                        ui.horizontal(|ui| {
                            let swatch = egui::widgets::color_picker::color_edit_button_srgba(
                                ui,
                                &mut c,
                                egui::widgets::color_picker::Alpha::Opaque,
                            );
                            // egui shows the keyboard only as a grey edge on the swatch:
                            // the accent ring, as every other stop in the dialog has.
                            ui_kit::focus_ring_if(ui, &swatch, swatch.rect, t);
                            if swatch.changed() {
                                self.color = ColorChoice::Rgb(
                                    (u32::from(c.r()) << 16)
                                        | (u32::from(c.g()) << 8)
                                        | u32::from(c.b()),
                                );
                            }
                            let auto = ui.selectable_label(
                                self.color == ColorChoice::Automatic,
                                "Automatic",
                            );
                            ui_kit::focus_ring_if(ui, &auto, auto.rect, t);
                            if auto.clicked() {
                                self.color = ColorChoice::Automatic;
                            }
                        });
                    });
                    ui.add_space(20.0);
                    ui.vertical(|ui| {
                        label(ui, t, "Underline style:");
                        let current = UNDERLINES
                            .iter()
                            .find(|(u, _)| *u == self.underline)
                            .map_or("(none)", |(_, l)| l);
                        let combo = egui::ComboBox::from_id_salt("font.underline")
                            .selected_text(current)
                            .width(150.0)
                            .show_ui(ui, |ui| {
                                for (u, l) in UNDERLINES.iter() {
                                    ui.selectable_value(&mut self.underline, u.clone(), *l);
                                }
                            });
                        let values: Vec<_> = UNDERLINES.iter().map(|(u, _)| u.clone()).collect();
                        combo_keys(&combo.response, &mut self.underline, &values);
                    });
                });
                section(ui, t, "Effects");
                ui.columns(2, |cols| {
                    ui_kit::checkbox(&mut cols[0], t, &mut self.strike, "Strikethrough");
                    ui_kit::checkbox(&mut cols[0], t, &mut self.dstrike, "Double strikethrough");
                    if ui_kit::checkbox(&mut cols[0], t, &mut self.superscript, "Superscript")
                        .changed()
                        && self.superscript
                    {
                        self.subscript = false;
                    }
                    if ui_kit::checkbox(&mut cols[0], t, &mut self.subscript, "Subscript").changed()
                        && self.subscript
                    {
                        self.superscript = false;
                    }
                    ui_kit::checkbox(&mut cols[1], t, &mut self.small_caps, "Small caps");
                    ui_kit::checkbox(&mut cols[1], t, &mut self.all_caps, "All caps");
                    ui_kit::checkbox(&mut cols[1], t, &mut self.hidden, "Hidden");
                });
            } else {
                section(ui, t, "Character Spacing");
                egui::Grid::new("font.advanced")
                    .num_columns(4)
                    .spacing([10.0, 8.0])
                    .show(ui, |ui| {
                        label(ui, t, "Scale:");
                        let scales = [200u16, 150, 100, 90, 80, 66, 50, 33];
                        let combo = egui::ComboBox::from_id_salt("font.scale")
                            .selected_text(format!("{}%", self.scale))
                            .width(90.0)
                            .show_ui(ui, |ui| {
                                for s in scales {
                                    ui.selectable_value(&mut self.scale, s, format!("{s}%"));
                                }
                            });
                        combo_keys(&combo.response, &mut self.scale, &scales);
                        ui.end_row();
                        label(ui, t, "Spacing:");
                        let combo = egui::ComboBox::from_id_salt("font.spacing")
                            .selected_text(["Normal", "Expanded", "Condensed"][self.spacing_kind])
                            .width(110.0)
                            .show_ui(ui, |ui| {
                                for (i, l) in ["Normal", "Expanded", "Condensed"].iter().enumerate()
                                {
                                    ui.selectable_value(&mut self.spacing_kind, i, *l);
                                }
                            });
                        combo_keys(&combo.response, &mut self.spacing_kind, &[0, 1, 2]);
                        label(ui, t, "By:");
                        length(
                            ui,
                            &mut self.spacing,
                            MeasurementUnit::Points,
                            0.0..=1584.0,
                            0.4,
                        );
                        ui.end_row();
                        label(ui, t, "Position:");
                        let combo = egui::ComboBox::from_id_salt("font.position")
                            .selected_text(["Normal", "Raised", "Lowered"][self.position_kind])
                            .width(110.0)
                            .show_ui(ui, |ui| {
                                for (i, l) in ["Normal", "Raised", "Lowered"].iter().enumerate() {
                                    ui.selectable_value(&mut self.position_kind, i, *l);
                                }
                            });
                        combo_keys(&combo.response, &mut self.position_kind, &[0, 1, 2]);
                        label(ui, t, "By:");
                        length(
                            ui,
                            &mut self.position,
                            MeasurementUnit::Points,
                            0.0..=1584.0,
                            1.0,
                        );
                        ui.end_row();
                    });
                ui.horizontal(|ui| {
                    ui_kit::checkbox(ui, t, &mut self.kerning, "Kerning for fonts:");
                    length(
                        ui,
                        &mut self.kerning_pt,
                        MeasurementUnit::Points,
                        1.0..=1638.0,
                        1.0,
                    );
                    label(ui, t, "Points and above");
                });
            }
            section(ui, t, "Preview");
            self.preview(ui, t);
            ui.label(
                RichText::new(font_description(&self.family))
                    .font(fonts::ui(11.5))
                    .color(t.muted),
            );
            match buttons(ui, t, &["OK", "Cancel"]) {
                Some(0) => {
                    result = Some(self.changed_settings());
                    false
                }
                Some(_) => false,
                None => true,
            }
        });
        if let Some(settings) = result {
            cx.out
                .push(DialogOutcome::Command(AppCommand::ApplyFont(settings)));
        }
        keep
    }

    fn preview(&self, ui: &mut Ui, t: &Tokens) {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 56.0), Sense::hover());
        ui.painter().rect_filled(r, 2.0, Color32::WHITE);
        ui.painter()
            .rect_stroke(r, 2.0, Stroke::new(1.0, t.field_border), StrokeKind::Inside);
        let size = parse_font_size(&self.size_text)
            .unwrap_or(12.0)
            .clamp(6.0, 28.0)
            * 1.1;
        let face = if self.family.contains("Headings") {
            PreviewFace::Headings
        } else {
            PreviewFace::Body
        };
        let font = fonts::document(
            face,
            self.style >= 2,
            self.style % 2 == 1,
            if self.small_caps { size * 0.82 } else { size },
        );
        let mut text = if self.family.is_empty() {
            "Aptos".to_owned()
        } else {
            self.family.split(" (").next().unwrap_or("Aptos").to_owned()
        };
        if self.all_caps || self.small_caps {
            text = text.to_uppercase();
        }
        let color = self.color.rgb().map_or(Color32::BLACK, ui_kit::rgb);
        let mut job = egui::text::LayoutJob::default();
        job.append(
            &text,
            0.0,
            egui::TextFormat {
                font_id: font,
                color,
                underline: if self.underline == UnderlineStyle::None {
                    Stroke::NONE
                } else {
                    Stroke::new(1.0, color)
                },
                strikethrough: if self.strike || self.dstrike {
                    Stroke::new(1.0, color)
                } else {
                    Stroke::NONE
                },
                extra_letter_spacing: match self.spacing_kind {
                    1 => self.spacing,
                    2 => -self.spacing,
                    _ => 0.0,
                },
                ..Default::default()
            },
        );
        let galley = ui.painter().layout_job(job);
        let pos = r.center() - galley.size() / 2.0;
        ui.painter().with_clip_rect(r).galley(pos, galley, color);
    }
}

/// The line under the Font dialog's preview (Word words it by the kind of font).
fn font_description(family: &str) -> &'static str {
    match crate::ribbon::theme_font_alias(family).as_str() {
        "+Body" => {
            "This is the body theme font. The current document theme defines which font will be used."
        }
        "+Headings" => {
            "This is the heading theme font. The current document theme defines which font will be used."
        }
        "" => "",
        _ => "This font will be used on both printer and screen.",
    }
}

fn family_display(token: &str) -> String {
    match token {
        "+Body" => "Aptos (Body)".into(),
        "+Headings" => "Aptos Display (Headings)".into(),
        other => other.to_owned(),
    }
}

// ---------------------------------------------------------------------------------------
// Paragraph
// ---------------------------------------------------------------------------------------

/// The Outline level list in Word's order: Body Text (9), then Level 1 to Level 9 (0-8),
/// so Down from Body Text picks Level 1.
const OUTLINE_LEVELS: [u8; 10] = [9, 0, 1, 2, 3, 4, 5, 6, 7, 8];

struct ParagraphDialog {
    tab: usize,
    initial: ParagraphSettings,
    alignment: Justify,
    outline: u8,
    left: f32,
    right: f32,
    special: usize,
    by: f32,
    mirror: bool,
    before: f32,
    after: f32,
    contextual: bool,
    line_kind: usize,
    at: f32,
    widow: bool,
    keep_next: bool,
    keep_lines: bool,
    page_break: bool,
    suppress: bool,
    no_hyphen: bool,
}

const LINE_KINDS: [&str; 6] = [
    "Single",
    "1.5 lines",
    "Double",
    "At least",
    "Exactly",
    "Multiple",
];

impl ParagraphDialog {
    fn from_state(s: &RibbonState) -> Self {
        let p = &s.paragraph;
        let (line_kind, at) = match p.line_spacing {
            LineSpacingRule::Single => (0, 1.0),
            LineSpacingRule::OnePointFive => (1, 1.5),
            LineSpacingRule::Double => (2, 2.0),
            LineSpacingRule::AtLeast(v) => (3, v),
            LineSpacingRule::Exactly(v) => (4, v),
            LineSpacingRule::Multiple(m) => (5, m),
        };
        let (special, by) = if p.first_line > 0.0 {
            (1, p.first_line)
        } else if p.first_line < 0.0 {
            (2, -p.first_line)
        } else {
            (0, 0.0)
        };
        let mut d = Self {
            tab: 0,
            initial: ParagraphSettings::default(),
            alignment: s.align.unwrap_or(Justify::Left),
            outline: p.outline_level,
            left: p.indent_left,
            right: p.indent_right,
            special,
            by,
            mirror: false,
            before: p.space_before,
            after: p.space_after,
            contextual: p.contextual_spacing,
            line_kind,
            at,
            widow: p.widow_control,
            keep_next: p.keep_with_next,
            keep_lines: p.keep_lines_together,
            page_break: p.page_break_before,
            suppress: false,
            no_hyphen: false,
        };
        d.initial = d.settings();
        d
    }

    fn settings(&self) -> ParagraphSettings {
        ParagraphSettings {
            alignment: Some(self.alignment),
            outline_level: Some(self.outline),
            indent_left: Some(self.left),
            indent_right: Some(self.right),
            special: Some(match self.special {
                1 => SpecialIndent::FirstLine(self.by),
                2 => SpecialIndent::Hanging(self.by),
                _ => SpecialIndent::None,
            }),
            mirror_indents: Some(self.mirror),
            space_before: Some(self.before),
            space_after: Some(self.after),
            contextual_spacing: Some(self.contextual),
            line_spacing: Some(match self.line_kind {
                0 => LineSpacingRule::Single,
                1 => LineSpacingRule::OnePointFive,
                2 => LineSpacingRule::Double,
                3 => LineSpacingRule::AtLeast(self.at),
                4 => LineSpacingRule::Exactly(self.at),
                _ => LineSpacingRule::Multiple(self.at),
            }),
            widow_control: Some(self.widow),
            keep_with_next: Some(self.keep_next),
            keep_lines_together: Some(self.keep_lines),
            page_break_before: Some(self.page_break),
            suppress_line_numbers: Some(self.suppress),
            dont_hyphenate: Some(self.no_hyphen),
        }
    }

    fn changed(&self) -> ParagraphSettings {
        let n = self.settings();
        let i = &self.initial;
        macro_rules! keep {
            ($f:ident) => {
                if n.$f == i.$f { None } else { n.$f }
            };
        }
        ParagraphSettings {
            alignment: keep!(alignment),
            outline_level: keep!(outline_level),
            indent_left: keep!(indent_left),
            indent_right: keep!(indent_right),
            special: keep!(special),
            mirror_indents: keep!(mirror_indents),
            space_before: keep!(space_before),
            space_after: keep!(space_after),
            contextual_spacing: keep!(contextual_spacing),
            line_spacing: keep!(line_spacing),
            widow_control: keep!(widow_control),
            keep_with_next: keep!(keep_with_next),
            keep_lines_together: keep!(keep_lines_together),
            page_break_before: keep!(page_break_before),
            suppress_line_numbers: keep!(suppress_line_numbers),
            dont_hyphenate: keep!(dont_hyphenate),
        }
    }

    fn show(&mut self, ctx: &egui::Context, cx: &mut DialogCx) -> bool {
        let t = cx.tokens;
        let units = cx.view.units;
        let mut apply = None;
        let keep = modal(ctx, "dialog.paragraph", "Paragraph", 500.0, t, |ui| {
            tabs(
                ui,
                t,
                &mut self.tab,
                &["Indents and Spacing", "Line and Page Breaks"],
            );
            if self.tab == 0 {
                section(ui, t, "General");
                egui::Grid::new("para.general")
                    .num_columns(4)
                    .spacing([10.0, 6.0])
                    .show(ui, |ui| {
                        label(ui, t, "Alignment:");
                        let names = [
                            (Justify::Left, "Left"),
                            (Justify::Center, "Centered"),
                            (Justify::Right, "Right"),
                            (Justify::Both, "Justified"),
                        ];
                        let current = names
                            .iter()
                            .find(|(j, _)| *j == self.alignment)
                            .map_or("Left", |(_, l)| l);
                        let align = egui::ComboBox::from_id_salt("para.align")
                            .selected_text(current)
                            .width(110.0)
                            .show_ui(ui, |ui| {
                                for (j, l) in names {
                                    ui.selectable_value(&mut self.alignment, j, l);
                                }
                            });
                        // Word starts on Alignment.
                        initial_focus(&align.response, None);
                        combo_keys(&align.response, &mut self.alignment, &names.map(|(j, _)| j));
                        label(ui, t, "Outline level:");
                        let lvl = |l: u8| {
                            if l >= 9 {
                                "Body Text".to_owned()
                            } else {
                                format!("Level {}", l + 1)
                            }
                        };
                        let levels = OUTLINE_LEVELS;
                        let combo = egui::ComboBox::from_id_salt("para.outline")
                            .selected_text(lvl(self.outline))
                            .width(100.0)
                            .show_ui(ui, |ui| {
                                for &l in &levels {
                                    ui.selectable_value(&mut self.outline, l, lvl(l));
                                }
                            });
                        combo_keys(&combo.response, &mut self.outline, &levels);
                        ui.end_row();
                    });
                section(ui, t, "Indentation");
                egui::Grid::new("para.indent")
                    .num_columns(4)
                    .spacing([10.0, 6.0])
                    .show(ui, |ui| {
                        label(ui, t, "Before text:");
                        length(ui, &mut self.left, units, -1584.0..=1584.0, 7.2);
                        label(ui, t, "Special:");
                        let combo = egui::ComboBox::from_id_salt("para.special")
                            .selected_text(["(none)", "First line", "Hanging"][self.special])
                            .width(100.0)
                            .show_ui(ui, |ui| {
                                for (i, l) in ["(none)", "First line", "Hanging"].iter().enumerate()
                                {
                                    ui.selectable_value(&mut self.special, i, *l);
                                }
                            });
                        combo_keys(&combo.response, &mut self.special, &[0, 1, 2]);
                        ui.end_row();
                        label(ui, t, "After text:");
                        length(ui, &mut self.right, units, -1584.0..=1584.0, 7.2);
                        label(ui, t, "By:");
                        length(ui, &mut self.by, units, 0.0..=1584.0, 7.2);
                        ui.end_row();
                    });
                ui_kit::checkbox(ui, t, &mut self.mirror, "Mirror indents");
                section(ui, t, "Spacing");
                egui::Grid::new("para.spacing")
                    .num_columns(4)
                    .spacing([10.0, 6.0])
                    .show(ui, |ui| {
                        label(ui, t, "Before:");
                        length(
                            ui,
                            &mut self.before,
                            MeasurementUnit::Points,
                            0.0..=1584.0,
                            6.0,
                        );
                        label(ui, t, "Line spacing:");
                        let line_default = |i: usize| match i {
                            0 => 1.0,
                            1 => 1.5,
                            2 => 2.0,
                            3 | 4 => 12.0,
                            _ => 3.0,
                        };
                        let combo = egui::ComboBox::from_id_salt("para.line")
                            .selected_text(LINE_KINDS[self.line_kind])
                            .width(100.0)
                            .show_ui(ui, |ui| {
                                for (i, l) in LINE_KINDS.iter().enumerate() {
                                    if ui.selectable_value(&mut self.line_kind, i, *l).changed() {
                                        self.at = line_default(i);
                                    }
                                }
                            });
                        let kinds: Vec<usize> = (0..LINE_KINDS.len()).collect();
                        if combo_keys(&combo.response, &mut self.line_kind, &kinds) {
                            self.at = line_default(self.line_kind);
                        }
                        ui.end_row();
                        label(ui, t, "After:");
                        length(
                            ui,
                            &mut self.after,
                            MeasurementUnit::Points,
                            0.0..=1584.0,
                            6.0,
                        );
                        label(ui, t, "At:");
                        if self.line_kind >= 3 && self.line_kind <= 4 {
                            length(ui, &mut self.at, MeasurementUnit::Points, 0.7..=1584.0, 1.0);
                        } else {
                            ui.add_enabled(
                                self.line_kind == 5,
                                egui::DragValue::new(&mut self.at)
                                    .range(0.06..=132.0)
                                    .speed(0.01)
                                    .fixed_decimals(2),
                            );
                        }
                        ui.end_row();
                    });
                ui_kit::checkbox(
                    ui,
                    t,
                    &mut self.contextual,
                    "Don't add space between paragraphs of the same style",
                );
            } else {
                section(ui, t, "Pagination");
                ui_kit::checkbox(ui, t, &mut self.widow, "Widow/Orphan control");
                ui_kit::checkbox(ui, t, &mut self.keep_next, "Keep with next");
                ui_kit::checkbox(ui, t, &mut self.keep_lines, "Keep lines together");
                ui_kit::checkbox(ui, t, &mut self.page_break, "Page break before");
                section(ui, t, "Formatting exceptions");
                ui_kit::checkbox(ui, t, &mut self.suppress, "Suppress line numbers");
                ui_kit::checkbox(ui, t, &mut self.no_hyphen, "Don't hyphenate");
            }
            section(ui, t, "Preview");
            paragraph_preview(ui, t, self);
            match buttons(ui, t, &["OK", "Cancel"]) {
                Some(0) => {
                    apply = Some(self.changed());
                    false
                }
                Some(_) => false,
                None => true,
            }
        });
        if let Some(p) = apply {
            cx.out
                .push(DialogOutcome::Command(AppCommand::ApplyParagraph(p)));
        }
        keep
    }
}

fn paragraph_preview(ui: &mut Ui, t: &Tokens, d: &ParagraphDialog) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 72.0), Sense::hover());
    ui.painter().rect_filled(r, 2.0, Color32::WHITE);
    ui.painter()
        .rect_stroke(r, 2.0, Stroke::new(1.0, t.field_border), StrokeKind::Inside);
    let inner = r.shrink2(vec2(14.0, 8.0));
    let scale = 0.25;
    let grey = Color32::from_gray(0xC8);
    let dark = Color32::from_gray(0x50);
    let mut y = inner.top() + 2.0;
    let line =
        |y: f32, x0: f32, x1: f32, c: Color32| ui.painter().hline(x0..=x1, y, Stroke::new(2.0, c));
    line(y, inner.left(), inner.right(), grey);
    y += 6.0 + d.before * scale;
    let gap = match d.line_kind {
        1 => 9.0,
        2 => 12.0,
        5 => 6.0 * d.at.clamp(0.5, 3.0),
        _ => 6.0,
    };
    for i in 0..4 {
        let x0 = inner.left()
            + (d.left * scale)
            + if (i == 0 && d.special == 1) || (i > 0 && d.special == 2) {
                d.by * scale
            } else {
                0.0
            };
        let x1 = inner.right() - d.right * scale - if i == 3 { inner.width() * 0.4 } else { 0.0 };
        let (x0, x1) = match d.alignment {
            Justify::Center => {
                let w = (x1 - x0) * 0.8;
                let c = (x0 + x1) / 2.0;
                (c - w / 2.0, c + w / 2.0)
            }
            Justify::Right if i == 3 => (
                inner.left() + inner.width() * 0.4,
                inner.right() - d.right * scale,
            ),
            _ => (x0, x1),
        };
        if y < inner.bottom() {
            line(y, x0.min(x1), x1.max(x0), dark);
        }
        y += gap;
    }
    y += d.after * scale;
    if y < inner.bottom() {
        line(y, inner.left(), inner.right(), grey);
    }
}

// ---------------------------------------------------------------------------------------
// Page Setup
// ---------------------------------------------------------------------------------------

struct PageSetupDialog {
    tab: usize,
    s: PageSetupSettings,
    paper: Option<PaperSize>,
}

impl PageSetupDialog {
    fn from_state(state: &RibbonState, tab: usize) -> Self {
        let page = &state.page;
        let mut s = PageSetupSettings {
            orientation: page.orientation,
            paper_width: page.size.0,
            paper_height: page.size.1,
            ..PageSetupSettings::default()
        };
        if let Some(m) = page.margins {
            let (t, b, l, r) = m.points(false);
            s.top = t;
            s.bottom = b;
            s.left = l;
            s.right = r;
            s.mirror_margins = m.mirrored();
        }
        s.header_distance = state.header_footer.header_distance;
        s.footer_distance = state.header_footer.footer_distance;
        s.different_first_page = state.header_footer.different_first_page;
        s.different_odd_even = state.header_footer.different_odd_even;
        Self {
            tab: tab.min(2),
            s,
            paper: page.paper,
        }
    }

    fn show(&mut self, ctx: &egui::Context, cx: &mut DialogCx) -> bool {
        let t = cx.tokens;
        let units = cx.view.units;
        let mut apply = false;
        let keep = modal(ctx, "dialog.pagesetup", "Page Setup", 480.0, t, |ui| {
            tabs(ui, t, &mut self.tab, &["Margins", "Paper", "Layout"]);
            let s = &mut self.s;
            match self.tab {
                0 => {
                    section(ui, t, "Margins");
                    egui::Grid::new("ps.margins")
                        .num_columns(4)
                        .spacing([10.0, 6.0])
                        .show(ui, |ui| {
                            label(ui, t, "Top:");
                            let top = length(ui, &mut s.top, units, -1584.0..=1584.0, 7.2);
                            // Word starts in Top with its value selected.
                            initial_focus(&top, Some(&units.format(s.top)));
                            label(ui, t, "Bottom:");
                            length(ui, &mut s.bottom, units, -1584.0..=1584.0, 7.2);
                            ui.end_row();
                            label(ui, t, if s.mirror_margins { "Inside:" } else { "Left:" });
                            length(ui, &mut s.left, units, 0.0..=1584.0, 7.2);
                            label(
                                ui,
                                t,
                                if s.mirror_margins {
                                    "Outside:"
                                } else {
                                    "Right:"
                                },
                            );
                            length(ui, &mut s.right, units, 0.0..=1584.0, 7.2);
                            ui.end_row();
                            label(ui, t, "Gutter:");
                            length(ui, &mut s.gutter, units, 0.0..=1584.0, 7.2);
                            ui.end_row();
                        });
                    section(ui, t, "Orientation");
                    ui.horizontal(|ui| {
                        for (o, l) in [
                            (Orientation::Portrait, "Portrait"),
                            (Orientation::Landscape, "Landscape"),
                        ] {
                            if ui_kit::radio(ui, t, s.orientation == o, l).clicked()
                                && s.orientation != o
                            {
                                s.orientation = o;
                                std::mem::swap(&mut s.paper_width, &mut s.paper_height);
                            }
                            ui.add_space(16.0);
                        }
                    });
                    section(ui, t, "Pages");
                    ui.horizontal(|ui| {
                        label(ui, t, "Multiple pages:");
                        let combo = egui::ComboBox::from_id_salt("ps.multiple")
                            .selected_text(if s.mirror_margins {
                                "Mirror margins"
                            } else {
                                "Normal"
                            })
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut s.mirror_margins, false, "Normal");
                                ui.selectable_value(&mut s.mirror_margins, true, "Mirror margins");
                            });
                        combo_keys(&combo.response, &mut s.mirror_margins, &[false, true]);
                    });
                }
                1 => {
                    section(ui, t, "Paper size");
                    let current = self
                        .paper
                        .map_or_else(|| "Custom size".to_owned(), |p| p.label().to_owned());
                    egui::ComboBox::from_id_salt("ps.paper")
                        .selected_text(current)
                        .width(200.0)
                        .show_ui(ui, |ui| {
                            for p in PaperSize::ALL {
                                if ui
                                    .selectable_label(
                                        self.paper == Some(p),
                                        format!("{} ({})", p.label(), p.dimensions_label()),
                                    )
                                    .clicked()
                                {
                                    self.paper = Some(p);
                                    let (w, h) = p.inches();
                                    let (w, h) = (w * 72.0, h * 72.0);
                                    (s.paper_width, s.paper_height) =
                                        if s.orientation == Orientation::Portrait {
                                            (w, h)
                                        } else {
                                            (h, w)
                                        };
                                }
                            }
                        });
                    egui::Grid::new("ps.paper.size")
                        .num_columns(2)
                        .spacing([10.0, 6.0])
                        .show(ui, |ui| {
                            label(ui, t, "Width:");
                            if length(ui, &mut s.paper_width, units, 7.2..=1584.0, 7.2).changed() {
                                self.paper = None;
                            }
                            ui.end_row();
                            label(ui, t, "Height:");
                            if length(ui, &mut s.paper_height, units, 7.2..=1584.0, 7.2).changed() {
                                self.paper = None;
                            }
                            ui.end_row();
                        });
                }
                _ => {
                    section(ui, t, "Section");
                    let starts = [
                        (SectionStart::Continuous, "Continuous"),
                        (SectionStart::NextPage, "New page"),
                        (SectionStart::EvenPage, "Even page"),
                        (SectionStart::OddPage, "Odd page"),
                    ];
                    ui.horizontal(|ui| {
                        label(ui, t, "Section start:");
                        let current = starts
                            .iter()
                            .find(|(st, _)| *st == s.section_start)
                            .map_or("New page", |(_, l)| l);
                        let combo = egui::ComboBox::from_id_salt("ps.start")
                            .selected_text(current)
                            .show_ui(ui, |ui| {
                                for (st, l) in starts {
                                    ui.selectable_value(&mut s.section_start, st, l);
                                }
                            });
                        combo_keys(
                            &combo.response,
                            &mut s.section_start,
                            &starts.map(|(st, _)| st),
                        );
                    });
                    section(ui, t, "Headers and footers");
                    ui_kit::checkbox(ui, t, &mut s.different_odd_even, "Different odd and even");
                    ui_kit::checkbox(ui, t, &mut s.different_first_page, "Different first page");
                    egui::Grid::new("ps.hf")
                        .num_columns(2)
                        .spacing([10.0, 6.0])
                        .show(ui, |ui| {
                            label(ui, t, "From edge: Header:");
                            length(ui, &mut s.header_distance, units, 0.0..=1584.0, 7.2);
                            ui.end_row();
                            label(ui, t, "Footer:");
                            length(ui, &mut s.footer_distance, units, 0.0..=1584.0, 7.2);
                            ui.end_row();
                        });
                    section(ui, t, "Page");
                    let aligns = [
                        (VerticalAlignment::Top, "Top"),
                        (VerticalAlignment::Center, "Center"),
                        (VerticalAlignment::Justified, "Justified"),
                        (VerticalAlignment::Bottom, "Bottom"),
                    ];
                    ui.horizontal(|ui| {
                        label(ui, t, "Vertical alignment:");
                        let current = aligns
                            .iter()
                            .find(|(a, _)| *a == s.vertical_alignment)
                            .map_or("Top", |(_, l)| l);
                        let combo = egui::ComboBox::from_id_salt("ps.valign")
                            .selected_text(current)
                            .show_ui(ui, |ui| {
                                for (a, l) in aligns {
                                    ui.selectable_value(&mut s.vertical_alignment, a, l);
                                }
                            });
                        combo_keys(
                            &combo.response,
                            &mut s.vertical_alignment,
                            &aligns.map(|(a, _)| a),
                        );
                    });
                }
            }
            section(ui, t, "Preview");
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 96.0), Sense::hover());
            let ratio = s.paper_width / s.paper_height.max(1.0);
            let h = 86.0;
            let page = Rect::from_center_size(r.center(), vec2(h * ratio, h));
            ui.painter().rect_filled(page, 0.0, Color32::WHITE);
            ui.painter()
                .rect_stroke(page, 0.0, Stroke::new(1.0, t.muted), StrokeKind::Inside);
            let k = h / s.paper_height.max(1.0);
            let text = Rect::from_min_max(
                page.min + vec2(s.left * k, s.top * k),
                page.max - vec2(s.right * k, s.bottom * k),
            );
            if text.is_positive() {
                for i in 0..((text.height() / 4.0) as i32) {
                    ui.painter().hline(
                        text.x_range(),
                        text.top() + i as f32 * 4.0 + 2.0,
                        Stroke::new(1.0, Color32::from_gray(0xB0)),
                    );
                }
            }
            ui.horizontal(|ui| {
                label(ui, t, "Apply to:");
                let names = [
                    (ApplyTo::WholeDocument, "Whole document"),
                    (ApplyTo::ThisSection, "This section"),
                    (ApplyTo::ThisPointForward, "This point forward"),
                ];
                let current = names
                    .iter()
                    .find(|(a, _)| *a == s.apply_to)
                    .map_or("Whole document", |(_, l)| l);
                let combo = egui::ComboBox::from_id_salt("ps.apply")
                    .selected_text(current)
                    .show_ui(ui, |ui| {
                        for (a, l) in names {
                            ui.selectable_value(&mut s.apply_to, a, l);
                        }
                    });
                combo_keys(&combo.response, &mut s.apply_to, &names.map(|(a, _)| a));
            });
            match buttons(ui, t, &["OK", "Cancel"]) {
                Some(0) => {
                    apply = true;
                    false
                }
                Some(_) => false,
                None => true,
            }
        });
        if apply {
            cx.out
                .push(DialogOutcome::Command(AppCommand::ApplyPageSetup(
                    self.s.clone(),
                )));
        }
        keep
    }
}

// ---------------------------------------------------------------------------------------
// Insert Table
// ---------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
struct InsertTableDialog {
    cols: u16,
    rows: u16,
    autofit: usize,
    remember: bool,
    /// OK was pressed (the table goes in).
    inserted: bool,
}

impl Default for InsertTableDialog {
    fn default() -> Self {
        Self {
            cols: 5,
            rows: 2,
            autofit: 0,
            remember: false,
            inserted: false,
        }
    }
}

impl InsertTableDialog {
    fn show(&mut self, ctx: &egui::Context, cx: &mut DialogCx) -> bool {
        let t = cx.tokens;
        let mut insert = false;
        let keep = modal(ctx, "dialog.inserttable", "Insert Table", 340.0, t, |ui| {
            section(ui, t, "Table size");
            egui::Grid::new("it.size")
                .num_columns(2)
                .spacing([16.0, 6.0])
                .show(ui, |ui| {
                    label(ui, t, "Number of columns:");
                    let r = ui.add(
                        egui::DragValue::new(&mut self.cols)
                            .range(1..=63)
                            .speed(0.1),
                    );
                    initial_focus(&r, Some(&self.cols.to_string()));
                    ui.end_row();
                    label(ui, t, "Number of rows:");
                    ui.add(
                        egui::DragValue::new(&mut self.rows)
                            .range(1..=32767)
                            .speed(0.1),
                    );
                    ui.end_row();
                });
            section(ui, t, "AutoFit behavior");
            for (i, l) in [
                "Fixed column width: Auto",
                "AutoFit to contents",
                "AutoFit to window",
            ]
            .iter()
            .enumerate()
            {
                if ui_kit::radio(ui, t, self.autofit == i, l).clicked() {
                    self.autofit = i;
                }
            }
            ui.add_space(4.0);
            ui_kit::checkbox(
                ui,
                t,
                &mut self.remember,
                "Remember dimensions for new tables",
            );
            match buttons(ui, t, &["OK", "Cancel"]) {
                Some(0) => {
                    insert = true;
                    false
                }
                Some(_) => false,
                None => true,
            }
        });
        self.inserted = insert;
        if insert {
            cx.out.push(DialogOutcome::Command(AppCommand::InsertTable {
                rows: self.rows,
                cols: self.cols,
            }));
            match self.autofit {
                1 => cx.out.push(DialogOutcome::Command(AppCommand::AutoFit(
                    AutoFitKind::Contents,
                ))),
                2 => cx.out.push(DialogOutcome::Command(AppCommand::AutoFit(
                    AutoFitKind::Window,
                ))),
                _ => {}
            }
        }
        keep
    }
}

// ---------------------------------------------------------------------------------------
// Find and Replace (modeless)
// ---------------------------------------------------------------------------------------

#[derive(Clone, Default)]
struct FindDialog {
    tab: usize,
    query: FindQuery,
    replace: String,
    more: bool,
    goto_kind: GoToKind,
    goto_value: String,
    focus: bool,
    /// Alt+I: the keyboard goes to "Replace with" (its text selected).
    focus_replace: bool,
    /// The window has the user's attention: one of its fields has focus or the last
    /// click was in it. Enter then runs the default button and Esc closes it.
    active: bool,
    /// Frames left in which the window moves off the match (or Go To target) that the
    /// last Find Next selected, once the document has scrolled to it.
    avoid_frames: u8,
    /// A control of the window had the keyboard at the end of the last frame (egui drops
    /// the focus on Esc before the window runs).
    keyboard: bool,
    /// The window's first and last controls in Tab order (the Find tab, and Cancel or
    /// Close), as last shown: Tab and Shift+Tab go round between them and never leave
    /// the window ([`Dialogs::keep_tab_in_find`]).
    tab_ring: Option<(Id, Id)>,
}

/// Keys [`take_find_keys`] took for Find and Replace this frame.
#[derive(Default)]
struct FindKeys {
    /// Ctrl+F (0), Ctrl+H (1), Ctrl+G or F5 (2).
    tab: Option<usize>,
    /// The letter of an Alt access key (lowercase).
    access: Option<char>,
}

/// Find and Replace's Alt access keys, Word's underlined letters: the Find (D), Replace
/// (P) and Go To (G) tabs, Find what (N), Replace with (I), More (M) / Less (L), Find
/// Next (F), Replace (R) and Replace All (A); and under More, Match case (H), Find whole
/// words only (Y), Use wildcards (U), Match prefix (X), Match suffix (T), Ignore
/// punctuation characters (S) and Ignore white-space characters (W).
const FIND_ACCESS_KEYS: [(egui::Key, char); 17] = [
    (egui::Key::D, 'd'),
    (egui::Key::P, 'p'),
    (egui::Key::G, 'g'),
    (egui::Key::N, 'n'),
    (egui::Key::I, 'i'),
    (egui::Key::M, 'm'),
    (egui::Key::L, 'l'),
    (egui::Key::F, 'f'),
    (egui::Key::R, 'r'),
    (egui::Key::A, 'a'),
    (egui::Key::H, 'h'),
    (egui::Key::Y, 'y'),
    (egui::Key::U, 'u'),
    (egui::Key::X, 'x'),
    (egui::Key::T, 't'),
    (egui::Key::S, 's'),
    (egui::Key::W, 'w'),
];

/// Take Find and Replace's keys out of this frame's input: with `ctrl` (a box has the
/// keyboard) Ctrl+F/H/G, F5 and egui's line-deleting Ctrl+K/Ctrl+U; with `alt` the
/// access keys.
fn take_find_keys(ctx: &egui::Context, ctrl: bool, alt: bool) -> FindKeys {
    use egui::{Key as K, Modifiers as M};
    let mut keys = FindKeys::default();
    if ctrl {
        for (key, tab) in [(K::F, 0), (K::H, 1), (K::G, 2)] {
            if take_key(ctx, key, M::CTRL) {
                keys.tab = Some(tab);
            }
        }
        if take_key(ctx, K::F5, M::NONE) {
            keys.tab = Some(2);
        }
        take_key(ctx, K::K, M::CTRL);
        take_key(ctx, K::U, M::CTRL);
    }
    if alt {
        for (key, letter) in FIND_ACCESS_KEYS {
            if take_key(ctx, key, M::ALT) {
                keys.access = Some(letter);
            }
        }
    }
    keys
}

/// Remove a press of `key` with exactly `mods` (Ctrl, Alt and Shift compared) from this
/// frame's events, with the text event an Alt chord may bring along. Returns whether
/// there was one.
fn take_key(ctx: &egui::Context, key: egui::Key, mods: egui::Modifiers) -> bool {
    ctx.input_mut(|i| {
        let Some(at) = i.events.iter().position(|e| {
            matches!(e, egui::Event::Key { key: k, pressed: true, modifiers, .. }
                if *k == key
                    && modifiers.ctrl == mods.ctrl
                    && modifiers.alt == mods.alt
                    && modifiers.shift == mods.shift)
        }) else {
            return false;
        };
        i.events.remove(at);
        if matches!(i.events.get(at), Some(egui::Event::Text(_))) {
            i.events.remove(at);
        }
        true
    })
}

/// Where a window at `win` goes so it no longer covers `target` (below the target when
/// it fits, else above), or `None` when it does not cover it.
fn dodge(win: Rect, target: Rect, screen: Rect) -> Option<egui::Pos2> {
    if !win.expand(8.0).intersects(target) {
        return None;
    }
    let below = target.bottom() + 24.0;
    let y = if below + win.height() <= screen.bottom() {
        below
    } else {
        (target.top() - 24.0 - win.height()).max(screen.top())
    };
    Some(pos2(win.left(), y))
}

/// Ids of the Find and Replace text fields.
const FIND_FIELDS: [&str; 3] = ["find.what", "find.with", "find.goto"];
/// Id of the Find and Replace window (and of its layer).
const FIND_WINDOW: &str = "dialog.find";

/// Whether `id` is one of Find and Replace's boxes (they take Ctrl+H themselves, to
/// pick the Replace tab).
pub fn is_find_field(id: Id) -> bool {
    FIND_FIELDS.iter().any(|f| id == Id::new(*f))
}

/// Whether `focused` is in the Find and Replace window: a box, or a button or check box
/// the keyboard reached with Tab.
fn focus_in_find_window(ctx: &egui::Context, focused: Option<Id>) -> bool {
    focused.is_some_and(|id| {
        is_find_field(id)
            || ctx
                .read_response(id)
                .is_some_and(|r| r.layer_id.id == Id::new(FIND_WINDOW))
    })
}

/// Width of a row of dialog buttons `(label, min width, primary)` as
/// [`ui_kit::primary_button`] and [`ui_kit::secondary_button`] draw them.
fn button_row_width(ui: &Ui, row: &[(&str, f32, bool)]) -> f32 {
    let gap = ui.spacing().item_spacing.x;
    let buttons: f32 = row
        .iter()
        .map(|(label, min, primary)| {
            let font = if *primary {
                fonts::semibold(13.0)
            } else {
                fonts::ui(13.0)
            };
            (ui_kit::label_width(ui, label, font) + 28.0).max(*min)
        })
        .sum();
    buttons + gap * row.len().saturating_sub(1) as f32
}

impl FindDialog {
    /// Whether the window has the keyboard: `focused` is one of its controls, or nothing
    /// is focused and the window had it last (egui drops the focus on Esc) or was
    /// clicked last.
    fn has_keyboard(&self, ctx: &egui::Context, focused: Option<Id>) -> bool {
        focus_in_find_window(ctx, focused) || (focused.is_none() && (self.keyboard || self.active))
    }

    /// Returns false once closed. `blocked`: a modal dialog is open over the window.
    fn show(&mut self, ctx: &egui::Context, cx: &mut DialogCx, blocked: bool) -> bool {
        let t = cx.tokens;
        let mut open = true;
        let mut close = false;
        // Read before the window runs: a field gives focus up on the Enter that this
        // frame's default-button press is for.
        let focused = ctx.memory(|m| m.focused());
        let field_had_focus = FIND_FIELDS.iter().any(|f| {
            let id = Id::new(*f);
            focused == Some(id) || ctx.memory(|m| m.had_focus_last_frame(id))
        });
        let enter = !blocked
            && (self.active || field_had_focus)
            && (focused.is_none() || field_had_focus)
            && ctx.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.any());
        // Word's keys in the window, taken out of the input before the boxes see them:
        // Ctrl+F / Ctrl+H / Ctrl+G (F5) in a box pick that tab and select its first box
        // (egui's text box would delete a character on Ctrl+H, or the line on Ctrl+K and
        // Ctrl+U), and Alt+letter runs a control by its access key.
        let in_field = FIND_FIELDS.iter().any(|f| focused == Some(Id::new(*f)));
        // The access keys work from every control of the window (Word), also after Tab
        // took the keyboard to a button or a check box.
        let in_window = self.has_keyboard(ctx, focused);
        let keys = if blocked {
            FindKeys::default()
        } else {
            take_find_keys(ctx, in_field, in_window)
        };
        let tab_key = match keys.access {
            Some('d') => Some(0),
            Some('p') => Some(1),
            Some('g') => Some(2),
            _ => keys.tab,
        };
        if let Some(tab) = tab_key {
            self.tab = tab;
            self.focus = true;
        }
        let access = |c: char| tab_key.is_none() && keys.access == Some(c);
        if self.tab < 2 && access('n') {
            self.focus = true;
        }
        if self.tab == 1 && access('i') {
            self.focus_replace = true;
        }
        if self.tab < 2 && self.more {
            // The Search Options check boxes (greyed out ones, under Use wildcards, don't
            // take their key).
            let plain = !self.query.use_wildcards;
            let q = &mut self.query;
            for (letter, value, enabled) in [
                ('h', &mut q.match_case, plain),
                ('y', &mut q.whole_words, plain),
                ('u', &mut q.use_wildcards, true),
                ('x', &mut q.match_prefix, plain),
                ('t', &mut q.match_suffix, plain),
                ('s', &mut q.ignore_punctuation, plain),
                ('w', &mut q.ignore_white_space, plain),
            ] {
                if enabled && access(letter) {
                    *value = !*value;
                }
            }
        }
        let mut clicked_button = false;
        let mut ring_first = None;
        let mut ring_last = None;
        let mut default_button = false;
        // The 13.5 pt semibold title of the other dialogs, not egui's large heading.
        // Word moves the window off the match it just selected.
        let mut move_to = None;
        if self.avoid_frames > 0 {
            self.avoid_frames -= 1;
            let shown = ctx.memory(|m| m.area_rect(Id::new("dialog.find")));
            if let (Some(target), Some(win)) = (cx.selection_rect, shown) {
                move_to = dodge(win, target, ctx.content_rect());
                if move_to.is_some() {
                    self.avoid_frames = 0;
                }
            }
        }
        let mut builder = egui::Window::new(
            RichText::new("Find and Replace")
                .font(fonts::semibold(13.5))
                .color(t.text),
        )
        .id(Id::new("dialog.find"))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .default_width(460.0)
        .default_pos(ctx.content_rect().center() - vec2(240.0, 220.0))
        .frame(
            Frame::window(&ctx.global_style())
                .fill(t.window)
                .inner_margin(Margin::same(14)),
        );
        if let Some(p) = move_to {
            // egui 0.36 puts a title-bar-dragged window back where it was after
            // `current_pos`; for this one frame the window is not in that mode.
            builder = builder
                .current_pos(p)
                .drag_area(egui::containers::WindowDrag::Anywhere);
        }
        let mut stepped = false;
        let window = builder
            .show(ctx, |ui| {
                ui.set_width(440.0);
                let tab = self.tab;
                ring_first = tabs(ui, t, &mut self.tab, &["Fin&d", "Re&place", "&Go To"]);
                if self.tab != tab {
                    // Word puts the caret in the new tab's first box.
                    self.focus = true;
                }
                if self.tab < 2 {
                    egui::Grid::new("find.fields").num_columns(2).spacing([10.0, 8.0]).show(ui, |ui| {
                        label(ui, t, "Fi&nd what:");
                        let r = ui.add(egui::TextEdit::singleline(&mut self.query.text).desired_width(320.0).id(Id::new("find.what")));
                        select_when_tabbed_into(&r, &self.query.text);
                        if self.focus {
                            // The text is selected, so a new search replaces the last one.
                            r.request_focus();
                            select_all_text(ui.ctx(), r.id, &self.query.text);
                            self.focus = false;
                        }
                        ui.end_row();
                        if self.tab == 1 {
                            label(ui, t, "Replace w&ith:");
                            let r = ui.add(egui::TextEdit::singleline(&mut self.replace).desired_width(320.0).id(Id::new("find.with")));
                            select_when_tabbed_into(&r, &self.replace);
                            if self.focus_replace {
                                r.request_focus();
                                select_all_text(ui.ctx(), r.id, &self.replace);
                                self.focus_replace = false;
                            }
                            ui.end_row();
                        }
                    });
                    if self.more {
                        section(ui, t, "Search Options");
                        ui.columns(2, |cols| {
                            // A wildcard search is always case-sensitive and works on its own:
                            // the options it can't combine with are greyed out (Word).
                            let plain = !self.query.use_wildcards;
                            let q = &mut self.query;
                            ui_kit::checkbox_enabled(&mut cols[0], t, &mut q.match_case, "Matc&h case", plain);
                            ui_kit::checkbox_enabled(&mut cols[0], t, &mut q.whole_words, "Find whole words onl&y", plain);
                            ui_kit::checkbox(&mut cols[0], t, &mut q.use_wildcards, "&Use wildcards");
                            ui_kit::checkbox_enabled(&mut cols[1], t, &mut q.match_prefix, "Match prefi&x", plain);
                            ui_kit::checkbox_enabled(&mut cols[1], t, &mut q.match_suffix, "Ma&tch suffix", plain);
                            ui_kit::checkbox_enabled(&mut cols[1], t, &mut q.ignore_punctuation, "Ignore punctuation character&s", plain);
                            ui_kit::checkbox_enabled(&mut cols[1], t, &mut q.ignore_white_space, "Ignore &white-space characters", plain);
                        });
                    }
                    ui.add_space(10.0);
                    ui.horizontal(|ui| {
                        let more_key = access(if self.more { 'l' } else { 'm' });
                        if ui_kit::secondary_button(ui, t, if self.more { "<< &Less" } else { "&More >>" }, 84.0).clicked() || more_key {
                            self.more = !self.more;
                        }
                        // Right-aligned, but made left to right so Tab goes More, Replace,
                        // Replace All, Find Next, Cancel (Word).
                        let row: &[(&str, f32, bool)] = if self.tab == 1 {
                            &[("&Replace", 80.0, false), ("Replace &All", 90.0, false), ("&Find Next", 90.0, true), ("Cancel", 76.0, false)]
                        } else {
                            &[("&Find Next", 90.0, true), ("Cancel", 76.0, false)]
                        };
                        ui.add_space((ui.available_width() - button_row_width(ui, row)).max(0.0));
                        let has_text = !self.query.text.is_empty();
                        if self.tab == 1 {
                            let q = ReplaceQuery { find: self.query.clone(), replace_with: self.replace.clone() };
                            // Viewing: Find Next still works, replacing does not (Word).
                            let editable = !cx.state.read_only;
                            let one = ui.add_enabled_ui(editable, |ui| ui_kit::secondary_button(ui, t, "&Replace", 80.0)).inner;
                            let one_key = editable && access('r');
                            clicked_button |= one.clicked();
                            if (one.clicked() || one_key) && has_text {
                                default_button |= one_key;
                                stepped = true;
                                cx.out.push(DialogOutcome::Command(AppCommand::ReplaceOne(q.clone())));
                            }
                            let all = ui.add_enabled_ui(editable, |ui| ui_kit::secondary_button(ui, t, "Replace &All", 90.0)).inner;
                            let all_key = editable && access('a');
                            clicked_button |= all.clicked();
                            if (all.clicked() || all_key) && has_text {
                                default_button |= all_key;
                                cx.out.push(DialogOutcome::Command(AppCommand::ReplaceAll(q)));
                            }
                        }
                        let find_next = ui_kit::primary_button(ui, t, "&Find Next", 90.0).clicked();
                        let cancel = ui_kit::secondary_button(ui, t, "Cancel", 76.0);
                        ring_last = Some(cancel.id);
                        let cancel = cancel.clicked();
                        if cancel {
                            close = true;
                        }
                        clicked_button |= find_next || cancel;
                        // Enter is Find Next, the default button on both tabs (Word). An
                        // access key, like Enter, leaves the keyboard in Find what.
                        if (find_next || access('f') || (enter && !clicked_button)) && has_text {
                            default_button = !find_next;
                            stepped = true;
                            cx.out.push(DialogOutcome::Command(AppCommand::FindWith(self.query.clone())));
                        }
                    });
                } else {
                    ui.horizontal_top(|ui| {
                        ui.vertical(|ui| {
                            ui.set_width(150.0);
                            label(ui, t, "Go to what:");
                            // One Tab stop; Up and Down pick what to go to (Word).
                            let kinds: Vec<GoToKind> = GoToKind::ALL.into_iter().filter(|k| k.browsable()).collect();
                            let names: Vec<String> = kinds.iter().map(|k| k.label().to_owned()).collect();
                            let shown = kinds.iter().position(|k| *k == self.goto_kind);
                            if let Some(i) = list_box(ui, t, Id::new("find.goto.kind"), &names, shown, 150.0, false).picked {
                                self.goto_kind = kinds[i];
                            }
                        });
                        ui.vertical(|ui| {
                            label(ui, t, &format!("Enter {} number:", self.goto_kind.label().to_lowercase()));
                            let r = ui.add(egui::TextEdit::singleline(&mut self.goto_value).desired_width(250.0).id(Id::new("find.goto")));
                            select_when_tabbed_into(&r, &self.goto_value);
                            if self.focus {
                                r.request_focus();
                                select_all_text(ui.ctx(), r.id, &self.goto_value);
                                self.focus = false;
                            }
                            ui.label(RichText::new("Enter + and - to move relative to the current location. Example: +4 will move forward four items.").font(fonts::ui(11.5)).color(t.muted));
                        });
                    });
                    ui.add_space(10.0);
                    // Left to right, so Tab goes Previous, Next (Go To), Close (Word).
                    ui.horizontal(|ui| {
                        let label = if self.goto_value.trim().is_empty() { "Next" } else { "Go To" };
                        let row = [("Previous", 80.0, false), (label, 80.0, true), ("Close", 76.0, false)];
                        ui.add_space((ui.available_width() - button_row_width(ui, &row)).max(0.0));
                        let previous = ui_kit::secondary_button(ui, t, "Previous", 80.0).clicked();
                        if previous {
                            cx.out.push(DialogOutcome::Command(AppCommand::GoToTarget(GoToTarget { kind: self.goto_kind, value: "-1".into() })));
                        }
                        let go = ui_kit::primary_button(ui, t, label, 80.0).clicked();
                        let close_button = ui_kit::secondary_button(ui, t, "Close", 76.0);
                        ring_last = Some(close_button.id);
                        let close_clicked = close_button.clicked();
                        if close_clicked {
                            close = true;
                        }
                        clicked_button |= previous || close_clicked;
                        if go || (enter && !clicked_button) {
                            default_button = !go;
                            stepped = true;
                            cx.out.push(DialogOutcome::Command(AppCommand::GoToTarget(GoToTarget { kind: self.goto_kind, value: self.goto_value.trim().to_owned() })));
                        }
                    });
                }
            });
        if stepped {
            self.avoid_frames = 12;
        }
        self.tab_ring = ring_first.zip(ring_last);

        if let Some(w) = &window {
            // Attention follows the last click: in the window or elsewhere.
            if let Some(p) = ctx.input(|i| {
                i.pointer
                    .any_pressed()
                    .then(|| i.pointer.interact_pos())
                    .flatten()
            }) {
                self.active = w.response.rect.contains(p);
            }
        }
        let focused_now = ctx.memory(|m| m.focused());
        self.keyboard = focus_in_find_window(ctx, focused_now);
        if FIND_FIELDS.iter().any(|f| focused_now == Some(Id::new(*f))) {
            self.active = true;
        }
        if default_button {
            // Keep the keyboard in the dialog so the next Enter finds the next match.
            let field = if self.tab < 2 {
                "find.what"
            } else {
                "find.goto"
            };
            ctx.memory_mut(|m| m.request_focus(Id::new(field)));
            self.active = true;
        }
        // Esc in a field, on a button or check box of the window, or after a click in it
        // (the keymap leaves the key to the window that has the keyboard).
        if !blocked
            && (field_had_focus || in_window)
            && ctx.input(|i| i.key_pressed(egui::Key::Escape))
        {
            close = true;
        }
        open && !close
    }
}

// ---------------------------------------------------------------------------------------
// Small dialogs
// ---------------------------------------------------------------------------------------

fn word_count(
    ctx: &egui::Context,
    cx: &mut DialogCx,
    body: &WordCountStats,
    with_notes: &WordCountStats,
    include: &mut bool,
) -> bool {
    let t = cx.tokens;
    let was = *include;
    let keep = modal(ctx, "dialog.wordcount", "Word Count", 320.0, t, |ui| {
        let stats = if *include { with_notes } else { body };
        section(ui, t, "Statistics:");
        let n = crate::statusbar::thousands;
        egui::Grid::new("wc.grid")
            .num_columns(2)
            .spacing([40.0, 6.0])
            .striped(false)
            .show(ui, |ui| {
                for (l, v) in [
                    ("Pages", n(u64::from(stats.pages))),
                    ("Words", n(stats.words)),
                    ("Characters (no spaces)", n(stats.characters_no_spaces)),
                    ("Characters (with spaces)", n(stats.characters_with_spaces)),
                    ("Paragraphs", n(stats.paragraphs)),
                    ("Lines", n(stats.lines)),
                ] {
                    label(ui, t, l);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| label(ui, t, &v));
                    ui.end_row();
                }
            });
        ui.add_space(6.0);
        ui_kit::checkbox(ui, t, include, "Include textboxes, footnotes and endnotes");
        buttons(ui, t, &["Close"]).is_none()
    });
    if *include != was {
        // Remembered, and the status bar count follows it (Word).
        let mut s = cx.settings.clone();
        s.proofing.word_count_include_notes = *include;
        cx.out.push(DialogOutcome::Settings(Box::new(s)));
    }
    keep
}

fn zoom(ctx: &egui::Context, cx: &mut DialogCx, percent: &mut u16) -> bool {
    let t = cx.tokens;
    let mut result = None;
    let keep = modal(ctx, "dialog.zoom", "Zoom", 360.0, t, |ui| {
        section(ui, t, "Zoom to");
        ui.columns(2, |cols| {
            for p in [200u16, 100, 75] {
                if ui_kit::radio(&mut cols[0], t, *percent == p, &format!("{p}%")).clicked() {
                    *percent = p;
                }
            }
            for (l, z) in [
                ("Page width", ZoomCommand::PageWidth),
                ("Text width", ZoomCommand::TextWidth),
                ("Whole page", ZoomCommand::OnePage),
                ("Many pages", ZoomCommand::MultiplePages),
            ] {
                if ui_kit::radio(&mut cols[1], t, false, l).clicked() {
                    result = Some(z);
                }
            }
        });
        ui.horizontal(|ui| {
            label(ui, t, "Percent:");
            let r = ui.add(
                egui::DragValue::new(percent)
                    .range(10..=500)
                    .suffix("%")
                    .speed(1.0),
            );
            initial_focus(&r, Some(&percent.to_string()));
        });
        if result.is_some() {
            return false;
        }
        match buttons(ui, t, &["OK", "Cancel"]) {
            Some(0) => {
                result = Some(ZoomCommand::Percent(*percent));
                false
            }
            Some(_) => false,
            None => true,
        }
    });
    if let Some(z) = result {
        cx.out.push(DialogOutcome::Command(AppCommand::Zoom(z)));
    }
    keep
}

/// Unicode blocks offered by the Symbol dialog's Subset list.
const SYMBOL_SUBSETS: [(&str, u32, u32); 10] = [
    ("Latin-1 Supplement", 0x00A1, 0x00FF),
    ("Latin Extended-A", 0x0100, 0x017F),
    ("Greek and Coptic", 0x0391, 0x03C9),
    ("General Punctuation", 0x2010, 0x2044),
    ("Currency Symbols", 0x20A0, 0x20C0),
    ("Letterlike Symbols", 0x2100, 0x214F),
    ("Arrows", 0x2190, 0x21FF),
    ("Mathematical Operators", 0x2200, 0x22FF),
    ("Geometric Shapes", 0x25A0, 0x25FF),
    ("Miscellaneous Symbols", 0x2600, 0x26FF),
];

/// Word's Special Characters tab.
const SPECIAL_CHARACTERS: [(&str, char, &str); 16] = [
    ("Em Dash", '\u{2014}', "Alt+Ctrl+Num -"),
    ("En Dash", '\u{2013}', "Ctrl+Num -"),
    ("Nonbreaking Hyphen", '\u{2011}', "Shift+Alt+Minus"),
    ("Optional Hyphen", '\u{00AD}', "Ctrl+Alt+Minus"),
    ("Em Space", '\u{2003}', ""),
    ("En Space", '\u{2002}', ""),
    ("1/4 Em Space", '\u{2005}', ""),
    ("Nonbreaking Space", '\u{00A0}', "Ctrl+Shift+Space"),
    ("Copyright", '\u{00A9}', ""),
    ("Registered", '\u{00AE}', "Ctrl+Alt+R"),
    ("Trademark", '\u{2122}', ""),
    ("Section", '\u{00A7}', ""),
    ("Paragraph", '\u{00B6}', ""),
    ("Ellipsis", '\u{2026}', "Ctrl+Alt+."),
    ("Single Opening Quote", '\u{2018}', ""),
    ("Single Closing Quote", '\u{2019}', ""),
];

struct SymbolDialog {
    tab: usize,
    subset: usize,
    selected: char,
    code: String,
}

impl Default for SymbolDialog {
    fn default() -> Self {
        Self {
            tab: 0,
            subset: 0,
            selected: '\u{00A9}',
            code: "00A9".into(),
        }
    }
}

impl SymbolDialog {
    fn show(&mut self, ctx: &egui::Context, cx: &mut DialogCx) -> bool {
        let t = cx.tokens;
        let mut insert = None;
        let keep = modal(ctx, "dialog.symbol", "Symbol", 540.0, t, |ui| {
            tabs(ui, t, &mut self.tab, &["Symbols", "Special Characters"]);
            if self.tab == 0 {
                ui.horizontal(|ui| {
                    label(ui, t, "Subset:");
                    let combo = egui::ComboBox::from_id_salt("symbol.subset")
                        .selected_text(SYMBOL_SUBSETS[self.subset].0)
                        .width(220.0)
                        .show_ui(ui, |ui| {
                            for (i, (name, _, _)) in SYMBOL_SUBSETS.iter().enumerate() {
                                ui.selectable_value(&mut self.subset, i, *name);
                            }
                        });
                    let subsets: Vec<usize> = (0..SYMBOL_SUBSETS.len()).collect();
                    combo_keys(&combo.response, &mut self.subset, &subsets);
                });
                let (_, lo, hi) = SYMBOL_SUBSETS[self.subset];
                let chars: Vec<char> = (lo..=hi)
                    .filter_map(char::from_u32)
                    .filter(|c| !c.is_control())
                    .collect();
                // The grid is one Tab stop (Word): with the keyboard on it the arrows
                // move the selected symbol, which stays in view, and Enter inserts it.
                let grid_rect =
                    Rect::from_min_size(ui.cursor().min, vec2(ui.available_width(), 220.0));
                let grid = ui.interact(grid_rect, Id::new("symbol.grid"), Sense::click());
                // Word's Symbol dialog starts with the keyboard on the grid.
                initial_focus(&grid, None);
                let mut reveal = false;
                if grid.has_focus() {
                    keep_vertical_arrows(ui, grid.id);
                    ui_kit::mark_focus_shown(ui.ctx(), grid.id);
                    let at = chars.iter().position(|c| *c == self.selected);
                    let moved = ui.input_mut(|i| {
                        use egui::{Key, Modifiers};
                        let n = chars.len() as isize;
                        let mut pos = at.map(|p| p as isize);
                        for (key, step) in [
                            (Key::ArrowRight, 1isize),
                            (Key::ArrowLeft, -1),
                            (Key::ArrowDown, 16),
                            (Key::ArrowUp, -16),
                        ] {
                            while i.consume_key(Modifiers::NONE, key) {
                                pos = Some(pos.map_or(0, |p| (p + step).clamp(0, n - 1)));
                            }
                        }
                        if i.consume_key(Modifiers::NONE, Key::Home) {
                            pos = Some(0);
                        }
                        if i.consume_key(Modifiers::NONE, Key::End) {
                            pos = Some(n - 1);
                        }
                        pos.filter(|p| Some(*p as usize) != at)
                    });
                    if let Some(p) = moved
                        && let Some(&c) = chars.get(p as usize)
                    {
                        self.selected = c;
                        self.code = format!("{:04X}", u32::from(c));
                        reveal = true;
                        ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
                    }
                }
                let grid_focused = grid.has_focus();
                let mut clicked_cell = false;
                egui::ScrollArea::vertical()
                    .max_height(220.0)
                    .show(ui, |ui| {
                        for row in chars.chunks(16) {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 0.0;
                                for &c in row {
                                    // Cells are not Tab stops: the grid is one.
                                    let (r, resp) =
                                        ui.allocate_exact_size(vec2(30.0, 30.0), Sense::CLICK);
                                    let selected = c == self.selected;
                                    if selected && reveal {
                                        ui.scroll_to_rect(r, None);
                                    }
                                    ui.painter().rect_filled(
                                        r,
                                        0.0,
                                        if selected {
                                            t.accent
                                        } else if resp.hovered() {
                                            t.hover
                                        } else {
                                            t.field
                                        },
                                    );
                                    ui.painter().rect_stroke(
                                        r,
                                        0.0,
                                        Stroke::new(0.5, t.field_border),
                                        StrokeKind::Inside,
                                    );
                                    ui.painter().text(
                                        r.center(),
                                        Align2::CENTER_CENTER,
                                        c.to_string(),
                                        fonts::ui(16.0),
                                        if selected { t.on_accent } else { t.text },
                                    );
                                    if selected && grid_focused {
                                        ui_kit::focus_ring(ui, r.shrink(4.0), t);
                                    }
                                    if resp.clicked() {
                                        self.selected = c;
                                        self.code = format!("{:04X}", u32::from(c));
                                        clicked_cell = true;
                                    }
                                    if resp.double_clicked() {
                                        insert = Some(c);
                                    }
                                }
                            });
                        }
                    });
                if clicked_cell {
                    // A click puts the keyboard on the grid too.
                    grid.request_focus();
                }
                ui.add_space(6.0);
                label(ui, t, "Recently used symbols:");
                ui.horizontal(|ui| {
                    let recent: Vec<char> = if cx.settings.recent_symbols.is_empty() {
                        crate::ribbon::DEFAULT_SYMBOLS.to_vec()
                    } else {
                        cx.settings.recent_symbols.clone()
                    };
                    for c in recent.into_iter().take(16) {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(c.to_string()).font(fonts::ui(15.0)),
                                )
                                .min_size(vec2(26.0, 26.0)),
                            )
                            .clicked()
                        {
                            self.selected = c;
                            self.code = format!("{:04X}", u32::from(c));
                        }
                    }
                });
                ui.horizontal(|ui| {
                    label(
                        ui,
                        t,
                        &format!("Unicode name: U+{:04X}", u32::from(self.selected)),
                    );
                    ui.add_space(20.0);
                    label(ui, t, "Character code:");
                    if ui
                        .add(egui::TextEdit::singleline(&mut self.code).desired_width(60.0))
                        .changed()
                        && let Some(c) = u32::from_str_radix(self.code.trim(), 16)
                            .ok()
                            .and_then(char::from_u32)
                    {
                        self.selected = c;
                    }
                    label(ui, t, "from: Unicode (hex)");
                });
            } else {
                // Word's Character / Shortcut key list: one Tab stop, Up and Down pick.
                let names: Vec<String> = SPECIAL_CHARACTERS
                    .iter()
                    .map(|(name, c, _)| {
                        let printable = if c.is_whitespace() || *c == '\u{00AD}' {
                            "\u{00B7}".to_owned()
                        } else {
                            c.to_string()
                        };
                        format!("{printable}    {name}")
                    })
                    .collect();
                let keys: Vec<String> = SPECIAL_CHARACTERS
                    .iter()
                    .map(|(_, _, k)| (*k).to_owned())
                    .collect();
                let shown = SPECIAL_CHARACTERS
                    .iter()
                    .position(|(_, c, _)| *c == self.selected);
                let picked = list_box_with(
                    ui,
                    t,
                    Id::new("symbol.special"),
                    &names,
                    Some(&keys),
                    shown,
                    300.0,
                    false,
                );
                if let Some(i) = picked.picked {
                    self.selected = SPECIAL_CHARACTERS[i].1;
                }
            }
            match buttons(ui, t, &["Insert", "Cancel"]) {
                Some(0) => {
                    insert = Some(self.selected);
                    false
                }
                Some(_) => false,
                None => insert.is_none(),
            }
        });
        if let Some(c) = insert {
            cx.out
                .push(DialogOutcome::Command(AppCommand::InsertSymbol(c)));
        }
        keep
    }
}

/// Insert / Edit Hyperlink: the fields and how the dialog was started.
#[derive(Clone, Debug, Default)]
struct LinkDialog {
    spec: HyperlinkSpec,
    init: LinkDialogInit,
}

/// What Word shows in Text to display for a selection it cannot show as text.
const SELECTION_IN_DOCUMENT: &str = "<<Selection in Document>>";

fn hyperlink(ctx: &egui::Context, cx: &mut DialogCx, d: &mut LinkDialog) -> bool {
    let t = cx.tokens;
    let mut apply = false;
    let mut remove = false;
    let editing = d.init.editing;
    let locked = d.init.display_locked;
    let spec = &mut d.spec;
    let keep = modal(
        ctx,
        "dialog.hyperlink",
        if editing {
            "Edit Hyperlink"
        } else {
            "Insert Hyperlink"
        },
        480.0,
        t,
        |ui| {
            egui::Grid::new("link.grid")
                .num_columns(2)
                .spacing([10.0, 8.0])
                .show(ui, |ui| {
                    label(ui, t, "Text to display:");
                    if locked {
                        // A selection with pictures or several paragraphs keeps its
                        // content; Word greys the box out.
                        let mut shown = SELECTION_IN_DOCUMENT.to_owned();
                        ui.add_enabled(
                            false,
                            egui::TextEdit::singleline(&mut shown).desired_width(330.0),
                        );
                    } else {
                        ui.add(
                            egui::TextEdit::singleline(&mut spec.text_to_display)
                                .desired_width(330.0),
                        );
                    }
                    ui.end_row();
                    label(ui, t, "Address:");
                    ui.horizontal(|ui| {
                        let r = ui.add(
                            egui::TextEdit::singleline(&mut spec.address)
                                .desired_width(250.0)
                                .hint_text("https://"),
                        );
                        initial_focus(&r, Some(&spec.address));
                        if ui_kit::secondary_button(ui, t, "Browse...", 70.0).clicked() {
                            cx.out.push(DialogOutcome::BrowseForLink);
                        }
                    });
                    ui.end_row();
                    label(ui, t, "ScreenTip:");
                    ui.add(egui::TextEdit::singleline(&mut spec.screen_tip).desired_width(330.0));
                    ui.end_row();
                });
            if editing {
                ui.add_space(8.0);
                if ui_kit::secondary_button(ui, t, "Remove Link", 100.0).clicked() {
                    remove = true;
                }
            }
            let ok = !spec.address.trim().is_empty();
            match buttons(ui, t, &["OK", "Cancel"]) {
                _ if remove => false,
                Some(0) if ok => {
                    apply = true;
                    false
                }
                Some(0) => true,
                Some(_) => false,
                None => true,
            }
        },
    );
    if apply {
        let mut s = spec.clone();
        if locked {
            // Link the selection as it is.
            s.text_to_display.clear();
        }
        cx.out
            .push(DialogOutcome::Command(AppCommand::ApplyHyperlink(s)));
    } else if remove {
        cx.out.push(DialogOutcome::Command(AppCommand::RemoveLink));
    }
    keep
}

fn save_changes(ctx: &egui::Context, cx: &mut DialogCx, name: &mut String) -> bool {
    let t = cx.tokens;
    let mut choice = None;
    let keep = modal(
        ctx,
        "dialog.savechanges",
        crate::identity::PRODUCT_NAME,
        440.0,
        t,
        |ui| {
            ui.add_space(4.0);
            ui.label(
                RichText::new(format!(
                    "Want to save your changes to \u{201C}{name}\u{201D}?"
                ))
                .font(fonts::semibold(15.0))
                .color(t.text),
            );
            ui.add_space(4.0);
            ui.label(
                RichText::new("If you don't save, your changes will be lost.")
                    .font(fonts::ui(12.5))
                    .color(t.muted),
            );
            // Access keys: S Save, N Don't Save (Word underlines them).
            let access = ui.input(|i| {
                let plain = !i.modifiers.ctrl && !i.modifiers.command && !i.modifiers.shift;
                if plain && i.key_pressed(egui::Key::S) {
                    Some(0)
                } else if plain && i.key_pressed(egui::Key::N) {
                    Some(1)
                } else {
                    None
                }
            });
            match buttons(ui, t, &["&Save", "Do&n't Save", "Cancel"]).or(access) {
                Some(0) => {
                    choice = Some(SaveChoice::Save);
                    false
                }
                Some(1) => {
                    choice = Some(SaveChoice::DontSave);
                    false
                }
                Some(_) => {
                    choice = Some(SaveChoice::Cancel);
                    false
                }
                None => true,
            }
        },
    );
    let choice = match (keep, choice) {
        (_, Some(c)) => Some(c),
        (false, None) => Some(SaveChoice::Cancel),
        (true, None) => None,
    };
    if let Some(c) = choice {
        cx.out.push(DialogOutcome::SaveChoice(c));
    }
    keep && choice.is_none()
}

fn language(
    ctx: &egui::Context,
    cx: &mut DialogCx,
    list: &mut Vec<String>,
    current: &mut String,
) -> bool {
    let t = cx.tokens;
    let mut apply = None;
    if list.is_empty() {
        list.push(current.clone());
    }
    let keep = modal(ctx, "dialog.language", "Language", 380.0, t, |ui| {
        label(ui, t, "Mark selected text as:");
        // One Tab stop, which starts with the keyboard; Up and Down pick the language.
        let names: Vec<String> = list
            .iter()
            .map(|tag| format!("{}  ({tag})", crate::desktop::language_display_name(tag)))
            .collect();
        let shown = list.iter().position(|tag| tag == current);
        let picked = list_box(ui, t, Id::new("language.list"), &names, shown, 220.0, false);
        if let Some(r) = &picked.response {
            initial_focus(r, None);
        }
        if let Some(i) = picked.picked {
            *current = list[i].clone();
        }
        ui.add_space(4.0);
        ui.label(RichText::new("The speller and other proofing tools use dictionaries of the selected language, if available.").font(fonts::ui(11.5)).color(t.muted));
        match buttons(ui, t, &["OK", "Cancel"]) {
            Some(0) => {
                apply = Some(current.clone());
                false
            }
            Some(_) => false,
            None => true,
        }
    });
    if let Some(tag) = apply {
        cx.out
            .push(DialogOutcome::Command(AppCommand::SetProofingLanguage(tag)));
    }
    keep
}

fn about(ctx: &egui::Context, cx: &mut DialogCx) -> bool {
    let t = cx.tokens;
    modal(ctx, "dialog.about", "About Axentra Word", 440.0, t, |ui| {
        ui.label(
            RichText::new(crate::identity::PRODUCT_NAME)
                .font(fonts::light(26.0))
                .color(t.text),
        );
        ui.label(
            RichText::new(format!("Version {}", crate::identity::display_version()))
                .font(fonts::ui(13.0))
                .color(t.text),
        );
        ui.add_space(8.0);
        ui.label(RichText::new("A native Rust word processor with a Word-style ribbon, for Zorin OS 18 and Ubuntu 24.04.").font(fonts::ui(12.5)).color(t.text));
        ui.add_space(8.0);
        ui.label(RichText::new("Licensed under the MIT License. Icons: Fluent UI System Icons (MIT, \u{00A9} Microsoft Corporation) and Axentra originals. Built with egui and eframe (MIT/Apache-2.0).").font(fonts::ui(11.5)).color(t.muted));
        ui.add_space(6.0);
        ui.label(RichText::new("\u{201C}Microsoft Word\u{201D} is a trademark of Microsoft Corporation. Axentra Word is an independent application and is not affiliated with or endorsed by Microsoft.").font(fonts::ui(11.0)).color(t.muted));
        buttons(ui, t, &["OK"]).is_none()
    })
}

fn shortcuts(ctx: &egui::Context, cx: &mut DialogCx, filter: &mut String) -> bool {
    let t = cx.tokens;
    let keymap = cx.keymap;
    modal(
        ctx,
        "dialog.shortcuts",
        "Keyboard Shortcuts",
        520.0,
        t,
        |ui| {
            let r = ui.add(
                egui::TextEdit::singleline(filter)
                    .hint_text("Filter")
                    .desired_width(f32::INFINITY),
            );
            initial_focus(&r, Some(filter));
            ui.add_space(6.0);
            let supports = cx.supports;
            // A fixed-size list, as in a Word dialog: filtering doesn't resize it.
            egui::ScrollArea::vertical()
                .min_scrolled_height(360.0)
                .max_height(360.0)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    // The list spans the dialog, like the Filter box above it.
                    let col = ((ui.available_width() - 24.0) / 2.0).max(100.0);
                    egui::Grid::new("shortcuts.grid")
                        .num_columns(2)
                        .spacing([24.0, 4.0])
                        .min_col_width(col)
                        .striped(true)
                        .show(ui, |ui| {
                            for (title, keys) in shortcut_rows(keymap, supports, filter) {
                                label(ui, t, &title);
                                ui.label(
                                    RichText::new(keys)
                                        .font(fonts::semibold(12.0))
                                        .color(t.text),
                                );
                                ui.end_row();
                            }
                        });
                });
            buttons(ui, t, &["Close"]).is_none()
        },
    )
}

/// The Keyboard Shortcuts list: (command, keys) for every binding whose command this
/// build has (hidden commands' shortcuts are not advertised), matching `filter`.
fn shortcut_rows(
    keymap: &Keymap,
    supports: &dyn Fn(&AppCommand) -> bool,
    filter: &str,
) -> Vec<(String, String)> {
    let lower = filter.to_lowercase();
    keymap
        .bindings()
        .iter()
        .filter(|b| supports(&b.command))
        .map(|b| (b.command.title(), b.chord.label()))
        .filter(|(title, keys)| {
            lower.is_empty()
                || title.to_lowercase().contains(&lower)
                || keys.to_lowercase().contains(&lower)
        })
        .collect()
}

fn message(ctx: &egui::Context, cx: &mut DialogCx, title: &str, text: &str) -> bool {
    let t = cx.tokens;
    modal(ctx, "dialog.message", title, 420.0, t, |ui| {
        ui.label(RichText::new(text).font(fonts::ui(13.0)).color(t.text));
        buttons(ui, t, &["OK"]).is_none()
    })
}

fn confirm(
    ctx: &egui::Context,
    cx: &mut DialogCx,
    title: &str,
    text: &str,
    token: &ConfirmToken,
) -> bool {
    let t = cx.tokens;
    let mut answer = None;
    let keep = modal(ctx, "dialog.confirm", title, 420.0, t, |ui| {
        ui.label(RichText::new(text).font(fonts::ui(13.0)).color(t.text));
        // Access keys: Y Yes, N No, with or without Alt (a Windows message box).
        let access = ui.input(|i| {
            let plain = !i.modifiers.ctrl && !i.modifiers.command && !i.modifiers.shift;
            if plain && i.key_pressed(egui::Key::Y) {
                Some(0)
            } else if plain && i.key_pressed(egui::Key::N) {
                Some(1)
            } else {
                None
            }
        });
        match buttons(ui, t, &["&Yes", "&No"]).or(access) {
            Some(i) => {
                answer = Some(i == 0);
                false
            }
            None => true,
        }
    });
    match answer {
        Some(yes) => cx.out.push(DialogOutcome::Confirmed {
            token: token.clone(),
            yes,
        }),
        // Esc or ✕ is Cancel, not No (No would go on to Save As).
        None if !keep => cx.out.push(DialogOutcome::ConfirmCancelled {
            token: token.clone(),
        }),
        None => {}
    }
    keep && answer.is_none()
}

// ---------------------------------------------------------------------------------------
// Word Options
// ---------------------------------------------------------------------------------------

/// The AutoCorrect and AutoFormat As You Type checkboxes (two columns): one for every
/// setting, so nothing that acts as you type is out of the user's reach.
fn autocorrect_rows(a: &mut AutoCorrectSettings) -> [Vec<(&mut bool, &'static str)>; 2] {
    [
        vec![
            (
                &mut a.smart_quotes,
                "\"Straight quotes\" with \u{201C}smart quotes\u{201D}",
            ),
            (&mut a.dashes, "Hyphens (--) with dash (\u{2014})"),
            (
                &mut a.capitalize_sentences,
                "Capitalize first letter of sentences",
            ),
            (&mut a.two_initial_capitals, "Correct TWo INitial CApitals"),
            (&mut a.capitalize_days, "Capitalize names of days"),
            (&mut a.replace_text, "Replace text as you type"),
        ],
        vec![
            (&mut a.ordinals, "Ordinals (1st) with superscript"),
            (
                &mut a.fractions,
                "Fractions (1/2) with fraction character (\u{00BD})",
            ),
            (&mut a.hyperlinks, "Internet paths with hyperlinks"),
            (&mut a.bulleted_lists, "Automatic bulleted lists"),
            (&mut a.numbered_lists, "Automatic numbered lists"),
            (&mut a.border_lines, "Border lines"),
        ],
    ]
}

struct OptionsDialog {
    page: usize,
    draft: Box<Settings>,
    /// The Save page's "Default local file location" box as typed.
    folder_text: Option<String>,
}

/// The default folder setting for what is typed in its box: a full path, or none.
fn folder_setting(text: &str) -> Option<PathBuf> {
    let t = text.trim();
    (!t.is_empty())
        .then(|| PathBuf::from(t))
        .filter(|p| p.is_absolute())
}

const OPTION_PAGES: [&str; 5] = ["General", "Display", "Proofing", "Save", "Advanced"];

impl OptionsDialog {
    fn show(&mut self, ctx: &egui::Context, cx: &mut DialogCx) -> bool {
        let t = cx.tokens;
        let mut apply = false;
        let keep = modal(
            ctx,
            "dialog.options",
            "Axentra Word Options",
            720.0,
            t,
            |ui| {
                let mut sep_x = 0.0;
                let row = ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(150.0);
                        for (i, p) in OPTION_PAGES.iter().enumerate() {
                            let (r, resp) =
                                ui.allocate_exact_size(vec2(150.0, 30.0), Sense::click());
                            let selected = self.page == i;
                            if selected {
                                ui.painter().rect_filled(r, 4.0, t.checked);
                                ui.painter().rect_filled(
                                    Rect::from_min_size(r.min + vec2(0.0, 6.0), vec2(3.0, 18.0)),
                                    1.5,
                                    t.accent,
                                );
                            } else if resp.hovered() {
                                ui.painter().rect_filled(r, 4.0, t.hover);
                            }
                            ui_kit::focus_ring_if(ui, &resp, r.shrink(2.0), t);
                            ui.painter().text(
                                pos2(r.left() + 12.0, r.center().y),
                                Align2::LEFT_CENTER,
                                *p,
                                fonts::ui(13.0),
                                t.text,
                            );
                            ui_kit::a11y_toggle(&resp, p, true, selected, false);
                            if resp.clicked() {
                                self.page = i;
                            }
                        }
                    });
                    sep_x = ui.cursor().left() + 6.0;
                    ui.add_space(12.0);
                    ui.vertical(|ui| {
                        ui.set_min_height(380.0);
                        ui.set_width(520.0);
                        let s = &mut *self.draft;
                        match self.page {
                            0 => {
                                section(ui, t, "Personalize your copy of Axentra Word");
                                egui::Grid::new("opt.general")
                                    .num_columns(2)
                                    .spacing([10.0, 8.0])
                                    .show(ui, |ui| {
                                        label(ui, t, "User name:");
                                        ui.add(
                                            egui::TextEdit::singleline(&mut s.user_name)
                                                .desired_width(240.0),
                                        );
                                        ui.end_row();
                                        label(ui, t, "Initials:");
                                        ui.add(
                                            egui::TextEdit::singleline(&mut s.user_initials)
                                                .desired_width(80.0)
                                                .char_limit(9),
                                        );
                                        ui.end_row();
                                        label(ui, t, "Office Theme:");
                                        let modes =
                                            [ThemeMode::System, ThemeMode::Light, ThemeMode::Dark];
                                        let combo = egui::ComboBox::from_id_salt("opt.theme")
                                            .selected_text(s.theme.label())
                                            .show_ui(ui, |ui| {
                                                for m in modes {
                                                    ui.selectable_value(&mut s.theme, m, m.label());
                                                }
                                            });
                                        combo_keys(&combo.response, &mut s.theme, &modes);
                                        ui.end_row();
                                    });
                                ui_kit::checkbox(
                                    ui,
                                    t,
                                    &mut s.display.dark_page_in_dark_mode,
                                    "Use a dark page in dark mode (the file keeps its real colors)",
                                );
                            }
                            1 => {
                                section(ui, t, "Page display options");
                                // "Show white space between pages" is not offered: pages
                                // are always drawn whole (Word's default).
                                ui_kit::checkbox(
                                    ui,
                                    t,
                                    &mut s.display.show_crop_marks,
                                    "Show crop marks",
                                );
                                section(ui, t, "Always show these formatting marks on the screen");
                                ui_kit::checkbox(
                                    ui,
                                    t,
                                    &mut s.display.show_tab_characters,
                                    "Tab characters  \u{2192}",
                                );
                                ui_kit::checkbox(
                                    ui,
                                    t,
                                    &mut s.display.show_spaces,
                                    "Spaces  \u{00B7}",
                                );
                                ui_kit::checkbox(
                                    ui,
                                    t,
                                    &mut s.display.show_paragraph_marks,
                                    "Paragraph marks  \u{00B6}",
                                );
                                ui_kit::checkbox(
                                    ui,
                                    t,
                                    &mut s.display.show_hidden_text,
                                    "Hidden text",
                                );
                                ui_kit::checkbox(
                                    ui,
                                    t,
                                    &mut s.display.show_all_marks,
                                    "Show all formatting marks",
                                );
                            }
                            2 => {
                                section(ui, t, "AutoCorrect options");
                                let [left, right] = autocorrect_rows(&mut s.autocorrect);
                                ui.columns(2, |cols| {
                                    for (col, rows) in [left, right].into_iter().enumerate() {
                                        for (value, text) in rows {
                                            ui_kit::checkbox(&mut cols[col], t, value, text);
                                        }
                                    }
                                });
                                section(ui, t, "When correcting spelling");
                                let p = &mut s.proofing;
                                ui_kit::checkbox(
                                    ui,
                                    t,
                                    &mut p.check_spelling_as_you_type,
                                    "Check spelling as you type",
                                );
                                ui_kit::checkbox(
                                    ui,
                                    t,
                                    &mut p.ignore_uppercase_words,
                                    "Ignore words in UPPERCASE",
                                );
                                ui_kit::checkbox(
                                    ui,
                                    t,
                                    &mut p.ignore_words_with_numbers,
                                    "Ignore words that contain numbers",
                                );
                                ui_kit::checkbox(
                                    ui,
                                    t,
                                    &mut p.ignore_internet_addresses,
                                    "Ignore Internet and file addresses",
                                );
                            }
                            3 => {
                                section(ui, t, "Save documents");
                                let sv = &mut s.save;
                                ui.horizontal(|ui| {
                                    ui_kit::checkbox(
                                        ui,
                                        t,
                                        &mut sv.autorecover_enabled,
                                        "Save AutoRecover information every",
                                    );
                                    ui.add(
                                        egui::DragValue::new(&mut sv.autorecover_minutes)
                                            .range(1..=120)
                                            .speed(0.2),
                                    );
                                    label(ui, t, "minutes");
                                });
                                ui_kit::checkbox(
                                    ui,
                                    t,
                                    &mut sv.keep_last_autorecovered,
                                    "Keep the last AutoRecovered version if I close without saving",
                                );
                                ui_kit::checkbox(
                                    ui,
                                    t,
                                    &mut sv.autosave_default,
                                    "AutoSave files by default",
                                );
                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    label(ui, t, "Default local file location:");
                                    // The box keeps what is typed (spaces, a path not
                                    // finished yet); the setting takes it once it is a
                                    // full path.
                                    let text = self.folder_text.get_or_insert_with(|| {
                                        sv.default_local_folder
                                            .as_ref()
                                            .map(|p| p.display().to_string())
                                            .unwrap_or_default()
                                    });
                                    if ui
                                        .add(
                                            egui::TextEdit::singleline(text)
                                                .desired_width(280.0)
                                                .hint_text("Documents folder"),
                                        )
                                        .changed()
                                    {
                                        sv.default_local_folder = folder_setting(text);
                                    }
                                });
                                let typed = self.folder_text.as_deref().unwrap_or("");
                                if !typed.trim().is_empty() && sv.default_local_folder.is_none() {
                                    ui.label(
                                        RichText::new(
                                            "Enter a full folder path, such as /home/you/Documents.",
                                        )
                                        .font(fonts::ui(11.5))
                                        .color(t.muted),
                                    );
                                }
                            }
                            _ => {
                                section(ui, t, "Editing options");
                                let e = &mut s.editing;
                                ui_kit::checkbox(
                                    ui,
                                    t,
                                    &mut e.typing_replaces_selection,
                                    "Typing replaces selected text",
                                );
                                ui_kit::checkbox(
                                    ui,
                                    t,
                                    &mut e.ctrl_click_follows_hyperlink,
                                    "Use Ctrl+Click to follow hyperlink",
                                );
                                section(ui, t, "Cut, copy, and paste");
                                ui_kit::checkbox(
                                    ui,
                                    t,
                                    &mut e.smart_cut_and_paste,
                                    "Use smart cut and paste",
                                );
                                section(ui, t, "Display");
                                ui.horizontal(|ui| {
                                    label(ui, t, "Show measurements in units of:");
                                    let combo = egui::ComboBox::from_id_salt("opt.units")
                                        .selected_text(s.display.units.label())
                                        .show_ui(ui, |ui| {
                                            for u in MeasurementUnit::ALL {
                                                ui.selectable_value(
                                                    &mut s.display.units,
                                                    u,
                                                    u.label(),
                                                );
                                            }
                                        });
                                    combo_keys(
                                        &combo.response,
                                        &mut s.display.units,
                                        &MeasurementUnit::ALL,
                                    );
                                });
                            }
                        }
                    });
                });
                ui.painter().vline(
                    sep_x,
                    row.response.rect.y_range(),
                    Stroke::new(1.0, t.divider),
                );
                match buttons(ui, t, &["OK", "Cancel"]) {
                    Some(0) => {
                        apply = true;
                        false
                    }
                    Some(_) => false,
                    None => true,
                }
            },
        );
        if apply {
            let mut s = self.draft.clone();
            s.sanitize();
            cx.out.push(DialogOutcome::Settings(s));
        }
        keep
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_folder_box_keeps_what_is_typed() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let mut d = Dialogs::default();
        open(&mut d, DialogRequest::Options);
        if let Some(Modal::Options(o)) = &mut d.modal {
            o.page = 3;
        }
        frame(&ctx, &mut d, vec![]);
        // Half-typed "/tmp/my docs": the next frame must not rebuild the box from the
        // setting (that dropped the space and anything not yet a full path).
        if let Some(Modal::Options(o)) = &mut d.modal {
            assert_eq!(o.folder_text.as_deref(), Some(""));
            o.folder_text = Some("/tmp/my ".into());
        }
        frame(&ctx, &mut d, vec![]);
        frame(&ctx, &mut d, vec![]);
        if let Some(Modal::Options(o)) = &d.modal {
            assert_eq!(
                o.folder_text.as_deref(),
                Some("/tmp/my "),
                "the space stays"
            );
        }
        assert_eq!(
            folder_setting("/tmp/my docs"),
            Some(PathBuf::from("/tmp/my docs"))
        );
        assert_eq!(folder_setting("Documents"), None);
        assert_eq!(folder_setting("  "), None);
    }

    #[test]
    fn every_autocorrect_setting_has_a_checkbox() {
        let mut a = AutoCorrectSettings::default();
        for (value, _) in autocorrect_rows(&mut a).into_iter().flatten() {
            *value = !*value;
        }
        // A setting with no checkbox would keep its default value.
        let flipped = serde_json::to_value(&a).unwrap();
        let default = serde_json::to_value(AutoCorrectSettings::default()).unwrap();
        for (name, v) in flipped.as_object().unwrap() {
            assert_ne!(Some(v), default.get(name), "no checkbox for {name}");
        }
        let mut a = AutoCorrectSettings::default();
        let labels: Vec<&str> = autocorrect_rows(&mut a)
            .into_iter()
            .flatten()
            .map(|(_, l)| l)
            .collect();
        assert!(labels.contains(&"Border lines"));
    }

    #[test]
    fn dialog_names_parse() {
        assert_eq!(DialogRequest::parse("font"), Some(DialogRequest::Font));
        assert_eq!(
            DialogRequest::parse("Page-Setup"),
            Some(DialogRequest::PageSetup { tab: 0 })
        );
        assert_eq!(
            DialogRequest::parse("goto"),
            Some(DialogRequest::FindReplace { tab: 2 })
        );
        assert_eq!(DialogRequest::parse("nope"), None);
    }

    #[test]
    fn font_dialog_reports_only_changes() {
        let state = RibbonState::default();
        let mut d = FontDialog::from_state(&state);
        assert_eq!(
            d.changed_settings(),
            FontSettings::default(),
            "nothing changed"
        );
        d.style = 2;
        d.size_text = "14".into();
        let c = d.changed_settings();
        assert_eq!(c.bold, Some(true));
        assert_eq!(c.size, Some(14.0));
        assert_eq!(c.italic, None);
        assert_eq!(c.family, None);
    }

    #[test]
    fn paragraph_dialog_round_trips_state() {
        let mut state = RibbonState::default();
        state.paragraph.first_line = -18.0;
        state.paragraph.space_after = 8.0;
        let mut d = ParagraphDialog::from_state(&state);
        assert_eq!(d.special, 2);
        assert_eq!(d.by, 18.0);
        assert_eq!(d.changed(), ParagraphSettings::default());
        d.after = 0.0;
        d.line_kind = 0;
        let c = d.changed();
        assert_eq!(c.space_after, Some(0.0));
        assert_eq!(c.line_spacing, Some(LineSpacingRule::Single));
        assert_eq!(c.indent_left, None);
    }

    /// Run one frame of the dialogs with `events`; returns what they asked for.
    fn frame(
        ctx: &egui::Context,
        dialogs: &mut Dialogs,
        events: Vec<egui::Event>,
    ) -> Vec<DialogOutcome> {
        let state = RibbonState::default();
        let view = ViewState::default();
        let settings = Settings::default();
        let keymap = Keymap::word();
        let mut icons = IconCache::default();
        let mut out = Vec::new();
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1400.0, 900.0))),
            events,
            ..Default::default()
        };
        let mut full = ctx.run_ui(raw, |ui| {
            let mut cx = DialogCx {
                tokens: Tokens::for_dark(false),
                icons: &mut icons,
                state: &state,
                view: &view,
                settings: &settings,
                keymap: &keymap,
                font_families: &[],
                supports: &|_| true,
                selection_rect: None,
                out: &mut out,
            };
            dialogs.show(ui.ctx(), &mut cx);
        });
        full.textures_delta.clear();
        out
    }

    fn key(key: egui::Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    /// [`frame`] with fonts installed in the Font dialog's list and `state` behind it.
    fn frame_with_fonts(
        ctx: &egui::Context,
        dialogs: &mut Dialogs,
        events: Vec<egui::Event>,
        families: &[String],
    ) -> Vec<DialogOutcome> {
        let state = RibbonState::default();
        let view = ViewState::default();
        let settings = Settings::default();
        let keymap = Keymap::word();
        let mut icons = IconCache::default();
        let mut out = Vec::new();
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(1400.0, 900.0))),
            events,
            ..Default::default()
        };
        let mut full = ctx.run_ui(raw, |ui| {
            let mut cx = DialogCx {
                tokens: Tokens::for_dark(false),
                icons: &mut icons,
                state: &state,
                view: &view,
                settings: &settings,
                keymap: &keymap,
                font_families: families,
                supports: &|_| true,
                selection_rect: None,
                out: &mut out,
            };
            dialogs.show(ui.ctx(), &mut cx);
        });
        full.textures_delta.clear();
        out
    }

    fn font_family(d: &Dialogs) -> String {
        match &d.modal {
            Some(Modal::Font(f)) => f.family.clone(),
            _ => panic!("font dialog open"),
        }
    }

    #[test]
    fn font_dialog_lists_are_one_tab_stop_and_enter_applies_what_it_shows() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let families: Vec<String> = (0..80).map(|i| format!("Family {i:02}")).collect();
        let mut d = Dialogs::default();
        open(&mut d, DialogRequest::Font);
        frame_with_fonts(&ctx, &mut d, vec![], &families);
        frame_with_fonts(
            &ctx,
            &mut d,
            vec![egui::Event::Text("Family 03".into())],
            &families,
        );
        assert_eq!(font_family(&d), "Family 03");
        // Tab from the Font box goes to the list (one stop), then on to the Font style
        // list: never along the fonts.
        let focused = |ctx: &egui::Context| ctx.memory(|m| m.focused());
        frame_with_fonts(&ctx, &mut d, vec![key(egui::Key::Tab)], &families);
        frame_with_fonts(&ctx, &mut d, vec![], &families);
        assert_eq!(focused(&ctx), Some(Id::new("font.list")));
        frame_with_fonts(&ctx, &mut d, vec![key(egui::Key::Tab)], &families);
        frame_with_fonts(&ctx, &mut d, vec![], &families);
        assert_eq!(focused(&ctx), Some(Id::new("font.styles")));
        // Forty more Tabs walk the dialog's controls (round, inside the dialog) and never
        // change the font.
        let mut shows_nothing = std::collections::HashSet::new();
        for _ in 0..40 {
            frame_with_fonts(&ctx, &mut d, vec![key(egui::Key::Tab)], &families);
            frame_with_fonts(&ctx, &mut d, vec![], &families);
            let f = focused(&ctx);
            assert!(f.is_some(), "a control has the keyboard");
            assert_eq!(font_family(&d), "Family 03");
            if crate::ui_kit::focus_shown(&ctx) != f
                && !f.is_some_and(|f| egui::TextEdit::load_state(&ctx, f).is_some())
            {
                shows_nothing.insert(f);
            }
        }
        // Every stop shows a ring but the Underline style list, which egui draws pressed
        // while it has the keyboard (the Font color swatch had only a grey edge).
        assert!(
            shows_nothing.len() <= 1,
            "no focus shown on {shows_nothing:?}"
        );
        // Back to the list: Down moves the selection, and the Font box follows.
        ctx.memory_mut(|m| m.request_focus(Id::new("font.list")));
        frame_with_fonts(&ctx, &mut d, vec![], &families);
        frame_with_fonts(&ctx, &mut d, vec![key(egui::Key::ArrowDown)], &families);
        frame_with_fonts(&ctx, &mut d, vec![key(egui::Key::ArrowDown)], &families);
        assert_eq!(font_family(&d), "Family 05");
        assert_eq!(
            focused(&ctx),
            Some(Id::new("font.list")),
            "Down stays in the list"
        );
        // Enter is OK with what the dialog shows.
        let out = frame_with_fonts(&ctx, &mut d, vec![key(egui::Key::Enter)], &families);
        assert!(d.modal.is_none());
        assert!(
            matches!(
                out.as_slice(),
                [DialogOutcome::Command(AppCommand::ApplyFont(f))] if f.family.as_deref() == Some("Family 05")
            ),
            "{out:?}"
        );
    }

    #[test]
    fn up_and_down_in_the_font_box_move_the_list_and_enter_keeps_the_shown_font() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let families: Vec<String> = (0..10).map(|i| format!("Family {i:02}")).collect();
        let mut d = Dialogs::default();
        open(&mut d, DialogRequest::Font);
        frame_with_fonts(&ctx, &mut d, vec![], &families);
        frame_with_fonts(
            &ctx,
            &mut d,
            vec![egui::Event::Text("Family 01".into())],
            &families,
        );
        frame_with_fonts(&ctx, &mut d, vec![key(egui::Key::ArrowDown)], &families);
        assert_eq!(font_family(&d), "Family 02");
        assert_eq!(
            ctx.memory(|m| m.focused()),
            Some(Id::new("font.family")),
            "the box keeps the keyboard"
        );
        frame_with_fonts(&ctx, &mut d, vec![key(egui::Key::ArrowUp)], &families);
        frame_with_fonts(&ctx, &mut d, vec![key(egui::Key::ArrowUp)], &families);
        assert_eq!(font_family(&d), "Family 00");
        // Enter on a check box is OK, not a toggle (Space toggles).
        let out = frame_with_fonts(&ctx, &mut d, vec![key(egui::Key::Enter)], &families);
        assert!(
            matches!(
                out.as_slice(),
                [DialogOutcome::Command(AppCommand::ApplyFont(f))] if f.family.as_deref() == Some("Family 00")
            ),
            "{out:?}"
        );
    }

    #[test]
    fn list_keys_move_and_stop_at_either_end() {
        let items: Vec<String> = ["Arial", "Calibri", "Cambria", "Carlito"]
            .iter()
            .map(|s| (*s).to_owned())
            .collect();
        assert_eq!(list_match(&items, "Cambria"), Some(2));
        assert_eq!(
            list_match(&items, "cal"),
            Some(1),
            "a typed start picks the first"
        );
        assert_eq!(list_match(&items, "Zz"), None);
        assert_eq!(list_match(&items, ""), None);
        let ctx = egui::Context::default();
        let mut moved = Vec::new();
        for (k, from) in [
            (egui::Key::ArrowDown, Some(3)),
            (egui::Key::ArrowUp, Some(0)),
            (egui::Key::ArrowDown, None),
            (egui::Key::End, Some(1)),
            (egui::Key::PageUp, Some(3)),
        ] {
            let raw = egui::RawInput {
                events: vec![key(k)],
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| moved.push(list_key(ui, from, items.len())));
            out.textures_delta.clear();
        }
        assert_eq!(moved, [Some(3), Some(0), Some(0), Some(3), Some(0)]);
    }

    fn finds(out: &[DialogOutcome]) -> Vec<String> {
        out.iter()
            .filter_map(|o| match o {
                DialogOutcome::Command(AppCommand::FindWith(q)) => Some(q.text.clone()),
                _ => None,
            })
            .collect()
    }

    fn open(dialogs: &mut Dialogs, request: DialogRequest) {
        dialogs.open(
            request,
            &RibbonState::default(),
            &ViewState::default(),
            &Settings::default(),
        );
    }

    #[test]
    fn find_and_replace_enter_is_find_next_and_esc_closes() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let mut d = Dialogs::default();
        open(&mut d, DialogRequest::FindReplace { tab: 1 });
        frame(&ctx, &mut d, vec![]);
        assert_eq!(ctx.memory(|m| m.focused()), Some(Id::new("find.what")));
        frame(&ctx, &mut d, vec![egui::Event::Text("fox".into())]);
        // Enter finds, and the keyboard stays in Find what for the next Enter.
        let out = frame(&ctx, &mut d, vec![key(egui::Key::Enter)]);
        assert_eq!(finds(&out), ["fox"]);
        frame(&ctx, &mut d, vec![]);
        assert_eq!(ctx.memory(|m| m.focused()), Some(Id::new("find.what")));
        let out = frame(&ctx, &mut d, vec![key(egui::Key::Enter)]);
        assert_eq!(finds(&out), ["fox"]);
        assert!(d.find_active());
        // Esc in the field closes the window.
        frame(&ctx, &mut d, vec![]);
        frame(&ctx, &mut d, vec![key(egui::Key::Escape)]);
        assert!(d.find.is_none(), "Esc closed Find and Replace");
    }

    fn chord(key: egui::Key, ctrl: bool, alt: bool) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers {
                alt,
                ctrl,
                command: ctrl,
                ..Default::default()
            },
        }
    }

    #[test]
    fn word_shortcuts_in_find_and_replace_boxes_pick_tabs_and_keep_the_text() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let mut d = Dialogs::default();
        let f = |d: &Dialogs| {
            let f = d.find.as_ref().expect("Find and Replace is open");
            (f.tab, f.query.text.clone(), f.goto_value.clone())
        };
        let focused = |ctx: &egui::Context| ctx.memory(|m| m.focused());
        open(&mut d, DialogRequest::FindReplace { tab: 1 });
        d.seed_find(Some("dog".into()));
        frame(&ctx, &mut d, vec![]);
        // Ctrl+H in Find what: egui would delete a character; Word stays on Replace with
        // the text kept and selected, so typing replaces it.
        frame(&ctx, &mut d, vec![chord(egui::Key::H, true, false)]);
        frame(&ctx, &mut d, vec![]);
        assert_eq!(f(&d), (1, "dog".into(), String::new()));
        assert_eq!(focused(&ctx), Some(Id::new("find.what")));
        frame(&ctx, &mut d, vec![egui::Event::Text("cat".into())]);
        assert_eq!(f(&d).1, "cat");
        // Ctrl+K and Ctrl+U don't delete the line.
        frame(&ctx, &mut d, vec![chord(egui::Key::K, true, false)]);
        frame(&ctx, &mut d, vec![chord(egui::Key::U, true, false)]);
        assert_eq!(f(&d).1, "cat");
        // Ctrl+G goes to Go To; pressed again there it selects the number, so "2"
        // replaces "1" instead of making "12".
        frame(&ctx, &mut d, vec![chord(egui::Key::G, true, false)]);
        frame(&ctx, &mut d, vec![]);
        assert_eq!(f(&d).0, 2);
        assert_eq!(focused(&ctx), Some(Id::new("find.goto")));
        frame(&ctx, &mut d, vec![egui::Event::Text("1".into())]);
        frame(&ctx, &mut d, vec![chord(egui::Key::G, true, false)]);
        frame(&ctx, &mut d, vec![]);
        frame(&ctx, &mut d, vec![egui::Event::Text("2".into())]);
        assert_eq!(f(&d), (2, "cat".into(), "2".into()));
        // Ctrl+H there goes back to Replace (the page box keeps its "2"), Ctrl+F to
        // Find, F5 to Go To.
        frame(&ctx, &mut d, vec![chord(egui::Key::H, true, false)]);
        frame(&ctx, &mut d, vec![]);
        assert_eq!(f(&d), (1, "cat".into(), "2".into()));
        frame(&ctx, &mut d, vec![chord(egui::Key::F, true, false)]);
        frame(&ctx, &mut d, vec![]);
        assert_eq!(f(&d).0, 0);
        frame(&ctx, &mut d, vec![key(egui::Key::F5)]);
        frame(&ctx, &mut d, vec![]);
        assert_eq!(f(&d).0, 2);
    }

    #[test]
    fn find_and_replace_takes_its_alt_access_keys() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let mut d = Dialogs::default();
        let alt = |k: egui::Key, letter: &str| {
            // The chord, plus the text event the window system sends with it.
            vec![chord(k, false, true), egui::Event::Text(letter.into())]
        };
        open(&mut d, DialogRequest::FindReplace { tab: 1 });
        frame(&ctx, &mut d, vec![]);
        frame(&ctx, &mut d, vec![egui::Event::Text("fox".into())]);
        // Alt+I: Replace with.
        frame(&ctx, &mut d, alt(egui::Key::I, "i"));
        frame(&ctx, &mut d, vec![]);
        assert_eq!(ctx.memory(|m| m.focused()), Some(Id::new("find.with")));
        frame(&ctx, &mut d, vec![egui::Event::Text("cat".into())]);
        let q = ReplaceQuery {
            find: FindQuery {
                text: "fox".into(),
                ..FindQuery::default()
            },
            replace_with: "cat".into(),
        };
        // Alt+A: Replace All, and no "a" lands in the box.
        let out = frame(&ctx, &mut d, alt(egui::Key::A, "a"));
        assert_eq!(
            out,
            vec![DialogOutcome::Command(AppCommand::ReplaceAll(q.clone()))]
        );
        let out = frame(&ctx, &mut d, alt(egui::Key::R, "r"));
        assert_eq!(out, vec![DialogOutcome::Command(AppCommand::ReplaceOne(q))]);
        let out = frame(&ctx, &mut d, alt(egui::Key::F, "f"));
        assert_eq!(finds(&out), ["fox"]);
        let dlg = d.find.as_ref().unwrap();
        assert_eq!(
            (dlg.query.text.as_str(), dlg.replace.as_str()),
            ("fox", "cat")
        );
        // Alt+M / Alt+L: More and Less; Alt+D / Alt+G / Alt+P: the tabs.
        frame(&ctx, &mut d, alt(egui::Key::M, "m"));
        assert!(d.find.as_ref().unwrap().more);
        frame(&ctx, &mut d, alt(egui::Key::L, "l"));
        assert!(!d.find.as_ref().unwrap().more);
        for (k, letter, tab) in [
            (egui::Key::D, "d", 0),
            (egui::Key::G, "g", 2),
            (egui::Key::P, "p", 1),
        ] {
            frame(&ctx, &mut d, alt(k, letter));
            frame(&ctx, &mut d, vec![]);
            assert_eq!(d.find.as_ref().unwrap().tab, tab, "Alt+{letter}");
        }
        let dlg = d.find.as_ref().unwrap();
        assert_eq!(
            (dlg.query.text.as_str(), dlg.replace.as_str()),
            ("fox", "cat")
        );
    }

    #[test]
    fn find_and_replace_tabs_along_its_buttons_and_keeps_its_access_keys_there() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let mut d = Dialogs::default();
        let tab = || key(egui::Key::Tab);
        let focused = |ctx: &egui::Context| ctx.memory(|m| m.focused());
        open(&mut d, DialogRequest::FindReplace { tab: 1 });
        frame(&ctx, &mut d, vec![]);
        frame(&ctx, &mut d, vec![egui::Event::Text("quick".into())]);
        frame(&ctx, &mut d, vec![tab()]);
        frame(&ctx, &mut d, vec![]);
        assert_eq!(focused(&ctx), Some(Id::new("find.with")));
        frame(&ctx, &mut d, vec![egui::Event::Text("slow".into())]);
        // Tab goes More, Replace, Replace All, Find Next, Cancel: left to right.
        let mut xs = Vec::new();
        for _ in 0..5 {
            frame(&ctx, &mut d, vec![tab()]);
            frame(&ctx, &mut d, vec![]);
            let id = focused(&ctx).expect("a button has the keyboard");
            assert!(d.find_has_keyboard(&ctx), "the window keeps the keyboard");
            xs.push(ctx.read_response(id).expect("shown").rect.left());
        }
        assert!(xs.windows(2).all(|w| w[0] < w[1]), "left to right: {xs:?}");
        // The keyboard is on Cancel now: Alt+A is still Replace All, and types nothing.
        let q = ReplaceQuery {
            find: FindQuery {
                text: "quick".into(),
                ..FindQuery::default()
            },
            replace_with: "slow".into(),
        };
        let out = frame(
            &ctx,
            &mut d,
            vec![
                chord(egui::Key::A, false, true),
                egui::Event::Text("a".into()),
            ],
        );
        assert_eq!(out, vec![DialogOutcome::Command(AppCommand::ReplaceAll(q))]);
        let f = d.find.as_ref().unwrap();
        assert_eq!(
            (f.query.text.as_str(), f.replace.as_str()),
            ("quick", "slow")
        );
        // Like Enter, the access key leaves the keyboard in Find what. Two Tabs on, the
        // keyboard is on More: Esc there closes the window too.
        frame(&ctx, &mut d, vec![]);
        assert_eq!(focused(&ctx), Some(Id::new("find.what")));
        for _ in 0..2 {
            frame(&ctx, &mut d, vec![tab()]);
            frame(&ctx, &mut d, vec![]);
        }
        assert!(d.find_has_keyboard(&ctx));
        assert!(!is_find_field(focused(&ctx).unwrap()), "on a button");
        frame(&ctx, &mut d, vec![key(egui::Key::Escape)]);
        assert!(!d.find_open(), "Esc on a button closes Find and Replace");
    }

    #[test]
    fn tab_goes_round_find_and_replace_and_never_leaves_it() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let mut d = Dialogs::default();
        let focused = |ctx: &egui::Context| ctx.memory(|m| m.focused());
        // As the shell does it: the window's Tab handling runs before egui sees the keys.
        let press = |ctx: &egui::Context, d: &mut Dialogs, shift: bool| {
            let mut ev = vec![egui::Event::Key {
                key: egui::Key::Tab,
                physical_key: Some(egui::Key::Tab),
                pressed: true,
                repeat: false,
                modifiers: if shift {
                    egui::Modifiers::SHIFT
                } else {
                    egui::Modifiers::NONE
                },
            }];
            d.keep_tab_in_find(ctx, &mut ev);
            frame(ctx, d, ev);
            frame(ctx, d, vec![]);
            focused(ctx)
        };
        for tab in [1, 0, 2] {
            open(&mut d, DialogRequest::FindReplace { tab });
            frame(&ctx, &mut d, vec![]);
            frame(&ctx, &mut d, vec![]);
            let start = focused(&ctx);
            assert!(start.is_some_and(is_find_field), "tab {tab}: {start:?}");
            // Twice round the window: every stop is one of its controls, and the box the
            // keyboard started in comes round again.
            let mut seen = Vec::new();
            for _ in 0..30 {
                let id = press(&ctx, &mut d, false).expect("a control has the keyboard");
                assert!(d.find_has_keyboard(&ctx), "tab {tab}: left the window");
                seen.push(id);
            }
            assert!(seen.contains(&start.unwrap()), "tab {tab}: {seen:?}");
            // Shift+Tab goes back the same way, round the first control to the last.
            let (first, last) = d.find.as_ref().unwrap().tab_ring.expect("shown");
            ctx.memory_mut(|m| m.request_focus(first));
            frame(&ctx, &mut d, vec![]);
            assert_eq!(press(&ctx, &mut d, true), Some(last), "tab {tab}");
            assert_eq!(press(&ctx, &mut d, false), Some(first), "tab {tab}");
            frame(&ctx, &mut d, vec![key(egui::Key::Escape)]);
            assert!(!d.find_open());
        }
    }

    #[test]
    fn search_options_take_their_access_keys() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let mut d = Dialogs::default();
        let alt = |k: egui::Key, letter: &str| {
            vec![chord(k, false, true), egui::Event::Text(letter.into())]
        };
        open(&mut d, DialogRequest::FindReplace { tab: 1 });
        frame(&ctx, &mut d, vec![]);
        frame(&ctx, &mut d, vec![egui::Event::Text("fox".into())]);
        let q = |d: &Dialogs| d.find.as_ref().unwrap().query.clone();
        // Hidden under More >>, the options take no key.
        frame(&ctx, &mut d, alt(egui::Key::H, "h"));
        assert!(!q(&d).match_case);
        frame(&ctx, &mut d, alt(egui::Key::M, "m"));
        for (k, letter) in [
            (egui::Key::H, "h"),
            (egui::Key::Y, "y"),
            (egui::Key::X, "x"),
            (egui::Key::T, "t"),
            (egui::Key::S, "s"),
            (egui::Key::W, "w"),
        ] {
            frame(&ctx, &mut d, alt(k, letter));
        }
        let got = q(&d);
        assert!(
            got.match_case
                && got.whole_words
                && got.match_prefix
                && got.match_suffix
                && got.ignore_punctuation
                && got.ignore_white_space,
            "{got:?}"
        );
        assert_eq!(got.text, "fox", "no letter typed into Find what");
        // Alt+U: Use wildcards; the options it greys out then keep their value.
        frame(&ctx, &mut d, alt(egui::Key::U, "u"));
        frame(&ctx, &mut d, alt(egui::Key::H, "h"));
        let got = q(&d);
        assert!(got.use_wildcards && got.match_case, "{got:?}");
        frame(&ctx, &mut d, alt(egui::Key::U, "u"));
        frame(&ctx, &mut d, alt(egui::Key::H, "h"));
        assert!(!q(&d).use_wildcards && !q(&d).match_case);
    }

    #[test]
    fn go_to_tabs_previous_next_close() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let mut d = Dialogs::default();
        open(&mut d, DialogRequest::FindReplace { tab: 2 });
        frame(&ctx, &mut d, vec![]);
        assert_eq!(ctx.memory(|m| m.focused()), Some(Id::new("find.goto")));
        let mut row = Vec::new();
        for _ in 0..3 {
            frame(&ctx, &mut d, vec![key(egui::Key::Tab)]);
            frame(&ctx, &mut d, vec![]);
            let id = ctx.memory(|m| m.focused()).expect("focused");
            row.push(ctx.read_response(id).expect("shown").rect);
        }
        assert!(
            row.windows(2)
                .all(|w| w[0].left() < w[1].left()
                    && (w[0].center().y - w[1].center().y).abs() < 1.0),
            "Previous, Next, Close left to right on one row: {row:?}"
        );
    }

    #[test]
    fn search_remainder_question_names_the_count() {
        let (title, text) = search_remainder_question(2);
        assert_eq!(title, crate::identity::PRODUCT_NAME);
        assert_eq!(
            text,
            "Axentra Word has finished searching the selection. 2 replacements were made. Do you want to search the remainder of the document?"
        );
        assert!(
            search_remainder_question(1)
                .1
                .contains(" 1 replacement was made.")
        );
    }

    #[test]
    fn find_and_replace_stays_active_after_a_click_in_it() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let mut d = Dialogs::default();
        open(&mut d, DialogRequest::FindReplace { tab: 0 });
        frame(&ctx, &mut d, vec![]);
        frame(&ctx, &mut d, vec![egui::Event::Text("fox".into())]);
        let rect = ctx
            .memory(|m| m.area_rect(Id::new("dialog.find")))
            .expect("window shown");
        let press = |p: egui::Pos2, pressed: bool| egui::Event::PointerButton {
            pos: p,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        // A click on the window's empty top-right corner: nothing has focus, but the
        // window is still the user's (the app's Esc closes it), and Enter is Find Next.
        let p = pos2(rect.right() - 12.0, rect.top() + 4.0);
        frame(
            &ctx,
            &mut d,
            vec![
                egui::Event::PointerMoved(p),
                press(p, true),
                press(p, false),
            ],
        );
        frame(&ctx, &mut d, vec![]);
        assert!(d.find_active());
        // The window has the keyboard: the shell keeps the document's shortcuts and
        // KeyTips (Alt+F is File) out, so Alt+F here is Find Next.
        assert!(d.find_has_keyboard(&ctx));
        let out = frame(
            &ctx,
            &mut d,
            vec![
                chord(egui::Key::F, false, true),
                egui::Event::Text("f".into()),
            ],
        );
        assert_eq!(finds(&out), ["fox"]);
        let out = frame(&ctx, &mut d, vec![key(egui::Key::Enter)]);
        assert_eq!(finds(&out), ["fox"]);
        // A click outside (the document) hands attention back: Enter is not the
        // dialog's any more.
        let outside = pos2(5.0, 890.0);
        frame(
            &ctx,
            &mut d,
            vec![
                egui::Event::PointerMoved(outside),
                press(outside, true),
                press(outside, false),
            ],
        );
        assert!(!d.find_active());
        let out = frame(&ctx, &mut d, vec![key(egui::Key::Enter)]);
        assert!(finds(&out).is_empty());
    }

    #[test]
    fn modal_dialogs_focus_their_first_field() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let mut d = Dialogs::default();
        // Something behind the dialog had the keyboard.
        ctx.memory_mut(|m| m.request_focus(Id::new("ribbon.font")));
        open(&mut d, DialogRequest::Hyperlink);
        frame(&ctx, &mut d, vec![]);
        frame(&ctx, &mut d, vec![egui::Event::Text("example.com".into())]);
        let Some(Modal::Hyperlink(link)) = &d.modal else {
            panic!("hyperlink dialog open");
        };
        assert_eq!(link.spec.address, "example.com", "typing goes to Address");
        // Enter is OK.
        let out = frame(&ctx, &mut d, vec![key(egui::Key::Enter)]);
        assert!(d.modal.is_none());
        assert!(matches!(
            out.as_slice(),
            [DialogOutcome::Command(AppCommand::ApplyHyperlink(s))] if s.address == "example.com"
        ));
        // The Font dialog selects its font box, so typing replaces the name.
        open(&mut d, DialogRequest::Font);
        frame(&ctx, &mut d, vec![]);
        frame(&ctx, &mut d, vec![egui::Event::Text("Carlito".into())]);
        let Some(Modal::Font(f)) = &d.modal else {
            panic!("font dialog open");
        };
        assert_eq!(f.family, "Carlito");
        let out = frame(&ctx, &mut d, vec![key(egui::Key::Escape)]);
        assert!(d.modal.is_none(), "one Esc cancels, even from the font box");
        assert!(out.is_empty());
    }

    #[test]
    fn paragraph_and_page_setup_start_on_their_first_field() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let mut d = Dialogs::default();
        // Page Setup: Top has the keyboard with its value selected, so typing replaces it.
        open(&mut d, DialogRequest::PageSetup { tab: 0 });
        frame(&ctx, &mut d, vec![]);
        frame(&ctx, &mut d, vec![]);
        frame(&ctx, &mut d, vec![egui::Event::Text("2".into())]);
        let out = frame(&ctx, &mut d, vec![key(egui::Key::Enter)]);
        assert!(d.modal.is_none());
        assert!(
            matches!(
                out.first(),
                Some(DialogOutcome::Command(AppCommand::ApplyPageSetup(s))) if (s.top - 144.0).abs() < 0.01
            ),
            "Top became 2 inches: {out:?}"
        );
        // Paragraph: the keyboard is on Alignment, not lost behind the dialog.
        open(&mut d, DialogRequest::Paragraph);
        frame(&ctx, &mut d, vec![]);
        assert!(ctx.memory(|m| m.focused()).is_some(), "a field has focus");
        frame(&ctx, &mut d, vec![key(egui::Key::Escape)]);
    }

    #[test]
    fn down_and_up_choose_values_in_a_closed_drop_down() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let mut d = Dialogs::default();
        let alignment = |d: &Dialogs| match &d.modal {
            Some(Modal::Paragraph(p)) => p.alignment,
            _ => panic!("Paragraph is open"),
        };
        // Paragraph starts on Alignment (Left): Down picks Centered, then Right, and the
        // keyboard stays on the box.
        open(&mut d, DialogRequest::Paragraph);
        frame(&ctx, &mut d, vec![]);
        frame(&ctx, &mut d, vec![]);
        let field = ctx
            .memory(|m| m.focused())
            .expect("Alignment has the keyboard");
        frame(&ctx, &mut d, vec![key(egui::Key::ArrowDown)]);
        assert_eq!(alignment(&d), Justify::Center);
        frame(&ctx, &mut d, vec![key(egui::Key::ArrowDown)]);
        frame(&ctx, &mut d, vec![]);
        assert_eq!(alignment(&d), Justify::Right);
        assert_eq!(ctx.memory(|m| m.focused()), Some(field), "focus stayed");
        // Up goes back; it stops at the first value.
        for _ in 0..4 {
            frame(&ctx, &mut d, vec![key(egui::Key::ArrowUp)]);
        }
        assert_eq!(alignment(&d), Justify::Left);
        assert_eq!(ctx.memory(|m| m.focused()), Some(field));
        // Outline level (next with Tab) lists Body Text, then Level 1 to 9: Down from
        // Body Text is Level 1, not Level 9.
        let outline = |d: &Dialogs| match &d.modal {
            Some(Modal::Paragraph(p)) => p.outline,
            _ => panic!("Paragraph is open"),
        };
        assert_eq!(outline(&d), 9, "a Normal paragraph is Body Text");
        frame(&ctx, &mut d, vec![key(egui::Key::Tab)]);
        frame(&ctx, &mut d, vec![]);
        assert_ne!(ctx.memory(|m| m.focused()), Some(field), "Tab moved on");
        frame(&ctx, &mut d, vec![key(egui::Key::ArrowDown)]);
        assert_eq!(outline(&d), 0, "Level 1");
        frame(&ctx, &mut d, vec![key(egui::Key::ArrowDown)]);
        assert_eq!(outline(&d), 1, "Level 2");
        for _ in 0..3 {
            frame(&ctx, &mut d, vec![key(egui::Key::ArrowUp)]);
        }
        assert_eq!(outline(&d), 9, "back to Body Text, the first entry");
        assert_eq!(OUTLINE_LEVELS[0], 9);
        assert_eq!(OUTLINE_LEVELS[1..], [0, 1, 2, 3, 4, 5, 6, 7, 8]);
        frame(&ctx, &mut d, vec![key(egui::Key::Escape)]);
    }

    #[test]
    fn save_prompt_tabs_in_order_and_takes_access_keys() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let mut d = Dialogs::default();
        let save = |n: &str| DialogRequest::SaveChanges { name: n.into() };
        open(&mut d, save("Document1"));
        frame(&ctx, &mut d, vec![]);
        frame(&ctx, &mut d, vec![]);
        // Save is the default and has the keyboard; Tab goes to Don't Save.
        frame(&ctx, &mut d, vec![key(egui::Key::Tab)]);
        let out = frame(&ctx, &mut d, vec![key(egui::Key::Enter)]);
        assert_eq!(out, vec![DialogOutcome::SaveChoice(SaveChoice::DontSave)]);
        // N is Don't Save.
        open(&mut d, save("Document1"));
        frame(&ctx, &mut d, vec![]);
        let out = frame(&ctx, &mut d, vec![key(egui::Key::N)]);
        assert_eq!(out, vec![DialogOutcome::SaveChoice(SaveChoice::DontSave)]);
        // Enter alone is Save.
        open(&mut d, save("Document1"));
        frame(&ctx, &mut d, vec![]);
        let out = frame(&ctx, &mut d, vec![key(egui::Key::Enter)]);
        assert_eq!(out, vec![DialogOutcome::SaveChoice(SaveChoice::Save)]);
    }

    #[test]
    fn esc_on_a_save_question_cancels_rather_than_answering_no() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let mut d = Dialogs::default();
        let token = ConfirmToken::KeepPlainText {
            path: PathBuf::from("/tmp/notes.txt"),
        };
        open(
            &mut d,
            DialogRequest::Confirm {
                title: "Keep Text Only?".into(),
                text: "Formatting will be lost.".into(),
                token: token.clone(),
            },
        );
        frame(&ctx, &mut d, vec![]);
        let out = frame(&ctx, &mut d, vec![key(egui::Key::Escape)]);
        assert!(d.modal.is_none());
        assert_eq!(out, vec![DialogOutcome::ConfirmCancelled { token }]);
    }

    #[test]
    fn yes_no_questions_take_y_and_n() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let mut d = Dialogs::default();
        let token = ConfirmToken::SearchRemainder {
            query: ReplaceQuery::default(),
        };
        let ask = |d: &mut Dialogs| {
            open(
                d,
                DialogRequest::Confirm {
                    title: crate::identity::PRODUCT_NAME.into(),
                    text: "Do you want to search the remainder of the document?".into(),
                    token: token.clone(),
                },
            )
        };
        let alt = |k: egui::Key| egui::Event::Key {
            key: k,
            physical_key: Some(k),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::ALT,
        };
        for (press, yes) in [
            (key(egui::Key::N), false),
            (alt(egui::Key::N), false),
            (key(egui::Key::Y), true),
            (alt(egui::Key::Y), true),
        ] {
            ask(&mut d);
            frame(&ctx, &mut d, vec![]);
            let out = frame(&ctx, &mut d, vec![press.clone()]);
            assert!(d.modal.is_none(), "{press:?}");
            assert_eq!(
                out,
                vec![DialogOutcome::Confirmed {
                    token: token.clone(),
                    yes
                }],
                "{press:?}"
            );
        }
    }

    #[test]
    fn find_and_replace_remembers_its_text_and_options() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let mut d = Dialogs::default();
        open(&mut d, DialogRequest::FindReplace { tab: 1 });
        frame(&ctx, &mut d, vec![]);
        frame(&ctx, &mut d, vec![egui::Event::Text("cat".into())]);
        if let Some(f) = &mut d.find {
            f.more = true;
            f.query.use_wildcards = true;
            f.replace = "dog".into();
        }
        frame(&ctx, &mut d, vec![]);
        frame(&ctx, &mut d, vec![key(egui::Key::Escape)]);
        assert!(d.find.is_none());
        open(&mut d, DialogRequest::FindReplace { tab: 1 });
        let f = d.find.as_ref().expect("open again");
        assert_eq!(f.query.text, "cat");
        assert_eq!(f.replace, "dog");
        assert!(f.more && f.query.use_wildcards);
    }

    #[test]
    fn find_what_starts_selected_and_takes_the_selected_word() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let mut d = Dialogs::default();
        // Ctrl+H, search for "the", Esc.
        open(&mut d, DialogRequest::FindReplace { tab: 1 });
        frame(&ctx, &mut d, vec![]);
        frame(&ctx, &mut d, vec![egui::Event::Text("the".into())]);
        frame(&ctx, &mut d, vec![key(egui::Key::Escape)]);
        assert!(d.find.is_none());
        // Ctrl+H again: "the" is back and selected, so typing "fox" replaces it.
        open(&mut d, DialogRequest::FindReplace { tab: 1 });
        d.seed_find(None);
        frame(&ctx, &mut d, vec![]);
        assert_eq!(ctx.memory(|m| m.focused()), Some(Id::new("find.what")));
        frame(&ctx, &mut d, vec![egui::Event::Text("fox".into())]);
        assert_eq!(d.find.as_ref().unwrap().query.text, "fox");
        frame(&ctx, &mut d, vec![key(egui::Key::Escape)]);
        // A selected word: Find what takes it (selected too), and the last search waits.
        open(&mut d, DialogRequest::FindReplace { tab: 1 });
        d.seed_find(Some("bold ".into()));
        frame(&ctx, &mut d, vec![]);
        assert_eq!(d.find.as_ref().unwrap().query.text, "bold ");
        frame(&ctx, &mut d, vec![egui::Event::Text("x".into())]);
        assert_eq!(d.find.as_ref().unwrap().query.text, "x");
        // Ctrl+H while the window is open takes the new selection as well.
        open(&mut d, DialogRequest::FindReplace { tab: 0 });
        d.seed_find(Some("word".into()));
        frame(&ctx, &mut d, vec![]);
        frame(&ctx, &mut d, vec![egui::Event::Text("y".into())]);
        assert_eq!(d.find.as_ref().unwrap().query.text, "y");
    }

    #[test]
    fn tabbing_into_find_what_selects_its_text() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let mut d = Dialogs::default();
        open(&mut d, DialogRequest::FindReplace { tab: 0 });
        frame(&ctx, &mut d, vec![]);
        frame(&ctx, &mut d, vec![egui::Event::Text("needle".into())]);
        // Shift+Tab to the Go To tab and back: the box's text is selected again, so
        // typing replaces it (a Windows edit box).
        for k in [true, false] {
            let ev = egui::Event::Key {
                key: egui::Key::Tab,
                physical_key: Some(egui::Key::Tab),
                pressed: true,
                repeat: false,
                modifiers: if k {
                    egui::Modifiers::SHIFT
                } else {
                    egui::Modifiers::NONE
                },
            };
            frame(&ctx, &mut d, vec![ev]);
            frame(&ctx, &mut d, vec![]);
        }
        assert_eq!(ctx.memory(|m| m.focused()), Some(Id::new("find.what")));
        frame(&ctx, &mut d, vec![egui::Event::Text("pin".into())]);
        assert_eq!(d.find.as_ref().unwrap().query.text, "pin");
    }

    #[test]
    fn dialog_access_keys_are_underlined_only_while_alt_is_held() {
        // The labels carry their keys; what shows is the text without the marker.
        for (label, key) in [
            ("Fi&nd what:", 'n'),
            ("Replace w&ith:", 'i'),
            ("Matc&h case", 'h'),
            ("Find whole words onl&y", 'y'),
            ("&Use wildcards", 'u'),
            ("Match prefi&x", 'x'),
            ("Ma&tch suffix", 't'),
            ("Ignore punctuation character&s", 's'),
            ("Ignore &white-space characters", 'w'),
            ("&Find Next", 'f'),
            ("&Replace", 'r'),
            ("Replace &All", 'a'),
            ("&More >>", 'm'),
            ("<< &Less", 'l'),
        ] {
            let (text, at) = ui_kit::access_key_parts(label);
            let at = at.expect(label);
            assert_eq!(
                text.chars().nth(at).map(|c| c.to_ascii_lowercase()),
                Some(key),
                "{label}"
            );
            assert!(
                FIND_ACCESS_KEYS.iter().any(|(_, c)| *c == key),
                "{label}: {key} is one of Find and Replace's keys"
            );
        }
    }

    #[test]
    fn number_boxes_take_typing_over_their_value() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let mut d = Dialogs::default();
        // Insert Table: typing 3 makes 3 columns (not 53), Enter is OK.
        open(&mut d, DialogRequest::InsertTable);
        frame(&ctx, &mut d, vec![]);
        frame(&ctx, &mut d, vec![egui::Event::Text("3".into())]);
        let out = frame(&ctx, &mut d, vec![key(egui::Key::Enter)]);
        assert!(d.modal.is_none());
        assert!(
            matches!(
                out.first(),
                Some(DialogOutcome::Command(AppCommand::InsertTable {
                    cols: 3,
                    rows: 2
                }))
            ),
            "{out:?}"
        );
        // Zoom: 150 replaces 100 (not 100150, clamped to 500%).
        open(&mut d, DialogRequest::Zoom);
        frame(&ctx, &mut d, vec![]);
        frame(&ctx, &mut d, vec![egui::Event::Text("150".into())]);
        let out = frame(&ctx, &mut d, vec![key(egui::Key::Enter)]);
        assert_eq!(
            out,
            vec![DialogOutcome::Command(AppCommand::Zoom(
                ZoomCommand::Percent(150)
            ))]
        );
    }

    #[test]
    fn insert_table_remembers_dimensions_when_asked() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let mut d = Dialogs::default();
        open(&mut d, DialogRequest::InsertTable);
        if let Some(Modal::InsertTable(t)) = &mut d.modal {
            t.cols = 3;
            t.rows = 7;
        }
        frame(&ctx, &mut d, vec![]);
        frame(&ctx, &mut d, vec![key(egui::Key::Enter)]);
        open(&mut d, DialogRequest::InsertTable);
        let Some(Modal::InsertTable(t)) = &mut d.modal else {
            panic!("insert table open");
        };
        assert_eq!((t.cols, t.rows), (5, 2), "not remembered unless asked");
        t.cols = 3;
        t.rows = 7;
        t.remember = true;
        frame(&ctx, &mut d, vec![]);
        frame(&ctx, &mut d, vec![key(egui::Key::Enter)]);
        open(&mut d, DialogRequest::InsertTable);
        let Some(Modal::InsertTable(t)) = &d.modal else {
            panic!("insert table open");
        };
        assert_eq!((t.cols, t.rows, t.remember), (3, 7, true));
        // Cancel keeps what was remembered.
        frame(&ctx, &mut d, vec![key(egui::Key::Escape)]);
        open(&mut d, DialogRequest::InsertTable);
        assert!(matches!(&d.modal, Some(Modal::InsertTable(t)) if t.cols == 3));
    }

    #[test]
    fn insert_hyperlink_starts_from_the_selection_or_the_link() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let mut d = Dialogs::default();
        // Selected text: Text to display shows it and is sent back unchanged.
        open(&mut d, DialogRequest::Hyperlink);
        d.prefill_link(LinkDialogInit {
            spec: HyperlinkSpec {
                text_to_display: "site ".into(),
                ..HyperlinkSpec::default()
            },
            ..LinkDialogInit::default()
        });
        frame(&ctx, &mut d, vec![]);
        frame(&ctx, &mut d, vec![egui::Event::Text("example.com".into())]);
        let out = frame(&ctx, &mut d, vec![key(egui::Key::Enter)]);
        assert!(matches!(
            out.as_slice(),
            [DialogOutcome::Command(AppCommand::ApplyHyperlink(s))]
                if s.text_to_display == "site " && s.address == "example.com"
        ));
        // A selection with a picture is linked as it is: no display text goes back.
        open(&mut d, DialogRequest::Hyperlink);
        d.prefill_link(LinkDialogInit {
            display_locked: true,
            ..LinkDialogInit::default()
        });
        frame(&ctx, &mut d, vec![]);
        frame(&ctx, &mut d, vec![egui::Event::Text("example.com".into())]);
        let out = frame(&ctx, &mut d, vec![key(egui::Key::Enter)]);
        assert!(matches!(
            out.as_slice(),
            [DialogOutcome::Command(AppCommand::ApplyHyperlink(s))] if s.text_to_display.is_empty()
        ));
        // Edit Hyperlink: the address is there and selected, so typing replaces it.
        open(&mut d, DialogRequest::Hyperlink);
        d.prefill_link(LinkDialogInit {
            spec: HyperlinkSpec {
                text_to_display: "site".into(),
                address: "https://old.example/".into(),
                screen_tip: String::new(),
            },
            editing: true,
            ..LinkDialogInit::default()
        });
        frame(&ctx, &mut d, vec![]);
        frame(&ctx, &mut d, vec![egui::Event::Text("new.example".into())]);
        let out = frame(&ctx, &mut d, vec![key(egui::Key::Enter)]);
        assert!(
            matches!(
                out.as_slice(),
                [DialogOutcome::Command(AppCommand::ApplyHyperlink(s))]
                    if s.address == "new.example" && s.text_to_display == "site"
            ),
            "{out:?}"
        );
    }

    #[test]
    fn find_and_replace_moves_off_the_match() {
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(1400.0, 900.0));
        let win = Rect::from_min_size(pos2(460.0, 230.0), vec2(470.0, 260.0));
        // Covered: moves below the match.
        let hit = Rect::from_min_size(pos2(600.0, 300.0), vec2(40.0, 18.0));
        let p = dodge(win, hit, screen).expect("moves");
        assert!(p.y >= hit.bottom());
        assert_eq!(p.x, win.left());
        // No room below: above it.
        let low = Rect::from_min_size(pos2(600.0, 760.0), vec2(40.0, 18.0));
        let moved = Rect::from_min_size(pos2(460.0, 600.0), win.size());
        let p = dodge(moved, low, screen).expect("moves");
        assert!(p.y + win.height() <= low.top());
        // Not covered: stays.
        let far = Rect::from_min_size(pos2(100.0, 50.0), vec2(40.0, 18.0));
        assert_eq!(dodge(win, far, screen), None);
    }

    #[test]
    fn font_dialog_describes_the_kind_of_font() {
        assert!(font_description("Aptos (Body)").contains("body theme font"));
        assert!(font_description("+Headings").contains("heading theme font"));
        let arial = font_description("Arial");
        assert!(!arial.contains("theme"), "{arial}");
    }

    #[test]
    fn shortcuts_of_hidden_commands_are_not_listed() {
        let keymap = Keymap::word();
        let supports = |c: &AppCommand| crate::engine::commands::supported(c);
        let all = shortcut_rows(&keymap, &supports, "");
        assert!(all.iter().any(|(t, _)| t == "Bold"));
        for hidden in ["New Comment", "Track Changes", "Thesaurus"] {
            assert!(
                !all.iter().any(|(t, _)| t == hidden),
                "{hidden} is not available, so its shortcut is not listed"
            );
        }
        let every = shortcut_rows(&keymap, &|_| true, "comment");
        assert!(every.iter().any(|(t, _)| t == "New Comment"));
        let filtered = shortcut_rows(&keymap, &supports, "ctrl+b");
        assert!(
            filtered
                .iter()
                .all(|(_, k)| k.to_lowercase().contains("ctrl+b"))
        );
    }

    #[test]
    fn page_setup_starts_from_the_page() {
        let mut state = RibbonState::default();
        state.page.margins = Some(crate::command::MarginPreset::Narrow);
        let d = PageSetupDialog::from_state(&state, 9);
        assert_eq!(d.tab, 2);
        assert_eq!(d.s.top, 36.0);
        assert_eq!(d.s.paper_width, 612.0);
    }
}
