//! The classic ribbon: tab row, command card with groups, drop-downs, galleries and colour
//! pickers. Everything is painted from [`model::RibbonModel`]; commands are pushed into
//! [`RibbonCx::out`] for the shell to dispatch.
//!
//! Geometry follows research/word-features.md §1.2 and the suite's Outlook classic ribbon
//! (tabs ≈ 31 px, body ≈ 92 px): large buttons have a 32 px icon over the label, small
//! buttons a 16 px icon, three rows of 22 px, and a caption row with the dialog launcher.
//! When the window narrows, galleries shrink first, then groups drop their labels, then
//! collapse right-to-left into single drop-down buttons, as Word does.

pub mod colors;
mod key_tips;
pub mod model;

use std::collections::HashMap;

use eframe::egui::{
    self, Align2, Color32, Id, LayerId, Popup, PopupCloseBehavior, Rect, Response, Sense, Stroke,
    StrokeKind, Ui, pos2, vec2,
};

use aw_model::{Highlight, Justify};

use crate::command::{
    AppCommand, BorderChoice, CellVertical, ColorChoice, EditingMode, MarkupView, RibbonMode,
};
use crate::fonts;
use crate::host::{
    ContextFlags, FONT_SIZES, FormatPainterState, RibbonState, StyleInfo, ViewState,
    parse_font_size,
};
use crate::icons::IconCache;
use crate::keymap::Keymap;
use crate::settings::{MeasurementUnit, Settings};
use crate::theme::{Tokens, contrast};
use crate::ui_kit::{
    self, Dir, a11y_button, a11y_toggle, chevron, ink, paint_state, screen_tip, text_width,
};

use model::{
    ColorTarget, Control, ControlKind, GalleryKind, Group, Item, Menu, MenuItem, SpinField,
    StateKey, Tab, ToggleLabelState,
};
pub use model::{RibbonModel, TabId};

/// What the main part of a colour button applies: the colour it shows, the last one used
/// (Settings' `last_font_color`, `last_highlight` and `last_shading`).
pub fn quick_color_command(
    target: ColorTarget,
    font_color: u32,
    highlight: &str,
    shading: Option<u32>,
) -> AppCommand {
    let shading = shading.map_or(ColorChoice::NoColor, ColorChoice::Rgb);
    match target {
        ColorTarget::FontColor => AppCommand::FontColor(ColorChoice::Rgb(font_color)),
        ColorTarget::Highlight => AppCommand::Highlight(colors::highlight_from_name(highlight)),
        ColorTarget::Shading => AppCommand::Shading(shading),
        ColorTarget::TableShading => AppCommand::TableShading(shading),
        ColorTarget::UnderlineColor => AppCommand::UnderlineColor(ColorChoice::Automatic),
    }
}

/// A KeyTip badge (Word's small letter box) under the middle of `rect`.
pub fn paint_key_tip(ui: &Ui, rect: Rect, letter: &str, t: &Tokens) {
    let at = pos2(rect.center().x, rect.bottom() - 4.0);
    key_tips::paint_badge(ui.painter(), ui, at, letter, t);
}

/// Whether a control shows: the host implements what it does (unsupported controls
/// are hidden).
fn control_visible(control: &Control, supports: &dyn Fn(&AppCommand) -> bool) -> bool {
    match &control.kind {
        ControlKind::Label => true,
        ControlKind::Split { command, .. } => supports(command),
        _ => control.commands().iter().any(supports),
    }
}

/// Height of the tab row.
pub const TAB_ROW_HEIGHT: f32 = 32.0;
/// Height of the ribbon body (card plus its bottom margin).
pub const BODY_HEIGHT: f32 = 100.0;

const CARD_MARGIN_X: f32 = 6.0;
const CARD_MARGIN_BOTTOM: f32 = 6.0;
const CONTENT_TOP: f32 = 4.0;
const CONTENT_H: f32 = 68.0;
const CAPTION_H: f32 = 18.0;
const ROW_H: f32 = 22.0;
const GROUP_PAD: f32 = 5.0;
const ITEM_GAP: f32 = 2.0;
const LABEL_FONT: f32 = 12.0;
const STYLE_TILE: (f32, f32) = (74.0, 64.0);
const TABLE_TILE: (f32, f32) = (58.0, 50.0);
const GALLERY_SCROLL_W: f32 = 18.0;

/// Default symbols of Insert > Symbol (word-features §1.2.2).
pub const DEFAULT_SYMBOLS: [char; 20] = [
    '€', '£', '¥', '©', '®', '™', '±', '≠', '≤', '≥', '÷', '×', '∞', 'µ', 'α', 'β', 'π', 'Ω', '∑',
    '☺',
];

/// Everything the ribbon reads and writes in one frame.
pub struct RibbonCx<'a> {
    pub tokens: &'a Tokens,
    pub icons: &'a mut IconCache,
    pub keymap: &'a Keymap,
    pub state: &'a RibbonState,
    pub view: &'a ViewState,
    /// Whether the host implements a command (unsupported controls are hidden).
    pub supports: &'a dyn Fn(&AppCommand) -> bool,
    pub settings: &'a Settings,
    /// Installed font families for the Font box.
    pub font_families: &'a [String],
    /// The family list is still being read.
    pub fonts_loading: bool,
    pub editing_mode: EditingMode,
    /// Commands produced this frame.
    pub out: &'a mut Vec<AppCommand>,
}

impl RibbonCx<'_> {
    fn push(&mut self, command: AppCommand) {
        self.out.push(command);
    }

    fn visible(&self, control: &Control) -> bool {
        control_visible(control, self.supports)
    }

    fn enabled(&self, command: &AppCommand) -> bool {
        command_enabled(self.state, command)
    }

    /// A drop-down is usable when anything it offers is: in Viewing, Margins,
    /// Orientation, Change Case, Paste Options ... are greyed out like their commands.
    fn menu_enabled(&self, menu: &Menu) -> bool {
        let mut cmds = Vec::new();
        model_collect(menu, &mut cmds);
        cmds.is_empty() || cmds.iter().any(|c| (self.supports)(c) && self.enabled(c))
    }

    /// Whether any command of `control` can run now (a box or spin field is greyed out
    /// and refuses the keyboard when it can't, as in Word's Viewing mode).
    fn control_enabled(&self, control: &Control) -> bool {
        let cmds = control.commands();
        cmds.is_empty() || cmds.iter().any(|c| (self.supports)(c) && self.enabled(c))
    }

    fn checked(&self, key: StateKey) -> bool {
        let s = self.state;
        let v = self.view;
        match key {
            StateKey::Bold => s.bold,
            StateKey::Italic => s.italic,
            StateKey::Underline => s.underline.is_some(),
            StateKey::Strikethrough => s.strikethrough,
            StateKey::Subscript => s.subscript,
            StateKey::Superscript => s.superscript,
            StateKey::Align(j) => {
                s.align == Some(j) || (j == Justify::Both && s.align == Some(Justify::Distribute))
            }
            StateKey::Bullets => s.bullets,
            StateKey::Numbering => s.numbering,
            StateKey::Multilevel => s.multilevel,
            StateKey::ShowMarks => v.show_marks,
            StateKey::FormatPainter => s.format_painter != FormatPainterState::Off,
            StateKey::LineSpacing(m) => match s.paragraph.line_spacing {
                crate::command::LineSpacingRule::Single => (m - 1.0).abs() < 0.01,
                crate::command::LineSpacingRule::OnePointFive => (m - 1.5).abs() < 0.01,
                crate::command::LineSpacingRule::Double => (m - 2.0).abs() < 0.01,
                crate::command::LineSpacingRule::Multiple(x) => (x - m).abs() < 0.015,
                _ => false,
            },
            StateKey::TrackChanges => s.track_changes,
            StateKey::MarkupView(m) => s.markup_view == m,
            StateKey::ViewMode(m) => v.mode == m,
            StateKey::Focus => v.focus_mode,
            StateKey::Ruler => v.show_ruler,
            StateKey::Gridlines => v.show_gridlines,
            StateKey::NavigationPane => v.navigation_pane,
            StateKey::Margins(m) => s.page.margins == Some(m),
            StateKey::Orientation(o) => s.page.orientation == o,
            StateKey::PaperSize(p) => s.page.paper == Some(p),
            StateKey::Columns(c) => s.page.columns == Some(c),
            StateKey::TableOption(o) => {
                use crate::command::TableStyleOption as O;
                let t = &s.table;
                match o {
                    O::HeaderRow => t.header_row,
                    O::TotalRow => t.total_row,
                    O::BandedRows => t.banded_rows,
                    O::FirstColumn => t.first_column,
                    O::LastColumn => t.last_column,
                    O::BandedColumns => t.banded_columns,
                }
            }
            StateKey::RepeatHeaderRows => s.table.repeat_header_rows,
            StateKey::TableGridlines => v.show_table_gridlines,
            StateKey::DifferentFirstPage => s.header_footer.different_first_page,
            StateKey::DifferentOddEven => s.header_footer.different_odd_even,
            StateKey::ShowDocumentText => s.header_footer.show_document_text,
            StateKey::LinkToPrevious => s.header_footer.link_to_previous,
        }
    }

    fn shortcut(&self, command: &AppCommand) -> Option<String> {
        self.keymap.shortcut_for(command)
    }
}

/// How much of a group fits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GroupMode {
    Full,
    /// Stacked small buttons lose their labels.
    Compact,
    /// One drop-down button showing the whole group.
    Collapsed,
}

/// Keyboard focus requests for the Font boxes (Ctrl+Shift+P ...).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusTarget {
    FontName,
    FontSize,
}

/// Ribbon UI state.
pub struct RibbonUi {
    pub model: RibbonModel,
    active: TabId,
    collapsed: bool,
    overlay_open: bool,
    font_buf: String,
    size_buf: String,
    focus_request: Option<FocusTarget>,
    style_first: usize,
    table_style_first: usize,
    last_border: BorderChoice,
    last_table_border: BorderChoice,
    spin_edit: Option<(SpinField, String)>,
    more_colors: Option<(ColorTarget, Color32)>,
    prev_context: ContextFlags,
    /// A control whose drop-down should open on the next frame (`--popup` screenshots).
    open_popup: Option<String>,
    /// [`Self::open_popup`] came from the keyboard (a KeyTip).
    open_by_keyboard: bool,
    /// Gallery tile counts chosen by the last layout pass.
    gallery_tiles: HashMap<GalleryKind, usize>,
    grid_hover: Option<(u16, u16)>,
    /// The Insert Table grid's size chosen with the arrow keys (rows, columns).
    grid_key: Option<(u16, u16)>,
    /// Word's KeyTips are showing, and at which level (see [`key_tips`]).
    key_tips: Option<key_tips::Level>,
    /// The letters of a KeyTip typed so far at that level (Alt, H, F: "F").
    key_tip_typed: String,
    /// Control KeyTip badges of this frame, painted over the ribbon at the end.
    key_tip_marks: Vec<(egui::Pos2, &'static str)>,
    /// A spin box (by control id) whose box gets the keyboard on the next frame.
    focus_spin: Option<&'static str>,
    /// The groups the last layout collapsed to one button (a narrow window), and their
    /// tab: they get KeyTips of their own, and their hidden controls get none.
    collapsed_groups: (TabId, Vec<&'static str>),
    /// The group whose controls are being painted (for their KeyTip badges).
    badge_group: Option<&'static str>,
    /// A collapsed group whose drop-down is open, kept open while a drop-down inside it
    /// (Bullets, Line Spacing) has taken egui's one open popup.
    open_group: Option<&'static str>,
    /// Close a collapsed group's drop-down on the next frame (a KeyTip inside it ran a
    /// command, or Esc went back a level).
    close_group_popup: bool,
    /// A drop-down inside a collapsed group opened by its KeyTip at the group's level
    /// (Alt, H, Z, P, U): Esc in it goes back to the group's KeyTips, as in Word.
    group_tips_after_child: Option<(TabId, &'static str)>,
    /// The drop-down opened inside [`Self::open_group`] (its popup id), which the group
    /// stays down under.
    group_child: Option<Id>,
    /// The Quick Access Toolbar's commands in order, for its KeyTips.
    qat: Vec<AppCommand>,
}

impl Default for RibbonUi {
    fn default() -> Self {
        Self::new()
    }
}

impl RibbonUi {
    /// The Word ribbon, Home tab selected.
    pub fn new() -> Self {
        Self {
            model: RibbonModel::word(),
            active: TabId::Home,
            collapsed: false,
            overlay_open: false,
            font_buf: String::new(),
            size_buf: String::new(),
            focus_request: None,
            style_first: 0,
            table_style_first: 0,
            last_border: BorderChoice::Bottom,
            last_table_border: BorderChoice::All,
            spin_edit: None,
            more_colors: None,
            prev_context: ContextFlags::default(),
            open_popup: None,
            open_by_keyboard: false,
            gallery_tiles: HashMap::new(),
            grid_hover: None,
            grid_key: None,
            key_tips: None,
            key_tip_typed: String::new(),
            key_tip_marks: Vec::new(),
            focus_spin: None,
            collapsed_groups: (TabId::Home, Vec::new()),
            badge_group: None,
            open_group: None,
            close_group_popup: false,
            group_tips_after_child: None,
            group_child: None,
            qat: Vec::new(),
        }
    }

    /// The selected tab.
    pub fn active_tab(&self) -> TabId {
        self.active
    }

    /// Select a tab (contextual tabs only when their context is active).
    pub fn select_tab(&mut self, tab: TabId) {
        self.active = tab;
    }

    /// "Show tabs only" mode.
    pub fn is_collapsed(&self) -> bool {
        self.collapsed
    }

    /// Set "Show tabs only".
    pub fn set_collapsed(&mut self, collapsed: bool) {
        self.collapsed = collapsed;
        self.overlay_open = false;
    }

    /// Whether the collapsed ribbon is temporarily shown over the document.
    pub fn overlay_open(&self) -> bool {
        self.collapsed && self.overlay_open
    }

    /// Hide the temporary ribbon.
    pub fn close_overlay(&mut self) {
        self.overlay_open = false;
    }

    /// Ask for keyboard focus in the Font or Font Size box on the next frame.
    pub fn request_focus(&mut self, target: FocusTarget) {
        self.active = TabId::Home;
        if self.collapsed {
            self.overlay_open = true;
        }
        self.focus_request = Some(target);
    }

    /// Open a control's drop-down on the next frame (by control id, e.g.
    /// `home.font.color`).
    pub fn open_popup(&mut self, control_id: &str) {
        self.open_popup = Some(control_id.to_owned());
        self.open_by_keyboard = false;
    }

    /// [`Self::open_popup`] from the keyboard (a KeyTip): the drop-down starts with an
    /// item highlighted, so the arrows and Enter work at once.
    pub(super) fn open_popup_from_keyboard(&mut self, control_id: &str) {
        self.open_popup(control_id);
        self.open_by_keyboard = true;
    }

    /// Follow the selection's contextual tabs: switch to Header & Footer and Picture
    /// Format when they appear (as Word does), and leave a contextual tab that disappears.
    pub fn sync_context(&mut self, flags: ContextFlags) {
        let prev = self.prev_context;
        if flags.header_footer && !prev.header_footer {
            self.active = TabId::HeaderFooter;
        }
        if flags.picture && !prev.picture {
            self.active = TabId::PictureFormat;
        }
        let still_valid = match self.active {
            TabId::TableDesign | TabId::TableLayout => flags.table,
            TabId::HeaderFooter => flags.header_footer,
            TabId::PictureFormat => flags.picture,
            _ => true,
        };
        if !still_valid {
            self.active = TabId::Home;
        }
        self.prev_context = flags;
    }

    fn visible_tabs(&self, flags: ContextFlags) -> Vec<&Tab> {
        self.model
            .tabs
            .iter()
            .filter(|t| match t.context {
                None => true,
                Some(model::ContextKind::Table) => flags.table,
                Some(model::ContextKind::HeaderFooter) => flags.header_footer,
                Some(model::ContextKind::Picture) => flags.picture,
            })
            .collect()
    }

    // -----------------------------------------------------------------------------------
    // Tab row
    // -----------------------------------------------------------------------------------

    /// Paint the tab row (File, Home, Insert, ... contextual tabs) into `ui`'s rect.
    pub fn show_tab_row(&mut self, ui: &mut Ui, cx: &mut RibbonCx) {
        let t = cx.tokens;
        let rect = ui.max_rect();
        ui.painter().rect_filled(rect, 0.0, t.ribbon);
        let mut x = rect.left() + 8.0;
        let font = fonts::ui(13.0);
        let tab_h = rect.height() - 4.0;

        // File opens Backstage.
        let file_w = text_width(ui, "File", font.clone()) + 22.0;
        let file_rect = Rect::from_min_size(pos2(x, rect.top() + 2.0), vec2(file_w, tab_h));
        let file = ui.interact(file_rect, Id::new("ribbon.tab.file"), Sense::click());
        if file.hovered() {
            ui.painter()
                .rect_filled(file_rect.shrink2(vec2(1.0, 3.0)), 4.0, t.hover);
        }
        ui_kit::focus_ring_if(ui, &file, file_rect.shrink2(vec2(3.0, 5.0)), t);
        ui.painter().text(
            file_rect.center(),
            Align2::CENTER_CENTER,
            "File",
            font.clone(),
            t.text,
        );
        if let Some(tip) = self.tab_badge("F") {
            paint_key_tip(ui, file_rect, tip, t);
        }
        a11y_button(&file, "File", true);
        if screen_tip(
            file,
            "File",
            Some("Alt+F"),
            "Open, save, print and share your document.",
        )
        .clicked()
        {
            cx.push(AppCommand::ShowBackstage(
                crate::command::BackstagePage::Home,
            ));
        }
        x += file_w + 2.0;

        let flags = cx.state.context;
        let tabs: Vec<(TabId, &'static str, bool, &'static str)> = self
            .visible_tabs(flags)
            .iter()
            .map(|t| (t.id, t.label, t.context.is_some(), t.key_tip))
            .collect();
        let mut clicked_tab = None;
        for (id, label, contextual, key_tip) in tabs {
            let selected = id == self.active && (!self.collapsed || self.overlay_open);
            let f = if selected {
                fonts::semibold(13.0)
            } else {
                font.clone()
            };
            let w = text_width(ui, label, f.clone()) + 22.0;
            let tab_rect = Rect::from_min_size(pos2(x, rect.top() + 2.0), vec2(w, tab_h));
            let resp = ui.interact(
                tab_rect,
                Id::new(("ribbon.tab", label, contextual)),
                Sense::click(),
            );
            if resp.hovered() && !selected {
                ui.painter()
                    .rect_filled(tab_rect.shrink2(vec2(1.0, 3.0)), 4.0, t.hover);
            }
            ui_kit::focus_ring_if(ui, &resp, tab_rect.shrink2(vec2(3.0, 5.0)), t);
            let color = if contextual {
                t.contextual
            } else if selected {
                t.accent_strong
            } else {
                t.text
            };
            ui.painter().text(
                tab_rect.center(),
                Align2::CENTER_CENTER,
                label,
                f.clone(),
                if selected && !contextual {
                    t.text
                } else {
                    color
                },
            );
            if selected {
                let tw = text_width(ui, label, f);
                let bar = Rect::from_center_size(
                    pos2(tab_rect.center().x, tab_rect.bottom() - 2.5),
                    vec2(tw.max(16.0), 3.0),
                );
                ui.painter().rect_filled(bar, 1.5, t.accent);
            }
            if let Some(tip) = self.tab_badge(key_tip) {
                paint_key_tip(ui, tab_rect, tip, t);
            }
            a11y_toggle(&resp, label, true, selected, false);
            if resp.clicked() {
                clicked_tab = Some(id);
            }
            if resp.double_clicked() {
                cx.push(AppCommand::ToggleRibbon);
            }
            x += w + 2.0;
        }
        if let Some(id) = clicked_tab {
            if self.collapsed {
                self.overlay_open = !(self.overlay_open && self.active == id);
            }
            self.active = id;
        }

        // Right end: Editing mode drop-down (Comments when the host has a comments pane).
        let mut right = rect.right() - 10.0;
        let mode = cx.editing_mode;
        let label = mode.label();
        let w = 16.0 + 6.0 + text_width(ui, label, font.clone()) + 18.0 + 12.0;
        let edit_rect = Rect::from_min_size(
            pos2(right - w, rect.top() + 4.0),
            vec2(w, rect.height() - 8.0),
        );
        let resp = ui.interact(edit_rect, Id::new("ribbon.editing-mode"), Sense::click());
        paint_state(ui, edit_rect, &resp, false, true, t);
        ui.painter().rect_stroke(
            edit_rect,
            4.0,
            Stroke::new(1.0, t.field_border),
            StrokeKind::Inside,
        );
        let icon = match mode {
            EditingMode::Editing => "edit",
            EditingMode::Reviewing => "document_edit",
            EditingMode::Viewing => "eye",
        };
        cx.icons.paint(
            ui,
            Rect::from_center_size(
                pos2(edit_rect.left() + 16.0, edit_rect.center().y),
                vec2(16.0, 16.0),
            ),
            icon,
            16.0,
            t.text,
            t.accent,
        );
        ui.painter().text(
            pos2(edit_rect.left() + 28.0, edit_rect.center().y),
            Align2::LEFT_CENTER,
            label,
            font.clone(),
            t.text,
        );
        chevron(
            ui.painter(),
            pos2(edit_rect.right() - 12.0, edit_rect.center().y),
            7.0,
            Dir::Down,
            t.text,
        );
        a11y_button(&resp, &format!("Editing mode: {label}"), true);
        let reviewing = (cx.supports)(&AppCommand::SetEditingMode(EditingMode::Reviewing));
        let resp = screen_tip(
            resp,
            "Editing mode",
            None,
            if reviewing {
                "Edit directly, suggest changes, or only view the document."
            } else {
                "Edit the document directly, or only view it."
            },
        );
        Popup::menu(&resp).show(|ui| {
            ui.set_min_width(240.0);
            for m in EditingMode::ALL {
                // Reviewing (edits become tracked suggestions) is hidden until tracked
                // changes can be recorded.
                if !(cx.supports)(&AppCommand::SetEditingMode(m)) {
                    continue;
                }
                let row = rich_row(
                    ui,
                    cx.icons,
                    t,
                    Some(match m {
                        EditingMode::Editing => "edit",
                        EditingMode::Reviewing => "document_edit",
                        EditingMode::Viewing => "eye",
                    }),
                    m.label(),
                    m.description(),
                    m == mode,
                    36.0,
                );
                if row.clicked() {
                    cx.push(AppCommand::SetEditingMode(m));
                }
            }
        });
        right = edit_rect.left() - 8.0;
        if (cx.supports)(&AppCommand::ShowComments) {
            let label = "Comments";
            let w = 16.0 + 6.0 + text_width(ui, label, font.clone()) + 16.0;
            let r = Rect::from_min_size(
                pos2(right - w, rect.top() + 4.0),
                vec2(w, rect.height() - 8.0),
            );
            let resp = ui.interact(r, Id::new("ribbon.comments"), Sense::click());
            paint_state(ui, r, &resp, false, true, t);
            ui.painter()
                .rect_stroke(r, 4.0, Stroke::new(1.0, t.field_border), StrokeKind::Inside);
            cx.icons.paint(
                ui,
                Rect::from_center_size(pos2(r.left() + 16.0, r.center().y), vec2(16.0, 16.0)),
                "comment_multiple",
                16.0,
                t.text,
                t.accent,
            );
            ui.painter().text(
                pos2(r.left() + 28.0, r.center().y),
                Align2::LEFT_CENTER,
                label,
                font,
                t.text,
            );
            a11y_button(&resp, label, true);
            if screen_tip(
                resp,
                label,
                None,
                "Open the Comments pane to see every comment in the document.",
            )
            .clicked()
            {
                cx.push(AppCommand::ShowComments);
            }
        }
    }

    // -----------------------------------------------------------------------------------
    // Body
    // -----------------------------------------------------------------------------------

    /// Paint the command card for the selected tab into `ui`'s rect.
    pub fn show_body(&mut self, ui: &mut Ui, cx: &mut RibbonCx) {
        self.key_tip_marks.clear();
        self.paint_body(ui, cx);
        self.paint_key_tip_marks(ui, cx.tokens);
        // A request for a control this layout did not paint (hidden in a collapsed group)
        // is dropped: it must never open a drop-down or take the keyboard later, when the
        // window is wider.
        self.open_popup = None;
        self.open_by_keyboard = false;
        self.focus_spin = None;
        self.focus_request = None;
    }

    fn paint_body(&mut self, ui: &mut Ui, cx: &mut RibbonCx) {
        let t = cx.tokens;
        let outer = ui.max_rect();
        ui.painter().rect_filled(outer, 0.0, t.ribbon);
        let card = Rect::from_min_max(
            pos2(outer.left() + CARD_MARGIN_X, outer.top()),
            pos2(
                outer.right() - CARD_MARGIN_X,
                outer.bottom() - CARD_MARGIN_BOTTOM,
            ),
        );
        ui.painter().rect_filled(card, 8.0, t.panel);
        ui.painter().rect_stroke(
            card,
            8.0,
            Stroke::new(1.0, t.panel_border),
            StrokeKind::Inside,
        );

        let Some(tab) = self.model.tab(self.active).cloned() else {
            return;
        };
        let groups: Vec<Group> = tab
            .groups
            .iter()
            .filter_map(|g| visible_group(g, cx))
            .collect();

        // Ribbon Display Options at the bottom right.
        let opts_rect = Rect::from_min_size(
            pos2(card.right() - 26.0, card.bottom() - 24.0),
            vec2(20.0, 20.0),
        );
        self.display_options(ui, opts_rect, cx);

        // Layout: shrink galleries, then compact, then collapse from the right.
        let avail = card.width() - 34.0;
        let mut modes = vec![GroupMode::Full; groups.len()];
        let mut tiles: HashMap<GalleryKind, usize> = [
            (GalleryKind::Styles, 7usize),
            (GalleryKind::TableStyles, 5usize),
        ]
        .into_iter()
        .collect();
        let width_of = |this: &Self,
                        ui: &Ui,
                        modes: &[GroupMode],
                        tiles: &HashMap<GalleryKind, usize>,
                        cx: &RibbonCx|
         -> f32 {
            groups
                .iter()
                .zip(modes)
                .map(|(g, m)| this.group_width(ui, g, *m, tiles, cx) + 1.0)
                .sum::<f32>()
        };
        let present: Vec<GalleryKind> = [GalleryKind::Styles, GalleryKind::TableStyles]
            .into_iter()
            .filter(|k| groups.iter().any(|g| g.items.contains(&Item::Gallery(*k))))
            .collect();
        'shrink: while width_of(self, ui, &modes, &tiles, cx) > avail {
            for k in &present {
                if let Some(n) = tiles.get_mut(k)
                    && *n > 3
                {
                    *n -= 1;
                    continue 'shrink;
                }
            }
            break;
        }
        for target in [GroupMode::Compact, GroupMode::Collapsed] {
            for i in (0..groups.len()).rev() {
                if width_of(self, ui, &modes, &tiles, cx) <= avail {
                    break;
                }
                // Never collapse the first group (Undo on Home) to a single button; it is tiny.
                if target == GroupMode::Collapsed && i == 0 {
                    continue;
                }
                modes[i] = target;
            }
        }
        self.gallery_tiles = tiles.clone();
        self.collapsed_groups = (
            self.active,
            groups
                .iter()
                .zip(&modes)
                .filter(|(_, m)| **m == GroupMode::Collapsed)
                .map(|(g, _)| g.id)
                .collect(),
        );

        let mut x = card.left() + 4.0;
        let top = card.top() + CONTENT_TOP;
        let clip = ui.clip_rect().intersect(card.shrink(1.0));
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(card));
        child.set_clip_rect(clip);
        for (i, (group, mode)) in groups.iter().zip(&modes).enumerate() {
            let w = self.group_width(&child, group, *mode, &tiles, cx);
            let rect = Rect::from_min_size(pos2(x, top), vec2(w, CONTENT_H + CAPTION_H));
            self.paint_group(&mut child, rect, group, *mode, &tiles, cx);
            x += w;
            if i + 1 < groups.len() {
                child.painter().vline(
                    x + 0.5,
                    (top + 4.0)..=(top + CONTENT_H + CAPTION_H - 4.0),
                    Stroke::new(1.0, t.divider),
                );
            }
            x += 1.0;
        }
    }

    fn display_options(&mut self, ui: &mut Ui, rect: Rect, cx: &mut RibbonCx) {
        let t = cx.tokens;
        let resp = ui.interact(rect, Id::new("ribbon.display-options"), Sense::click());
        paint_state(ui, rect, &resp, false, true, t);
        chevron(ui.painter(), rect.center(), 8.0, Dir::Down, t.muted);
        a11y_button(&resp, "Ribbon Display Options", true);
        let resp = screen_tip(
            resp,
            "Ribbon Display Options",
            Some("Ctrl+F1"),
            "Show tabs only, or always show the ribbon.",
        );
        Popup::menu(&resp).show(|ui| {
            ui.set_min_width(230.0);
            let row = rich_row(
                ui,
                cx.icons,
                t,
                Some("panel_left"),
                "Show tabs only",
                "Show only the ribbon tabs. Click a tab to show the commands.",
                self.collapsed,
                40.0,
            );
            if row.clicked() {
                cx.push(AppCommand::SetRibbonMode(RibbonMode::TabsOnly));
            }
            let row = rich_row(
                ui,
                cx.icons,
                t,
                Some("pin"),
                "Always show Ribbon",
                "Keep the ribbon always visible.",
                !self.collapsed,
                40.0,
            );
            if row.clicked() {
                cx.push(AppCommand::SetRibbonMode(RibbonMode::AlwaysShow));
            }
        });
    }

    fn group_width(
        &self,
        ui: &Ui,
        group: &Group,
        mode: GroupMode,
        tiles: &HashMap<GalleryKind, usize>,
        cx: &RibbonCx,
    ) -> f32 {
        let caption = text_width(ui, group.label, fonts::ui(11.5))
            + if group.launcher.is_some() { 22.0 } else { 8.0 };
        let content = match mode {
            GroupMode::Collapsed => large_width(ui, group.label, true),
            _ => {
                let items: Vec<f32> = group
                    .items
                    .iter()
                    .map(|i| item_width(ui, i, mode, tiles, cx))
                    .collect();
                items.iter().sum::<f32>() + ITEM_GAP * (items.len().saturating_sub(1)) as f32
            }
        };
        content.max(caption) + GROUP_PAD * 2.0
    }

    fn paint_group(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        group: &Group,
        mode: GroupMode,
        tiles: &HashMap<GalleryKind, usize>,
        cx: &mut RibbonCx,
    ) {
        let t = cx.tokens;
        let content = Rect::from_min_size(
            pos2(rect.left() + GROUP_PAD, rect.top()),
            vec2(rect.width() - 2.0 * GROUP_PAD, CONTENT_H),
        );
        if mode == GroupMode::Collapsed {
            let resp = large_face(
                ui,
                cx,
                content,
                Id::new((group.id, "collapsed")),
                Some(group.icon),
                group.label,
                true,
                false,
                true,
            );
            if let Some(tip) = self.group_badge(group.id) {
                self.mark_key_tip(content, true, tip);
            }
            let resp = screen_tip(resp, group.label, None, "");
            let ctx = ui.ctx().clone();
            let popup_id = Popup::default_response_id(&resp);
            if resp.clicked() {
                Popup::toggle_id(&ctx, popup_id);
            }
            if self.take_open_request(&ctx, group.id) {
                Popup::open_id(&ctx, popup_id);
            }
            if std::mem::take(&mut self.close_group_popup) {
                Popup::close_id(&ctx, popup_id);
                self.open_group = None;
            }
            // egui keeps one popup open: a drop-down inside the group (Bullets, Line
            // Spacing) takes it, and the group stays down under it until it closes. A
            // drop-down opened elsewhere (Font Color on the ribbon) closes the group.
            let own = Popup::is_id_open(&ctx, popup_id);
            let under_child = !own
                && self.open_group == Some(group.id)
                && self.group_child.is_some()
                && ui_kit::open_popup_layer(&ctx, popup_id).map(|l| l.id) == self.group_child;
            if own || under_child {
                self.open_group = Some(group.id);
                let group = group.clone();
                let tiles = tiles.clone();
                let ran = cx.out.len();
                let popup = Popup::new(popup_id, ctx.clone(), resp.rect, ui.layer_id())
                    .kind(egui::PopupKind::Menu)
                    .close_behavior(PopupCloseBehavior::CloseOnClickOutside);
                let popup = if own {
                    popup.open_memory(None)
                } else {
                    popup.open(true)
                };
                let shown = popup.show(|ui| {
                    let w = self.group_width(ui, &group, GroupMode::Full, &tiles, cx);
                    let (r, _) =
                        ui.allocate_exact_size(vec2(w, CONTENT_H + CAPTION_H), Sense::hover());
                    self.paint_group(ui, r, &group, GroupMode::Full, &tiles, cx);
                });
                let layer = LayerId::new(egui::PopupKind::Menu.order(), popup_id);
                if let Some(child) = ui_kit::open_popup_layer(&ctx, popup_id) {
                    // The drop-down opened inside the group is drawn over it and takes
                    // the clicks, however the two were raised (a click raises the group).
                    ctx.set_sublayer(layer, child);
                    self.group_child = Some(child.id);
                } else if under_child && cx.out.len() == ran {
                    // The drop-down inside closed without running anything: Esc goes back
                    // one level to the group's drop-down (with its KeyTips when the
                    // drop-down came from one), as does a click elsewhere in the group.
                    let esc = ctx.input(|i| i.key_pressed(egui::Key::Escape));
                    let in_group = ctx.input(|i| {
                        i.pointer.any_click()
                            && i.pointer
                                .interact_pos()
                                .zip(shown.as_ref())
                                .is_some_and(|(p, s)| s.response.rect.contains(p))
                    });
                    if esc || in_group {
                        Popup::open_id(&ctx, popup_id);
                        if esc
                            && let Some((tab, g)) = self.group_tips_after_child.take()
                            && g == group.id
                        {
                            self.key_tips = Some(key_tips::Level::Group(tab, g));
                            self.key_tip_typed.clear();
                        }
                    }
                }
            } else if self.open_group == Some(group.id) {
                self.open_group = None;
                self.group_child = None;
                self.group_tips_after_child = None;
            }
        } else {
            let outer = self.badge_group.replace(group.id);
            let mut x = content.left();
            let content_width: f32 = group
                .items
                .iter()
                .map(|i| item_width(ui, i, mode, tiles, cx))
                .sum::<f32>()
                + ITEM_GAP * (group.items.len().saturating_sub(1)) as f32;
            // Centre narrow content under a wide caption.
            x += ((content.width() - content_width) / 2.0).max(0.0);
            for item in &group.items {
                let w = item_width(ui, item, mode, tiles, cx);
                let r = Rect::from_min_size(pos2(x, content.top()), vec2(w, CONTENT_H));
                self.paint_item(ui, r, item, mode, tiles, cx);
                x += w + ITEM_GAP;
            }
            self.badge_group = outer;
        }
        // Caption and launcher.
        let cap = Rect::from_min_size(
            pos2(rect.left(), rect.top() + CONTENT_H),
            vec2(rect.width(), CAPTION_H),
        );
        let cap_center = if group.launcher.is_some() {
            pos2(cap.center().x - 7.0, cap.center().y)
        } else {
            cap.center()
        };
        ui.painter().text(
            cap_center,
            Align2::CENTER_CENTER,
            group.label,
            fonts::ui(11.5),
            t.muted,
        );
        // A collapsed group's launcher is in its drop-down.
        if let Some((command, tip)) = group
            .launcher
            .as_ref()
            .filter(|_| mode != GroupMode::Collapsed)
        {
            let outer = self.badge_group.replace(group.id);
            let lr =
                Rect::from_center_size(pos2(cap.right() - 10.0, cap.center().y), vec2(16.0, 16.0));
            // Greyed out while viewing, like the context menu's Font... and Paragraph...
            let enabled = cx.enabled(command);
            let sense = if enabled {
                Sense::click()
            } else {
                Sense::hover()
            };
            let resp = ui.interact(lr, Id::new((group.id, "launcher")), sense);
            paint_state(ui, lr, &resp, false, enabled, t);
            ui_kit::launcher_glyph(ui.painter(), lr, if enabled { t.muted } else { t.disabled });
            if let Some(tip) = self.launcher_badge(group.id) {
                self.mark_key_tip(lr, true, tip);
            }
            self.badge_group = outer;
            a11y_button(&resp, &format!("{} Settings", group.label), enabled);
            if screen_tip(
                resp,
                &format!("{} Settings", group.label),
                cx.shortcut(command).as_deref(),
                tip,
            )
            .clicked()
                && enabled
            {
                cx.push(command.clone());
            }
        }
    }

    fn paint_item(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        item: &Item,
        mode: GroupMode,
        tiles: &HashMap<GalleryKind, usize>,
        cx: &mut RibbonCx,
    ) {
        match item {
            Item::Large(control) => {
                self.paint_large(ui, rect, control, cx);
                if let Some(tip) = self.control_badge(control.id) {
                    self.mark_key_tip(rect, true, tip);
                }
            }
            Item::Stack(controls) => {
                let visible: Vec<&Control> = controls.iter().filter(|c| cx.visible(c)).collect();
                for (i, c) in visible.iter().enumerate() {
                    let show_label = c.show_label && mode == GroupMode::Full;
                    let w = small_width(ui, c, show_label).min(rect.width());
                    let r = Rect::from_min_size(
                        pos2(rect.left(), rect.top() + i as f32 * ROW_H + 1.0),
                        vec2(w, ROW_H),
                    );
                    self.paint_small(ui, r, c, show_label, cx);
                    if let Some(tip) = self.control_badge(c.id) {
                        self.mark_key_tip(r, false, tip);
                    }
                }
            }
            Item::Rows(rows) => {
                let rows: Vec<Vec<&Control>> = rows
                    .iter()
                    .map(|r| r.iter().filter(|c| cx.visible(c)).collect::<Vec<_>>())
                    .filter(|r| !r.is_empty())
                    .collect();
                let offsets: Vec<f32> = match rows.len() {
                    1 => vec![1.0],
                    2 => vec![5.0, 5.0 + ROW_H + 8.0],
                    _ => vec![1.0, 1.0 + ROW_H, 1.0 + 2.0 * ROW_H],
                };
                for (row, dy) in rows.iter().zip(offsets) {
                    let mut x = rect.left();
                    for c in row {
                        let w = small_width(ui, c, c.show_label);
                        let h = if c.kind == ControlKind::CellAlignGrid {
                            CONTENT_H - 2.0
                        } else {
                            ROW_H
                        };
                        let r = Rect::from_min_size(pos2(x, rect.top() + dy), vec2(w, h));
                        self.paint_small(ui, r, c, c.show_label, cx);
                        if let Some(tip) = self.control_badge(c.id) {
                            self.mark_key_tip(r, false, tip);
                        }
                        x += w + 1.0;
                    }
                }
            }
            Item::Gallery(kind) => {
                let n = tiles.get(kind).copied().unwrap_or(3);
                // Greyed out while viewing, like the styles it applies.
                let enabled = cx.enabled(&match kind {
                    GalleryKind::Styles => AppCommand::ApplyStyle(String::new()),
                    GalleryKind::TableStyles => AppCommand::ApplyTableStyle(String::new()),
                });
                with_enabled(ui, rect, enabled, |ui| match kind {
                    GalleryKind::Styles => self.paint_style_gallery(ui, rect, n, cx),
                    GalleryKind::TableStyles => self.paint_table_gallery(ui, rect, n, cx),
                });
                if let Some(tip) = self.gallery_badge(*kind) {
                    self.mark_key_tip(rect, true, tip);
                }
            }
        }
    }

    /// Whether control `id`'s drop-down should open now ([`Self::open_popup`]); one opened
    /// from the keyboard starts with its first item highlighted.
    fn take_open_request(&mut self, ctx: &egui::Context, id: &str) -> bool {
        if self.open_popup.as_deref() == Some(id) {
            self.open_popup = None;
            if std::mem::take(&mut self.open_by_keyboard) {
                ui_kit::focus_menu_on_open(ctx, None);
            }
            true
        } else {
            false
        }
    }

    // -----------------------------------------------------------------------------------
    // Large buttons
    // -----------------------------------------------------------------------------------

    fn paint_large(&mut self, ui: &mut Ui, rect: Rect, control: &Control, cx: &mut RibbonCx) {
        let id = Id::new(control.id);
        let t = cx.tokens;
        match &control.kind {
            ControlKind::Button(cmd) | ControlKind::Toggle(cmd, _) => {
                let checked =
                    matches!(control.kind, ControlKind::Toggle(_, key) if cx.checked(key));
                let enabled = cx.enabled(cmd);
                let resp = if control.danger_icon() {
                    large_face_tinted(
                        ui,
                        cx,
                        rect,
                        id,
                        control.icon,
                        control.label,
                        checked,
                        enabled,
                        t.danger,
                    )
                } else {
                    large_face(
                        ui,
                        cx,
                        rect,
                        id,
                        control.icon,
                        control.label,
                        false,
                        checked,
                        enabled,
                    )
                };
                let resp = screen_tip(
                    resp,
                    control.label,
                    cx.shortcut(cmd).as_deref(),
                    control.tip,
                );
                if resp.clicked() {
                    cx.push(cmd.clone());
                }
            }
            ControlKind::Dropdown(menu) => {
                let enabled = cx.menu_enabled(menu);
                let resp = large_face(
                    ui,
                    cx,
                    rect,
                    id,
                    control.icon,
                    control.label,
                    true,
                    false,
                    enabled,
                );
                let resp = screen_tip(resp, control.label, None, control.tip);
                if self.take_open_request(ui.ctx(), control.id) && enabled {
                    Popup::open_id(ui.ctx(), Popup::default_response_id(&resp));
                }
                let menu = menu.clone();
                Popup::menu(&resp).show(|ui| self.show_menu(ui, &menu, cx));
            }
            ControlKind::Split {
                command,
                menu,
                state,
            } => {
                // Top: icon (main action). Bottom: label + ▾ (menu).
                let enabled = cx.enabled(command);
                let arrow_enabled = cx.menu_enabled(menu);
                let checked = state.is_some_and(|k| cx.checked(k));
                let split_y = rect.top() + 40.0;
                let top = Rect::from_min_max(rect.min, pos2(rect.right(), split_y));
                let bottom = Rect::from_min_max(pos2(rect.left(), split_y), rect.max);
                let main = ui.interact(
                    top,
                    id.with("main"),
                    if enabled {
                        Sense::click()
                    } else {
                        Sense::hover()
                    },
                );
                let arrow = ui.interact(
                    bottom,
                    id.with("arrow"),
                    if arrow_enabled {
                        Sense::click()
                    } else {
                        Sense::hover()
                    },
                );
                let any_hover = main.hovered() || arrow.hovered();
                if checked {
                    paint_state(ui, rect, &main, true, enabled, t);
                } else if any_hover {
                    ui.painter().rect_stroke(
                        rect,
                        4.0,
                        Stroke::new(1.0, t.checked_border),
                        StrokeKind::Inside,
                    );
                    paint_state(
                        ui,
                        if main.hovered() { top } else { bottom },
                        if main.hovered() { &main } else { &arrow },
                        false,
                        true,
                        t,
                    );
                }
                ui_kit::focus_ring_if(ui, &main, top.shrink(2.0), t);
                ui_kit::focus_ring_if(ui, &arrow, bottom.shrink(2.0), t);
                if let Some(icon) = control.icon {
                    cx.icons.paint(
                        ui,
                        Rect::from_center_size(
                            pos2(rect.center().x, rect.top() + 20.0),
                            vec2(32.0, 32.0),
                        ),
                        icon,
                        32.0,
                        ink(enabled, t),
                        t.accent,
                    );
                }
                paint_large_label(
                    ui,
                    bottom.translate(vec2(0.0, -2.0)),
                    control.label,
                    true,
                    ink(enabled || arrow_enabled, t),
                );
                a11y_button(&main, control.label, enabled);
                a11y_button(&arrow, &format!("{} options", control.label), arrow_enabled);
                let main = screen_tip(
                    main,
                    control.label,
                    cx.shortcut(command).as_deref(),
                    control.tip,
                );
                let arrow = screen_tip(arrow, control.label, None, control.tip);
                if main.clicked() {
                    cx.push(command.clone());
                }
                if self.take_open_request(ui.ctx(), control.id) && arrow_enabled {
                    Popup::open_id(ui.ctx(), Popup::default_response_id(&arrow));
                }
                let menu = menu.clone();
                Popup::menu(&arrow)
                    .anchor(rect)
                    .show(|ui| self.show_menu(ui, &menu, cx));
            }
            ControlKind::TableGrid(menu) => {
                let enabled = cx.control_enabled(control);
                let resp = large_face(
                    ui,
                    cx,
                    rect,
                    id,
                    control.icon,
                    control.label,
                    true,
                    false,
                    enabled,
                );
                let resp = screen_tip(resp, control.label, None, control.tip);
                if self.take_open_request(ui.ctx(), control.id) && enabled {
                    Popup::open_id(ui.ctx(), Popup::default_response_id(&resp));
                }
                let menu = menu.clone();
                Popup::menu(&resp).show(|ui| {
                    self.table_grid(ui, cx);
                    ui_kit::menu_separator(ui, cx.tokens);
                    self.show_menu(ui, &menu, cx);
                });
            }
            ControlKind::ColorSplit(target) => {
                self.paint_color_split(ui, rect, control, *target, true, cx)
            }
            ControlKind::BorderSplit { table } => {
                self.paint_border_split(ui, rect, control, *table, true, cx)
            }
            _ => self.paint_small(ui, rect, control, true, cx),
        }
    }

    // -----------------------------------------------------------------------------------
    // Small controls
    // -----------------------------------------------------------------------------------

    fn paint_small(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        control: &Control,
        show_label: bool,
        cx: &mut RibbonCx,
    ) {
        let id = Id::new(control.id);
        let t = cx.tokens;
        match &control.kind {
            ControlKind::Button(cmd) | ControlKind::Toggle(cmd, _) => {
                let checked =
                    matches!(control.kind, ControlKind::Toggle(_, key) if cx.checked(key));
                let enabled = cx.enabled(cmd);
                let resp = ui.interact(
                    rect,
                    id,
                    if enabled {
                        Sense::click()
                    } else {
                        Sense::hover()
                    },
                );
                paint_state(ui, rect, &resp, checked, enabled, t);
                small_face(ui, cx, rect, control, show_label, false, enabled);
                if checked || matches!(control.kind, ControlKind::Toggle(..)) {
                    a11y_toggle(&resp, control.label, enabled, checked, false);
                } else {
                    a11y_button(&resp, control.label, enabled);
                }
                let resp = screen_tip(
                    resp,
                    control.label,
                    cx.shortcut(cmd).as_deref(),
                    control.tip,
                );
                if resp.clicked() {
                    cx.push(cmd.clone());
                }
                if resp.double_clicked() && matches!(cmd, AppCommand::FormatPainter { .. }) {
                    // Double-click locks Format Painter on (the first click already toggled once).
                    cx.push(AppCommand::FormatPainter { sticky: true });
                }
            }
            ControlKind::Dropdown(menu) => {
                let enabled = cx.menu_enabled(menu);
                let resp = ui.interact(
                    rect,
                    id,
                    if enabled {
                        Sense::click()
                    } else {
                        Sense::hover()
                    },
                );
                paint_state(ui, rect, &resp, false, enabled, t);
                small_face(ui, cx, rect, control, show_label, true, enabled);
                a11y_button(&resp, control.label, enabled);
                let resp = screen_tip(resp, control.label, None, control.tip);
                if self.take_open_request(ui.ctx(), control.id) && enabled {
                    Popup::open_id(ui.ctx(), Popup::default_response_id(&resp));
                }
                let menu = menu.clone();
                Popup::menu(&resp).show(|ui| self.show_menu(ui, &menu, cx));
            }
            ControlKind::Split {
                command,
                menu,
                state,
            } => {
                let enabled = cx.enabled(command);
                let is_undo = *command == AppCommand::Undo;
                // Undo's arrow lists the history: usable when Undo is.
                let arrow_enabled = if is_undo {
                    enabled
                } else {
                    cx.menu_enabled(menu)
                };
                let checked = state.is_some_and(|k| cx.checked(k));
                let arrow_w = 13.0;
                let main_r =
                    Rect::from_min_max(rect.min, pos2(rect.right() - arrow_w, rect.bottom()));
                let arrow_r =
                    Rect::from_min_max(pos2(rect.right() - arrow_w, rect.top()), rect.max);
                let main = ui.interact(
                    main_r,
                    id.with("main"),
                    if enabled {
                        Sense::click()
                    } else {
                        Sense::hover()
                    },
                );
                let arrow = ui.interact(
                    arrow_r,
                    id.with("arrow"),
                    if arrow_enabled {
                        Sense::click()
                    } else {
                        Sense::hover()
                    },
                );
                if checked {
                    paint_state(ui, main_r, &main, true, enabled, t);
                }
                if main.hovered() || arrow.hovered() {
                    ui.painter().rect_stroke(
                        rect,
                        4.0,
                        Stroke::new(1.0, t.checked_border),
                        StrokeKind::Inside,
                    );
                    if !checked || arrow.hovered() {
                        paint_state(
                            ui,
                            if main.hovered() { main_r } else { arrow_r },
                            if main.hovered() { &main } else { &arrow },
                            false,
                            true,
                            t,
                        );
                    }
                }
                ui_kit::focus_ring_if(ui, &main, main_r.shrink(2.0), t);
                ui_kit::focus_ring_if(ui, &arrow, arrow_r.shrink(2.0), t);
                let mut face = control.clone();
                face.kind = ControlKind::Label;
                small_face(ui, cx, main_r, &face, show_label, false, enabled);
                chevron(
                    ui.painter(),
                    arrow_r.center(),
                    7.0,
                    Dir::Down,
                    ink(arrow_enabled, t),
                );
                if state.is_some() {
                    a11y_toggle(&main, control.label, enabled, checked, false);
                } else {
                    a11y_button(&main, control.label, enabled);
                }
                a11y_button(&arrow, &format!("{} options", control.label), arrow_enabled);
                let main = screen_tip(
                    main,
                    &self.dynamic_title(control, command, cx),
                    cx.shortcut(command).as_deref(),
                    control.tip,
                );
                let arrow = screen_tip(arrow, control.label, None, control.tip);
                if main.clicked() {
                    cx.push(command.clone());
                }
                if self.take_open_request(ui.ctx(), control.id) && arrow_enabled {
                    Popup::open_id(ui.ctx(), Popup::default_response_id(&arrow));
                }
                let menu = menu.clone();
                Popup::menu(&arrow).anchor(rect).show(|ui| {
                    if is_undo {
                        self.undo_history(ui, cx);
                    } else {
                        self.show_menu(ui, &menu, cx);
                    }
                });
            }
            ControlKind::ColorSplit(target) => {
                self.paint_color_split(ui, rect, control, *target, false, cx)
            }
            ControlKind::BorderSplit { table } => {
                self.paint_border_split(ui, rect, control, *table, false, cx)
            }
            ControlKind::FontName => {
                let enabled = cx.control_enabled(control);
                with_enabled(ui, rect, enabled, |ui| self.font_box(ui, rect, cx));
            }
            ControlKind::FontSize => {
                let enabled = cx.control_enabled(control);
                with_enabled(ui, rect, enabled, |ui| self.size_box(ui, rect, cx));
            }
            ControlKind::Check(cmd, key) => {
                let checked = cx.checked(*key);
                let enabled = cx.enabled(cmd);
                let resp = ui.interact(rect, id, Sense::click());
                if resp.hovered() {
                    ui.painter().rect_filled(rect, 4.0, t.hover);
                }
                ui_kit::focus_ring_if(ui, &resp, rect.shrink(2.0), t);
                let boxr = Rect::from_min_size(
                    pos2(rect.left() + 4.0, rect.center().y - 7.0),
                    vec2(14.0, 14.0),
                );
                ui_kit::check_glyph(ui.painter(), boxr, checked, enabled, t);
                ui.painter().text(
                    pos2(boxr.right() + 6.0, rect.center().y),
                    Align2::LEFT_CENTER,
                    control.label,
                    fonts::ui(LABEL_FONT),
                    ink(enabled, t),
                );
                a11y_toggle(&resp, control.label, enabled, checked, true);
                if screen_tip(
                    resp,
                    control.label,
                    cx.shortcut(cmd).as_deref(),
                    control.tip,
                )
                .clicked()
                    && enabled
                {
                    cx.push(cmd.clone());
                }
            }
            ControlKind::Spin(field) => {
                let enabled = cx.control_enabled(control);
                with_enabled(ui, rect, enabled, |ui| {
                    self.spin_box(ui, rect, control, *field, cx)
                });
            }
            ControlKind::Label => {
                ui.painter().text(
                    pos2(rect.left() + 2.0, rect.center().y),
                    Align2::LEFT_CENTER,
                    control.label,
                    fonts::semibold(LABEL_FONT),
                    t.text,
                );
            }
            ControlKind::TableGrid(_) => self.paint_large(ui, rect, control, cx),
            ControlKind::CellAlignGrid => {
                let enabled = cx.control_enabled(control);
                with_enabled(ui, rect, enabled, |ui| self.cell_align_grid(ui, rect, cx));
            }
            ControlKind::MarkupCombo => self.markup_combo(ui, rect, cx),
        }
    }

    fn dynamic_title(&self, control: &Control, command: &AppCommand, cx: &RibbonCx) -> String {
        match command {
            AppCommand::Undo => cx
                .state
                .undo_label
                .as_ref()
                .map_or_else(|| "Can't Undo".to_owned(), |l| format!("Undo {l}")),
            AppCommand::Redo => match (&cx.state.redo_label, &cx.state.repeat_label) {
                (Some(l), _) => format!("Redo {l}"),
                (None, Some(l)) => format!("Repeat {l}"),
                _ => "Can't Redo".to_owned(),
            },
            _ => control.label.to_owned(),
        }
    }

    fn undo_history(&mut self, ui: &mut Ui, cx: &mut RibbonCx) {
        ui.set_min_width(200.0);
        let history = cx.state.undo_history.clone();
        if history.is_empty() {
            ui_kit::menu_row(
                ui,
                cx.icons,
                cx.tokens,
                None,
                "Can't Undo",
                false,
                None,
                false,
            );
            return;
        }
        for (i, label) in history.iter().take(20).enumerate() {
            if ui_kit::menu_row(ui, cx.icons, cx.tokens, None, label, false, None, true).clicked() {
                cx.push(AppCommand::UndoMany(i + 1));
            }
        }
    }

    // -----------------------------------------------------------------------------------
    // Menus
    // -----------------------------------------------------------------------------------

    fn show_menu(&mut self, ui: &mut Ui, menu: &Menu, cx: &mut RibbonCx) {
        ui.set_min_width(200.0);
        let t = cx.tokens;
        let items = shown_menu_items(&menu.items, |item| menu_item_visible(item, cx));
        for item in items {
            match item {
                MenuItem::Command {
                    label,
                    icon,
                    command,
                    check,
                } => {
                    if !(cx.supports)(command) {
                        continue;
                    }
                    let checked = check.is_some_and(|k| cx.checked(k));
                    let shortcut = cx.shortcut(command);
                    let row = ui_kit::menu_row(
                        ui,
                        cx.icons,
                        t,
                        *icon,
                        label,
                        checked,
                        shortcut.as_deref(),
                        cx.enabled(command),
                    );
                    if row.clicked() {
                        cx.push(command.clone());
                    }
                }
                MenuItem::Toggle {
                    on_label,
                    off_label,
                    command,
                    state,
                } => {
                    if !(cx.supports)(command) {
                        continue;
                    }
                    let on = match state {
                        ToggleLabelState::SpaceBefore => cx.state.paragraph.space_before > 0.0,
                        ToggleLabelState::SpaceAfter => cx.state.paragraph.space_after > 0.0,
                    };
                    let icon = if matches!(state, ToggleLabelState::SpaceBefore) {
                        "spacing_before"
                    } else {
                        "spacing_after"
                    };
                    let row = ui_kit::menu_row(
                        ui,
                        cx.icons,
                        t,
                        Some(icon),
                        if on { on_label } else { off_label },
                        false,
                        None,
                        cx.enabled(command),
                    );
                    if row.clicked() {
                        cx.push(command.clone());
                    }
                }
                MenuItem::Rich {
                    label,
                    detail,
                    icon,
                    command,
                    check,
                } => {
                    if !(cx.supports)(command) {
                        continue;
                    }
                    let checked = check.is_some_and(|k| cx.checked(k));
                    let h = if detail.contains('\n') {
                        50.0
                    } else if detail.is_empty() {
                        34.0
                    } else {
                        40.0
                    };
                    if rich_row(ui, cx.icons, t, *icon, label, detail, checked, h).clicked() {
                        cx.push(command.clone());
                    }
                }
                MenuItem::Header(text) => {
                    ui_kit::menu_header(ui, t, text);
                }
                MenuItem::Separator => ui_kit::menu_separator(ui, t),
                MenuItem::Submenu { label, menu, .. } => {
                    let mut cmds = Vec::new();
                    model_collect(menu, &mut cmds);
                    if !cmds.iter().any(|c| (cx.supports)(c)) {
                        continue;
                    }
                    ui.menu_button(*label, |ui| self.show_menu(ui, menu, cx));
                }
                MenuItem::IconRow(row) => {
                    ui.horizontal(|ui| {
                        ui.add_space(6.0);
                        for (label, icon, command) in row {
                            if !(cx.supports)(command) {
                                continue;
                            }
                            let (r, _) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::hover());
                            let resp = ui_kit::icon_button(
                                ui,
                                cx.icons,
                                t,
                                Id::new(("paste-option", *label)),
                                r,
                                icon,
                                24.0,
                                label,
                                false,
                                true,
                            );
                            if resp.on_hover_text(*label).clicked() {
                                cx.push(command.clone());
                                ui.close();
                            }
                        }
                    });
                }
                MenuItem::Tiles(tiles) => {
                    self.tiles(ui, tiles, cx);
                }
                MenuItem::SymbolGrid => {
                    self.symbol_grid(ui, cx);
                }
                MenuItem::ColorPicker(target) => {
                    if (cx.supports)(&target.sample_command()) {
                        self.color_menu(ui, *target, cx);
                    }
                }
            }
        }
    }

    fn tiles(&mut self, ui: &mut Ui, tiles: &[model::Tile], cx: &mut RibbonCx) {
        let t = cx.tokens;
        let multi = tiles.iter().any(|tile| tile.lines.len() > 1);
        let (w, h) = if multi { (78.0, 78.0) } else { (52.0, 52.0) };
        let per_row = 4;
        let visible: Vec<&model::Tile> = tiles
            .iter()
            .filter(|tile| (cx.supports)(&tile.command))
            .collect();
        for chunk in visible.chunks(per_row) {
            ui.horizontal(|ui| {
                ui.add_space(4.0);
                ui.spacing_mut().item_spacing.x = 4.0;
                for tile in chunk {
                    let (r, resp) = ui.allocate_exact_size(vec2(w, h), Sense::click());
                    ui_kit::menu_item(ui, &resp);
                    if resp.has_focus() {
                        ui_kit::mark_focus_shown(ui.ctx(), resp.id);
                    }
                    let lit = resp.hovered() || resp.has_focus();
                    let fill = if lit { t.hover } else { t.field };
                    ui.painter().rect_filled(r, 3.0, fill);
                    ui.painter().rect_stroke(
                        r,
                        3.0,
                        Stroke::new(1.0, if lit { t.accent } else { t.field_border }),
                        StrokeKind::Inside,
                    );
                    if tile.lines.len() == 1 {
                        let size = if tile.lines[0].chars().count() > 1 {
                            13.0
                        } else {
                            22.0
                        };
                        ui.painter().text(
                            r.center(),
                            Align2::CENTER_CENTER,
                            &tile.lines[0],
                            fonts::ui(size),
                            t.text,
                        );
                    } else {
                        for (i, line) in tile.lines.iter().enumerate() {
                            let y = r.top() + 14.0 + i as f32 * 22.0;
                            ui.painter().text(
                                pos2(r.left() + 8.0, y),
                                Align2::LEFT_CENTER,
                                line,
                                fonts::ui(11.0),
                                t.text,
                            );
                            let tw = text_width(ui, line.trim_start(), fonts::ui(11.0));
                            let lead = text_width(
                                ui,
                                &line[..line.len() - line.trim_start().len()],
                                fonts::ui(11.0),
                            );
                            let x0 = r.left() + 8.0 + lead + tw + 4.0;
                            if x0 < r.right() - 8.0
                                && !line.trim().is_empty()
                                && line.trim() != "None"
                            {
                                ui.painter().hline(
                                    x0..=(r.right() - 8.0),
                                    y,
                                    Stroke::new(1.0, t.muted),
                                );
                            }
                        }
                    }
                    a11y_button(&resp, tile.label, true);
                    if resp.on_hover_text(tile.label).clicked() {
                        cx.push(tile.command.clone());
                        ui.close();
                    }
                }
            });
            ui.add_space(4.0);
        }
    }

    fn symbol_grid(&mut self, ui: &mut Ui, cx: &mut RibbonCx) {
        let t = cx.tokens;
        let mut symbols: Vec<char> = cx.settings.recent_symbols.clone();
        for c in DEFAULT_SYMBOLS {
            if symbols.len() >= 20 {
                break;
            }
            if !symbols.contains(&c) {
                symbols.push(c);
            }
        }
        for row in symbols.chunks(5) {
            ui.horizontal(|ui| {
                ui.add_space(4.0);
                ui.spacing_mut().item_spacing.x = 2.0;
                for &c in row {
                    let (r, resp) = ui.allocate_exact_size(vec2(34.0, 30.0), Sense::click());
                    ui_kit::menu_item(ui, &resp);
                    if resp.has_focus() {
                        ui_kit::mark_focus_shown(ui.ctx(), resp.id);
                    }
                    if resp.hovered() || resp.has_focus() {
                        ui.painter().rect_filled(r, 3.0, t.hover);
                        ui.painter().rect_stroke(
                            r,
                            3.0,
                            Stroke::new(1.0, t.accent),
                            StrokeKind::Inside,
                        );
                    }
                    ui.painter().text(
                        r.center(),
                        Align2::CENTER_CENTER,
                        c.to_string(),
                        fonts::ui(17.0),
                        t.text,
                    );
                    let name = format!("U+{:04X}", u32::from(c));
                    a11y_button(&resp, &name, true);
                    if resp.on_hover_text(name).clicked() {
                        cx.push(AppCommand::InsertSymbol(c));
                        ui.close();
                    }
                }
            });
        }
    }

    // -----------------------------------------------------------------------------------
    // Font boxes
    // -----------------------------------------------------------------------------------

    fn font_box(&mut self, ui: &mut Ui, rect: Rect, cx: &mut RibbonCx) {
        let t = cx.tokens;
        let edit_id = Id::new("ribbon.font.name.edit");
        let popup_id = Id::new("ribbon.font.name.popup");
        let rect = rect.shrink2(vec2(1.0, 0.5));
        let focused = ui.memory(|m| m.has_focus(edit_id));
        if !focused {
            self.font_buf = cx.state.font_name.clone().unwrap_or_default();
        }
        let arrow_r = Rect::from_min_max(pos2(rect.right() - 16.0, rect.top()), rect.max);
        // The arrow is part of the box (one Tab stop, as in Word).
        let arrow = ui.interact(arrow_r, Id::new("ribbon.font.name.arrow"), Sense::CLICK);
        ui_kit::field_frame(ui, rect, focused, arrow.hovered(), t);
        chevron(ui.painter(), arrow_r.center(), 7.0, Dir::Down, t.text);
        let before = self.font_buf.clone();
        let edit = egui::TextEdit::singleline(&mut self.font_buf)
            .id(edit_id)
            .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(6, 3)))
            .font(fonts::ui(12.5))
            .desired_width(rect.width() - 20.0);
        let resp = ui.put(
            Rect::from_min_max(rect.min, pos2(arrow_r.left(), rect.bottom())),
            edit,
        );
        let resp = screen_tip(
            resp,
            "Font",
            Some("Ctrl+Shift+F"),
            "Pick a new font for your text.",
        );
        if self.focus_request == Some(FocusTarget::FontName) {
            resp.request_focus();
            select_all(ui.ctx(), edit_id, &self.font_buf);
            self.focus_request = None;
        } else if resp.gained_focus() {
            // Tabbed or clicked into: the name is selected, so typing replaces it (Word).
            select_all(ui.ctx(), edit_id, &self.font_buf);
        }
        if resp.changed() && self.font_buf != before {
            Popup::open_id(ui.ctx(), popup_id);
        }
        if arrow.clicked() {
            Popup::toggle_id(ui.ctx(), popup_id);
        }
        if self.take_open_request(ui.ctx(), "home.font.name") {
            Popup::open_id(ui.ctx(), popup_id);
        }
        let submitted = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        // Tab (or Shift+Tab) out of the box applies a typed name too, and the list closes
        // before it is drawn, so the keyboard moves on to Font Size (Word).
        let tabbed = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Tab));
        if submitted || tabbed {
            let name = self.font_buf.trim().to_owned();
            let shown = cx.state.font_name.clone().unwrap_or_default();
            if !name.is_empty() && (submitted || name != shown) {
                cx.push(AppCommand::SetFont(theme_font_alias(&name)));
            }
            Popup::close_id(ui.ctx(), popup_id);
        }
        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            Popup::close_id(ui.ctx(), popup_id);
        }
        let filter = if focused && self.font_buf != cx.state.font_name.clone().unwrap_or_default() {
            self.font_buf.clone()
        } else {
            String::new()
        };
        Popup::new(popup_id, ui.ctx().clone(), rect, ui.layer_id())
            .open_memory(None)
            .kind(egui::PopupKind::Menu)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .width(260.0)
            .show(|ui| {
                ui.set_min_width(260.0);
                egui::ScrollArea::vertical()
                    .max_height(380.0)
                    .show(ui, |ui| {
                        let lower = filter.to_lowercase();
                        let matches = |name: &str| {
                            lower.is_empty()
                                || name.to_lowercase().starts_with(&lower)
                                || name.to_lowercase().contains(&lower)
                        };
                        let current = cx.state.font_name.clone().unwrap_or_default();
                        let mut chosen = None;
                        ui_kit::menu_header(ui, t, "Theme Fonts");
                        for (label, value) in [
                            ("Aptos Display (Headings)", "+Headings"),
                            ("Aptos (Body)", "+Body"),
                        ] {
                            if matches(label)
                                && ui_kit::menu_row(
                                    ui,
                                    cx.icons,
                                    t,
                                    None,
                                    label,
                                    current == label,
                                    None,
                                    true,
                                )
                                .clicked()
                            {
                                chosen = Some(value.to_owned());
                            }
                        }
                        let recent: Vec<&String> = cx
                            .settings
                            .recent_fonts
                            .iter()
                            .filter(|f| matches(f))
                            .collect();
                        if !recent.is_empty() {
                            ui_kit::menu_header(ui, t, "Recently Used Fonts");
                            for f in recent {
                                if ui_kit::menu_row(
                                    ui,
                                    cx.icons,
                                    t,
                                    None,
                                    f,
                                    *f == current,
                                    None,
                                    true,
                                )
                                .clicked()
                                {
                                    chosen = Some(f.clone());
                                }
                            }
                        }
                        ui_kit::menu_header(ui, t, "All Fonts");
                        if cx.font_families.is_empty() {
                            ui_kit::menu_row(
                                ui,
                                cx.icons,
                                t,
                                None,
                                if cx.fonts_loading {
                                    "Loading fonts..."
                                } else {
                                    "No fonts found"
                                },
                                false,
                                None,
                                false,
                            );
                        }
                        for f in cx.font_families.iter().filter(|f| matches(f)).take(400) {
                            if ui_kit::menu_row(ui, cx.icons, t, None, f, *f == current, None, true)
                                .clicked()
                            {
                                chosen = Some(f.clone());
                            }
                        }
                        if let Some(name) = chosen {
                            cx.push(AppCommand::SetFont(name));
                            ui.memory_mut(|m| m.surrender_focus(edit_id));
                            ui.close();
                        }
                    });
            });
    }

    fn size_box(&mut self, ui: &mut Ui, rect: Rect, cx: &mut RibbonCx) {
        let t = cx.tokens;
        let edit_id = Id::new("ribbon.font.size.edit");
        let popup_id = Id::new("ribbon.font.size.popup");
        let rect = rect.shrink2(vec2(1.0, 0.5));
        let focused = ui.memory(|m| m.has_focus(edit_id));
        if !focused {
            self.size_buf = cx.state.font_size.map(format_size).unwrap_or_default();
        }
        let arrow_r = Rect::from_min_max(pos2(rect.right() - 14.0, rect.top()), rect.max);
        // The arrow is part of the box (one Tab stop, as in Word).
        let arrow = ui.interact(arrow_r, Id::new("ribbon.font.size.arrow"), Sense::CLICK);
        ui_kit::field_frame(ui, rect, focused, arrow.hovered(), t);
        chevron(ui.painter(), arrow_r.center(), 7.0, Dir::Down, t.text);
        let edit = egui::TextEdit::singleline(&mut self.size_buf)
            .id(edit_id)
            .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(5, 3)))
            .font(fonts::ui(12.5))
            .desired_width(rect.width() - 16.0);
        let resp = ui.put(
            Rect::from_min_max(rect.min, pos2(arrow_r.left(), rect.bottom())),
            edit,
        );
        let resp = screen_tip(
            resp,
            "Font Size",
            Some("Ctrl+Shift+P"),
            "Change the size of your text.",
        );
        if self.focus_request == Some(FocusTarget::FontSize) {
            resp.request_focus();
            select_all(ui.ctx(), edit_id, &self.size_buf);
            self.focus_request = None;
        } else if resp.gained_focus() {
            select_all(ui.ctx(), edit_id, &self.size_buf);
        }
        if arrow.clicked() {
            Popup::toggle_id(ui.ctx(), popup_id);
        }
        let submitted = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        // Tab out of the box applies a typed size as well (Word), and closes the list.
        let tabbed = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Tab));
        if submitted || tabbed {
            let shown = cx.state.font_size.map(format_size).unwrap_or_default();
            if let Some(size) = parse_font_size(&self.size_buf)
                && (submitted || self.size_buf.trim() != shown)
            {
                cx.push(AppCommand::SetFontSize(size));
            }
            Popup::close_id(ui.ctx(), popup_id);
        }
        Popup::new(popup_id, ui.ctx().clone(), rect, ui.layer_id())
            .open_memory(None)
            .kind(egui::PopupKind::Menu)
            .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
            .show(|ui| {
                ui.set_min_width(64.0);
                egui::ScrollArea::vertical()
                    .max_height(380.0)
                    .show(ui, |ui| {
                        for size in FONT_SIZES {
                            let label = format_size(size);
                            let current =
                                cx.state.font_size.is_some_and(|s| (s - size).abs() < 0.01);
                            if ui_kit::menu_row(ui, cx.icons, t, None, &label, current, None, true)
                                .clicked()
                            {
                                cx.push(AppCommand::SetFontSize(size));
                                ui.memory_mut(|m| m.surrender_focus(edit_id));
                                ui.close();
                            }
                        }
                    });
            });
    }

    // -----------------------------------------------------------------------------------
    // Colour pickers
    // -----------------------------------------------------------------------------------

    fn quick_color(&self, target: ColorTarget, cx: &RibbonCx) -> Option<Color32> {
        match target {
            ColorTarget::FontColor => Some(ui_kit::rgb(cx.settings.last_font_color)),
            ColorTarget::Highlight => colors::highlight_from_name(&cx.settings.last_highlight)
                .rgb()
                .map(ui_kit::rgb),
            ColorTarget::Shading | ColorTarget::TableShading => {
                cx.settings.last_shading.map(ui_kit::rgb)
            }
            ColorTarget::UnderlineColor => None,
        }
    }

    fn quick_command(&self, target: ColorTarget, cx: &RibbonCx) -> AppCommand {
        let s = cx.settings;
        quick_color_command(target, s.last_font_color, &s.last_highlight, s.last_shading)
    }

    fn paint_color_split(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        control: &Control,
        target: ColorTarget,
        large: bool,
        cx: &mut RibbonCx,
    ) {
        let t = cx.tokens;
        let id = Id::new(control.id);
        let (main_r, arrow_r) = if large {
            let y = rect.top() + 40.0;
            (
                Rect::from_min_max(rect.min, pos2(rect.right(), y)),
                Rect::from_min_max(pos2(rect.left(), y), rect.max),
            )
        } else {
            (
                Rect::from_min_max(rect.min, pos2(rect.right() - 13.0, rect.bottom())),
                Rect::from_min_max(pos2(rect.right() - 13.0, rect.top()), rect.max),
            )
        };
        let quick = self.quick_command(target, cx);
        let enabled = cx.enabled(&quick);
        let sense = if enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let main = ui.interact(main_r, id.with("main"), sense);
        // The colour menu applies the same kind of command: usable when the button is.
        let arrow = ui.interact(arrow_r, id.with("arrow"), sense);
        if main.hovered() || arrow.hovered() {
            ui.painter().rect_stroke(
                rect,
                4.0,
                Stroke::new(1.0, t.checked_border),
                StrokeKind::Inside,
            );
            paint_state(
                ui,
                if main.hovered() { main_r } else { arrow_r },
                if main.hovered() { &main } else { &arrow },
                false,
                true,
                t,
            );
        }
        ui_kit::focus_ring_if(ui, &main, main_r.shrink(2.0), t);
        ui_kit::focus_ring_if(ui, &arrow, arrow_r.shrink(2.0), t);
        let icon = control.icon.unwrap_or("text_color");
        let bar_color = self.quick_color(target, cx);
        if large {
            let icon_r =
                Rect::from_center_size(pos2(rect.center().x, rect.top() + 18.0), vec2(28.0, 28.0));
            cx.icons
                .paint(ui, icon_r, icon, 28.0, ink(enabled, t), t.accent);
            let bar =
                Rect::from_center_size(pos2(rect.center().x, rect.top() + 35.0), vec2(22.0, 4.0));
            paint_color_bar(ui, bar, bar_color, t);
            paint_large_label(
                ui,
                arrow_r.translate(vec2(0.0, -2.0)),
                control.label,
                true,
                ink(enabled, t),
            );
        } else {
            let icon_r = Rect::from_center_size(main_r.center() - vec2(0.0, 2.0), vec2(16.0, 16.0));
            cx.icons
                .paint(ui, icon_r, icon, 16.0, ink(enabled, t), t.accent);
            let bar = if icon == "text_color" {
                // Fill the swatch box built into the Fluent glyph.
                Rect::from_min_max(icon_r.min + vec2(3.6, 10.8), icon_r.min + vec2(12.4, 13.2))
            } else {
                Rect::from_center_size(
                    pos2(main_r.center().x, main_r.bottom() - 3.0),
                    vec2(14.0, 3.0),
                )
            };
            paint_color_bar(ui, bar, bar_color, t);
            chevron(
                ui.painter(),
                arrow_r.center(),
                7.0,
                Dir::Down,
                ink(enabled, t),
            );
        }
        a11y_button(&main, control.label, enabled);
        a11y_button(&arrow, &format!("{} options", control.label), enabled);
        let main = screen_tip(main, control.label, None, control.tip);
        let arrow = screen_tip(arrow, control.label, None, control.tip);
        if main.clicked() {
            cx.push(quick);
        }
        if self.take_open_request(ui.ctx(), control.id) && enabled {
            Popup::open_id(ui.ctx(), Popup::default_response_id(&arrow));
        }
        Popup::menu(&arrow)
            .anchor(rect)
            .show(|ui| self.color_menu(ui, target, cx));
    }

    fn color_menu(&mut self, ui: &mut Ui, target: ColorTarget, cx: &mut RibbonCx) {
        let t = cx.tokens;
        ui.set_min_width(236.0);
        let command = |choice: ColorChoice| color_command(target, choice);
        if target == ColorTarget::Highlight {
            ui.add_space(4.0);
            for (r, row) in colors::highlight_grid().iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.add_space(8.0);
                    ui.spacing_mut().item_spacing.x = 4.0;
                    for (c, h) in row.iter().enumerate() {
                        let (rect, _) = ui.allocate_exact_size(vec2(36.0, 22.0), Sense::hover());
                        let color = h.rgb().map(ui_kit::rgb).unwrap_or(Color32::WHITE);
                        if ui_kit::swatch(ui, t, Id::new(("hl", r, c)), rect, color, h.label())
                            .clicked()
                        {
                            cx.push(AppCommand::Highlight(*h));
                            ui.close();
                        }
                    }
                });
                ui.add_space(2.0);
            }
            ui.add_space(4.0);
            if ui_kit::menu_row(
                ui,
                cx.icons,
                t,
                Some("dismiss"),
                "No Color",
                false,
                None,
                true,
            )
            .clicked()
            {
                cx.push(AppCommand::Highlight(Highlight::None));
            }
            return;
        }
        let first = match target {
            ColorTarget::FontColor | ColorTarget::UnderlineColor => {
                ("Automatic", ColorChoice::Automatic, Color32::BLACK)
            }
            _ => ("No Color", ColorChoice::NoColor, Color32::TRANSPARENT),
        };
        let row = ui_kit::menu_row(ui, cx.icons, t, None, first.0, false, None, true);
        let sw = Rect::from_center_size(
            pos2(row.rect.left() + 16.0, row.rect.center().y),
            vec2(14.0, 14.0),
        );
        ui.painter().rect_filled(sw, 0.0, first.2);
        ui.painter()
            .rect_stroke(sw, 0.0, Stroke::new(1.0, t.muted), StrokeKind::Inside);
        if row.clicked() {
            cx.push(command(first.1));
        }
        ui_kit::menu_header(ui, t, "Theme Colors");
        let cell = 16.0;
        let gap = 5.0;
        let grid_w = 10.0 * cell + 9.0 * gap;
        let (grid_rect, _) =
            ui.allocate_exact_size(vec2(grid_w + 16.0, cell * 6.0 + 6.0 + 6.0), Sense::hover());
        let x0 = grid_rect.left() + 8.0;
        let y0 = grid_rect.top() + 3.0;
        for (ci, column) in colors::THEME_GRID.iter().enumerate() {
            let x = x0 + ci as f32 * (cell + gap);
            let base = Rect::from_min_size(pos2(x, y0), vec2(cell, cell));
            if ui_kit::swatch(
                ui,
                t,
                Id::new(("theme-color", ci, 0)),
                base,
                ui_kit::rgb(column.base.rgb),
                &column.tooltip(&column.base),
            )
            .clicked()
            {
                cx.push(command(column.base.choice()));
                ui.close();
            }
            for (vi, v) in column.variants.iter().enumerate() {
                let r = Rect::from_min_size(
                    pos2(x, y0 + cell + 6.0 + vi as f32 * cell),
                    vec2(cell, cell),
                );
                if ui_kit::swatch(
                    ui,
                    t,
                    Id::new(("theme-color", ci, vi + 1)),
                    r,
                    ui_kit::rgb(v.rgb),
                    &column.tooltip(v),
                )
                .clicked()
                {
                    cx.push(command(v.choice()));
                    ui.close();
                }
            }
        }
        ui_kit::menu_header(ui, t, "Standard Colors");
        let (std_rect, _) = ui.allocate_exact_size(vec2(grid_w + 16.0, cell + 8.0), Sense::hover());
        for (i, (rgb, name)) in colors::STANDARD_COLORS.iter().enumerate() {
            let r = Rect::from_min_size(
                pos2(
                    std_rect.left() + 8.0 + i as f32 * (cell + gap),
                    std_rect.top() + 4.0,
                ),
                vec2(cell, cell),
            );
            if ui_kit::swatch(ui, t, Id::new(("std-color", i)), r, ui_kit::rgb(*rgb), name)
                .clicked()
            {
                cx.push(command(ColorChoice::Rgb(*rgb)));
                ui.close();
            }
        }
        ui_kit::menu_separator(ui, t);
        if ui_kit::menu_row(
            ui,
            cx.icons,
            t,
            Some("color_background"),
            "More Colors...",
            false,
            None,
            true,
        )
        .clicked()
        {
            let current = self.quick_color(target, cx).unwrap_or(Color32::BLACK);
            self.more_colors = Some((target, current));
        }
    }

    /// Whether the ribbon's own More Colors dialog is open (keyboard shortcuts pause and
    /// the collapsed-ribbon overlay stays open while it is).
    pub fn modal_open(&self) -> bool {
        self.more_colors.is_some()
    }

    /// Paint the ribbon's dialogs (More Colors). The shell calls this every frame, after
    /// the ribbon, so a dialog opened from the collapsed-ribbon overlay survives the
    /// overlay closing.
    pub fn show_dialogs(&mut self, ctx: &egui::Context, cx: &mut RibbonCx) {
        self.show_more_colors(ctx, cx);
    }

    fn show_more_colors(&mut self, ctx: &egui::Context, cx: &mut RibbonCx) {
        let Some((target, mut color)) = self.more_colors else {
            return;
        };
        let t = cx.tokens;
        let mut close = false;
        let mut apply = None;
        let modal = egui::Modal::new(Id::new("ribbon.more-colors")).show(ctx, |ui| {
            ui.set_width(300.0);
            ui.label(egui::RichText::new("Colors").font(fonts::semibold(15.0)));
            ui.add_space(8.0);
            egui::widgets::color_picker::color_picker_color32(
                ui,
                &mut color,
                egui::widgets::color_picker::Alpha::Opaque,
            );
            ui.add_space(6.0);
            ui.label(format!(
                "Hex: #{:02X}{:02X}{:02X}",
                color.r(),
                color.g(),
                color.b()
            ));
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui_kit::primary_button(ui, t, "OK", 80.0).clicked() {
                    apply = Some(color);
                    close = true;
                }
                if ui_kit::secondary_button(ui, t, "Cancel", 80.0).clicked() {
                    close = true;
                }
            });
        });
        if modal.should_close() {
            close = true;
        }
        if let Some(c) = apply {
            let rgb = (u32::from(c.r()) << 16) | (u32::from(c.g()) << 8) | u32::from(c.b());
            cx.push(match target {
                // The highlighter has a fixed palette; More Colors is not offered for it.
                ColorTarget::Highlight => AppCommand::Highlight(Highlight::Yellow),
                _ => color_command(target, ColorChoice::Rgb(rgb)),
            });
        }
        self.more_colors = if close { None } else { Some((target, color)) };
    }

    // -----------------------------------------------------------------------------------
    // Borders
    // -----------------------------------------------------------------------------------

    fn paint_border_split(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        control: &Control,
        table: bool,
        large: bool,
        cx: &mut RibbonCx,
    ) {
        let t = cx.tokens;
        let id = Id::new(control.id);
        let last = if table {
            self.last_table_border
        } else {
            self.last_border
        };
        let make = move |b: BorderChoice| {
            if table {
                AppCommand::TableBorders(b)
            } else {
                AppCommand::Borders(b)
            }
        };
        let (main_r, arrow_r) = if large {
            let y = rect.top() + 40.0;
            (
                Rect::from_min_max(rect.min, pos2(rect.right(), y)),
                Rect::from_min_max(pos2(rect.left(), y), rect.max),
            )
        } else {
            (
                Rect::from_min_max(rect.min, pos2(rect.right() - 13.0, rect.bottom())),
                Rect::from_min_max(pos2(rect.right() - 13.0, rect.top()), rect.max),
            )
        };
        let enabled = cx.enabled(&make(last));
        let sense = if enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let main = ui.interact(main_r, id.with("main"), sense);
        let arrow = ui.interact(arrow_r, id.with("arrow"), sense);
        if main.hovered() || arrow.hovered() {
            ui.painter().rect_stroke(
                rect,
                4.0,
                Stroke::new(1.0, t.checked_border),
                StrokeKind::Inside,
            );
            paint_state(
                ui,
                if main.hovered() { main_r } else { arrow_r },
                if main.hovered() { &main } else { &arrow },
                false,
                true,
                t,
            );
        }
        ui_kit::focus_ring_if(ui, &main, main_r.shrink(2.0), t);
        ui_kit::focus_ring_if(ui, &arrow, arrow_r.shrink(2.0), t);
        if large {
            cx.icons.paint(
                ui,
                Rect::from_center_size(pos2(rect.center().x, rect.top() + 20.0), vec2(32.0, 32.0)),
                "border_bottom",
                32.0,
                ink(enabled, t),
                t.accent,
            );
            paint_large_label(
                ui,
                arrow_r.translate(vec2(0.0, -2.0)),
                control.label,
                true,
                ink(enabled, t),
            );
        } else {
            paint_border_glyph(
                ui.painter(),
                Rect::from_center_size(main_r.center(), vec2(14.0, 14.0)),
                last,
                ink(enabled, t),
            );
            chevron(
                ui.painter(),
                arrow_r.center(),
                7.0,
                Dir::Down,
                ink(enabled, t),
            );
        }
        let label = BorderChoice::MENU
            .iter()
            .find(|(b, _)| *b == last)
            .map_or("Borders", |(_, l)| l);
        a11y_button(&main, label, enabled);
        a11y_button(&arrow, "Borders options", enabled);
        let main = screen_tip(main, label, None, control.tip);
        let arrow = screen_tip(arrow, "Borders", None, control.tip);
        if main.clicked() {
            cx.push(make(last));
        }
        if self.take_open_request(ui.ctx(), control.id) && enabled {
            Popup::open_id(ui.ctx(), Popup::default_response_id(&arrow));
        }
        Popup::menu(&arrow).anchor(rect).show(|ui| {
            ui.set_min_width(230.0);
            // Word's groups: sides, none/all/outside/inside, diagonals, horizontal line;
            // choices this build can't apply are hidden.
            let rows = separated(
                BorderChoice::MENU
                    .iter()
                    .enumerate()
                    .flat_map(|(i, entry)| {
                        let sep = (i == 4 || i == 10 || i == 12).then_some(None);
                        sep.into_iter().chain(std::iter::once(Some(entry)))
                    }),
                Option::is_none,
                |e| e.is_some_and(|(b, _)| (cx.supports)(&make(*b))),
            );
            for entry in rows {
                let Some((b, label)) = entry else {
                    ui_kit::menu_separator(ui, t);
                    continue;
                };
                let row = ui_kit::menu_row(ui, cx.icons, t, None, label, false, None, true);
                paint_border_glyph(
                    ui.painter(),
                    Rect::from_center_size(
                        pos2(row.rect.left() + 16.0, row.rect.center().y),
                        vec2(14.0, 14.0),
                    ),
                    *b,
                    t.text,
                );
                if row.clicked() {
                    if table {
                        self.last_table_border = *b;
                    } else {
                        self.last_border = *b;
                    }
                    cx.push(make(*b));
                }
            }
            let gridlines = (cx.supports)(&AppCommand::ToggleTableGridlines);
            let dialog = (cx.supports)(&AppCommand::BordersAndShading);
            if gridlines || dialog {
                ui_kit::menu_separator(ui, t);
            }
            if gridlines
                && ui_kit::menu_row(
                    ui,
                    cx.icons,
                    t,
                    Some("gridlines"),
                    "View Gridlines",
                    cx.view.show_table_gridlines,
                    None,
                    true,
                )
                .clicked()
            {
                cx.push(AppCommand::ToggleTableGridlines);
            }
            if dialog
                && ui_kit::menu_row(
                    ui,
                    cx.icons,
                    t,
                    None,
                    "Borders and Shading...",
                    false,
                    None,
                    true,
                )
                .clicked()
            {
                cx.push(AppCommand::BordersAndShading);
            }
        });
    }

    // -----------------------------------------------------------------------------------
    // Galleries
    // -----------------------------------------------------------------------------------

    fn paint_style_gallery(&mut self, ui: &mut Ui, rect: Rect, tiles: usize, cx: &mut RibbonCx) {
        let t = cx.tokens;
        let styles: Vec<StyleInfo> = cx.state.styles.clone();
        if styles.is_empty() {
            return;
        }
        let tiles = tiles.max(1);
        let rows = styles.len().div_ceil(tiles);
        self.style_first = self.style_first.min(rows.saturating_sub(1) * tiles);
        let frame = Rect::from_min_size(
            rect.min + vec2(0.0, 1.0),
            vec2(
                tiles as f32 * STYLE_TILE.0 + GALLERY_SCROLL_W + 2.0,
                STYLE_TILE.1 + 2.0,
            ),
        );
        ui.painter().rect_filled(frame, 4.0, t.field);
        ui.painter().rect_stroke(
            frame,
            4.0,
            Stroke::new(1.0, t.field_border),
            StrokeKind::Inside,
        );
        for (i, style) in styles.iter().skip(self.style_first).take(tiles).enumerate() {
            let r = Rect::from_min_size(
                frame.min + vec2(1.0 + i as f32 * STYLE_TILE.0, 1.0),
                vec2(STYLE_TILE.0, STYLE_TILE.1),
            );
            let resp = self.style_tile(ui, r, style, "gallery", cx);
            if resp.clicked() {
                cx.push(AppCommand::ApplyStyle(style.id.clone()));
            }
            // Word's right-click menu on a gallery style.
            let update = AppCommand::UpdateStyleToMatch(style.id.clone());
            if (cx.supports)(&update) {
                resp.context_menu(|ui| {
                    // The arrows, Tab and Enter work in it as in every menu.
                    let item = |ui: &mut Ui, label: String| {
                        let r = ui.button(label);
                        ui_kit::menu_item(ui, &r);
                        r.clicked()
                    };
                    if item(ui, format!("Update {} to Match Selection", style.name)) {
                        cx.push(update.clone());
                        ui.close();
                    }
                    if item(ui, "Apply".to_owned()) {
                        cx.push(AppCommand::ApplyStyle(style.id.clone()));
                        ui.close();
                    }
                });
            }
        }
        // Scroll column: up, down, more.
        let col = Rect::from_min_max(
            pos2(frame.right() - GALLERY_SCROLL_W - 1.0, frame.top() + 1.0),
            pos2(frame.right() - 1.0, frame.bottom() - 1.0),
        );
        ui.painter()
            .vline(col.left(), col.y_range(), Stroke::new(1.0, t.field_border));
        let h = col.height() / 3.0;
        let parts = [
            (Dir::Up, "Row Up"),
            (Dir::Down, "Row Down"),
            (Dir::Down, "More"),
        ];
        for (i, (dir, label)) in parts.iter().enumerate() {
            let r = Rect::from_min_size(
                pos2(col.left(), col.top() + i as f32 * h),
                vec2(col.width(), h),
            );
            let enabled = match i {
                0 => self.style_first > 0,
                1 => self.style_first + tiles < styles.len(),
                _ => true,
            };
            let resp = ui.interact(
                r,
                Id::new(("ribbon.styles.scroll", i)),
                if enabled {
                    Sense::click()
                } else {
                    Sense::hover()
                },
            );
            if enabled && resp.hovered() {
                ui.painter().rect_filled(r.shrink(1.0), 2.0, t.hover);
            }
            ui_kit::focus_ring_if(ui, &resp, r.shrink(3.0), t);
            if i == 2 {
                ui.painter().hline(
                    r.x_range().shrink(4.0),
                    r.top() + 4.0,
                    Stroke::new(1.0, ink(true, t)),
                );
                chevron(
                    ui.painter(),
                    r.center() + vec2(0.0, 2.0),
                    7.0,
                    Dir::Down,
                    ink(true, t),
                );
            } else {
                chevron(ui.painter(), r.center(), 7.0, *dir, ink(enabled, t));
            }
            a11y_button(&resp, label, enabled);
            let resp = resp.on_hover_text(*label);
            if resp.clicked() {
                match i {
                    0 => self.style_first = self.style_first.saturating_sub(tiles),
                    1 => self.style_first += tiles,
                    _ => {}
                }
            }
            if i == 2 {
                if self.take_open_request(ui.ctx(), "home.styles.more") {
                    Popup::open_id(ui.ctx(), Popup::default_response_id(&resp));
                    // From the keyboard the current style is highlighted (Word).
                    if ui_kit::menu_focus_pending(ui.ctx())
                        && let Some(current) = cx
                            .state
                            .style_id
                            .as_deref()
                            .filter(|id| styles.iter().any(|s| s.id == *id))
                    {
                        ui_kit::focus_menu_on_open(ui.ctx(), Some(style_tile_id("more", current)));
                    }
                }
                Popup::menu(&resp).anchor(frame).show(|ui| {
                    ui.set_min_width(5.0 * STYLE_TILE.0 + 16.0);
                    for chunk in styles.chunks(5) {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            for style in chunk {
                                let (r, _) = ui.allocate_exact_size(
                                    vec2(STYLE_TILE.0, STYLE_TILE.1),
                                    Sense::hover(),
                                );
                                if self.style_tile(ui, r, style, "more", cx).clicked() {
                                    cx.push(AppCommand::ApplyStyle(style.id.clone()));
                                    ui.close();
                                }
                            }
                        });
                    }
                    ui_kit::menu_separator(ui, t);
                    for (label, icon, command) in [
                        ("Create a Style", "add", AppCommand::CreateStyle),
                        (
                            "Clear Formatting",
                            "text_clear_formatting",
                            AppCommand::ClearFormatting,
                        ),
                        (
                            "Apply Styles...",
                            "text_font_size",
                            AppCommand::ApplyStylesPane,
                        ),
                    ] {
                        if (cx.supports)(&command)
                            && ui_kit::menu_row(
                                ui,
                                cx.icons,
                                t,
                                Some(icon),
                                label,
                                false,
                                cx.shortcut(&command).as_deref(),
                                true,
                            )
                            .clicked()
                        {
                            cx.push(command);
                        }
                    }
                });
            }
        }
    }

    fn style_tile(
        &mut self,
        ui: &mut Ui,
        r: Rect,
        style: &StyleInfo,
        salt: &str,
        cx: &mut RibbonCx,
    ) -> Response {
        let t = cx.tokens;
        let resp = ui.interact(r, style_tile_id(salt, &style.id), Sense::click());
        // In the expanded gallery the arrows move between the styles.
        ui_kit::menu_item(ui, &resp);
        if resp.has_focus() {
            ui_kit::mark_focus_shown(ui.ctx(), resp.id);
        }
        let selected = cx.state.style_id.as_deref() == Some(style.id.as_str());
        let inner = r.shrink(2.0);
        if selected {
            ui.painter().rect_filled(inner, 3.0, t.checked);
            ui.painter()
                .rect_stroke(inner, 3.0, Stroke::new(1.0, t.accent), StrokeKind::Inside);
            if resp.has_focus() {
                ui.painter().rect_stroke(
                    inner.expand(1.0),
                    3.0,
                    Stroke::new(1.5, t.text),
                    StrokeKind::Inside,
                );
            }
        } else if resp.hovered() || resp.has_focus() {
            ui.painter().rect_filled(inner, 3.0, t.hover);
            ui.painter().rect_stroke(
                inner,
                3.0,
                Stroke::new(1.0, t.checked_border),
                StrokeKind::Inside,
            );
        }
        let p = &style.preview;
        let px = (p.size_pt * 0.95).clamp(10.5, 21.0);
        let font = fonts::document(p.face, p.bold, p.italic, px);
        let bg = if selected { t.checked } else { t.field };
        let color = preview_color(ui_kit::rgb(p.color), bg, t);
        let sample_src = "AaBbCcDdEe";
        let mut sample = String::new();
        let max_w = inner.width() - 8.0;
        for ch in sample_src.chars() {
            let mut next = sample.clone();
            next.push(ch);
            let shown: String = if p.all_caps || p.small_caps {
                next.to_uppercase()
            } else {
                next.clone()
            };
            let shown_font = if p.small_caps {
                fonts::document(p.face, p.bold, p.italic, px * 0.82)
            } else {
                font.clone()
            };
            if text_width(ui, &shown, shown_font) + p.letter_spacing * 2.0 * next.len() as f32
                > max_w
            {
                break;
            }
            sample = next;
        }
        let shown: String = if p.all_caps || p.small_caps {
            sample.to_uppercase()
        } else {
            sample
        };
        let shown_font = if p.small_caps {
            fonts::document(p.face, p.bold, p.italic, px * 0.82)
        } else {
            font
        };
        let mut job = egui::text::LayoutJob::default();
        job.append(
            &shown,
            0.0,
            egui::TextFormat {
                font_id: shown_font,
                color,
                extra_letter_spacing: p.letter_spacing * 2.0,
                underline: if p.underline {
                    Stroke::new(1.0, color)
                } else {
                    Stroke::NONE
                },
                ..Default::default()
            },
        );
        let galley = ui.painter().layout_job(job);
        let text_pos = pos2(
            inner.left() + 4.0,
            inner.top() + 22.0 - galley.size().y / 2.0,
        );
        ui.painter()
            .with_clip_rect(inner)
            .galley(text_pos, galley, color);
        let label = fit_label(ui, &style.name, inner.width() - 4.0, t.text);
        ui.painter().galley(
            pos2(
                inner.center().x - label.size().x / 2.0,
                inner.bottom() - 10.0 - label.size().y / 2.0,
            ),
            label,
            t.text,
        );
        a11y_toggle(&resp, &style.name, true, selected, false);
        let shortcut = cx.shortcut(&AppCommand::ApplyStyle(style.id.clone()));
        screen_tip(resp, &style.name, shortcut.as_deref(), "")
    }

    fn paint_table_gallery(&mut self, ui: &mut Ui, rect: Rect, tiles: usize, cx: &mut RibbonCx) {
        let t = cx.tokens;
        let styles = model::TABLE_STYLES;
        let tiles = tiles.max(1).min(styles.len());
        self.table_style_first = self
            .table_style_first
            .min(styles.len().saturating_sub(tiles));
        let frame = Rect::from_min_size(
            rect.min + vec2(0.0, 6.0),
            vec2(
                tiles as f32 * TABLE_TILE.0 + GALLERY_SCROLL_W + 2.0,
                TABLE_TILE.1 + 4.0,
            ),
        );
        ui.painter().rect_filled(frame, 4.0, t.field);
        ui.painter().rect_stroke(
            frame,
            4.0,
            Stroke::new(1.0, t.field_border),
            StrokeKind::Inside,
        );
        for (i, (id, name, header, band, border)) in styles
            .iter()
            .skip(self.table_style_first)
            .take(tiles)
            .enumerate()
        {
            let r = Rect::from_min_size(
                frame.min + vec2(1.0 + i as f32 * TABLE_TILE.0, 2.0),
                vec2(TABLE_TILE.0, TABLE_TILE.1),
            );
            let resp = ui.interact(r, Id::new(("ribbon.tablestyle", *id)), Sense::click());
            let selected = cx.state.table.style == *id;
            ui_kit::focus_ring_if(ui, &resp, r.shrink(2.0), t);
            if selected || resp.hovered() {
                ui.painter().rect_stroke(
                    r.shrink(1.0),
                    2.0,
                    Stroke::new(1.0, if selected { t.accent } else { t.checked_border }),
                    StrokeKind::Inside,
                );
            }
            let cells = r.shrink2(vec2(8.0, 9.0));
            let (cols, rows) = (5, 5);
            let cw = cells.width() / cols as f32;
            let rh = cells.height() / rows as f32;
            for row in 0..rows {
                let fill = if row == 0 {
                    *header
                } else if row % 2 == 1 {
                    *band
                } else {
                    0xFFFFFF
                };
                let rr = Rect::from_min_size(
                    pos2(cells.left(), cells.top() + row as f32 * rh),
                    vec2(cells.width(), rh),
                );
                ui.painter().rect_filled(rr, 0.0, ui_kit::rgb(fill));
            }
            let stroke = Stroke::new(0.6, ui_kit::rgb(*border));
            for c in 0..=cols {
                ui.painter()
                    .vline(cells.left() + c as f32 * cw, cells.y_range(), stroke);
            }
            for row in 0..=rows {
                ui.painter()
                    .hline(cells.x_range(), cells.top() + row as f32 * rh, stroke);
            }
            a11y_toggle(&resp, name, true, selected, false);
            if resp.on_hover_text(*name).clicked() {
                cx.push(AppCommand::ApplyTableStyle((*id).to_owned()));
            }
        }
        let col = Rect::from_min_max(
            pos2(frame.right() - GALLERY_SCROLL_W - 1.0, frame.top() + 1.0),
            pos2(frame.right() - 1.0, frame.bottom() - 1.0),
        );
        ui.painter()
            .vline(col.left(), col.y_range(), Stroke::new(1.0, t.field_border));
        let h = col.height() / 2.0;
        for (i, dir) in [Dir::Up, Dir::Down].iter().enumerate() {
            let r = Rect::from_min_size(
                pos2(col.left(), col.top() + i as f32 * h),
                vec2(col.width(), h),
            );
            let enabled = if i == 0 {
                self.table_style_first > 0
            } else {
                self.table_style_first + tiles < styles.len()
            };
            let resp = ui.interact(
                r,
                Id::new(("ribbon.tablestyles.scroll", i)),
                if enabled {
                    Sense::click()
                } else {
                    Sense::hover()
                },
            );
            if enabled && resp.hovered() {
                ui.painter().rect_filled(r.shrink(1.0), 2.0, t.hover);
            }
            ui_kit::focus_ring_if(ui, &resp, r.shrink(3.0), t);
            chevron(ui.painter(), r.center(), 7.0, *dir, ink(enabled, t));
            a11y_button(&resp, if i == 0 { "Row Up" } else { "Row Down" }, enabled);
            if resp.clicked() {
                if i == 0 {
                    self.table_style_first = self.table_style_first.saturating_sub(1);
                } else {
                    self.table_style_first += 1;
                }
            }
        }
    }

    fn table_grid(&mut self, ui: &mut Ui, cx: &mut RibbonCx) {
        let t = cx.tokens;
        let (cols, rows) = (10u16, 8u16);
        let cell = 18.0;
        let gap = 3.0;
        let caption = match self.grid_hover.or(self.grid_key) {
            Some((r, c)) => format!("{c}x{r} Table"),
            None => "Insert Table".to_owned(),
        };
        ui_kit::menu_header(ui, t, &caption);
        let size = vec2(
            f32::from(cols) * (cell + gap) + 12.0,
            f32::from(rows) * (cell + gap) + 8.0,
        );
        let (area, resp) = ui.allocate_exact_size(size, Sense::click());
        // From the keyboard (Alt, N, T, or Tab and the arrows in the menu) the grid starts
        // at 1x1; Right and Left add or take away a column, Down and Up a row, and Enter
        // inserts the table (Word). Down on the last row and Up on the first go on to the
        // menu's other items.
        if resp.has_focus() {
            let mut key = self.grid_key.unwrap_or((1, 1));
            let before = key;
            ui.input_mut(|i| {
                use egui::{Key, Modifiers};
                if i.consume_key(Modifiers::NONE, Key::ArrowRight) {
                    key.1 = (key.1 + 1).min(cols);
                }
                if key.1 > 1 && i.consume_key(Modifiers::NONE, Key::ArrowLeft) {
                    key.1 -= 1;
                }
                if key.0 < rows && i.consume_key(Modifiers::NONE, Key::ArrowDown) {
                    key.0 += 1;
                }
                if key.0 > 1 && i.consume_key(Modifiers::NONE, Key::ArrowUp) {
                    key.0 -= 1;
                }
            });
            if key != before {
                // egui must not also move the focus with that arrow (it would on the
                // grid's first frame with the keyboard, before its key filter holds).
                ui.memory_mut(|m| m.move_focus(egui::FocusDirection::None));
            }
            self.grid_key = Some(key);
            ui_kit::mark_focus_shown(ui.ctx(), resp.id);
        } else {
            self.grid_key = None;
        }
        ui_kit::menu_item(ui, &resp);
        let origin = area.min + vec2(8.0, 4.0);
        let hover = resp.hover_pos().and_then(|p| {
            let c = ((p.x - origin.x) / (cell + gap)).floor();
            let r = ((p.y - origin.y) / (cell + gap)).floor();
            (c >= 0.0 && r >= 0.0 && c < f32::from(cols) && r < f32::from(rows))
                .then_some(((r as u16) + 1, (c as u16) + 1))
        });
        self.grid_hover = hover;
        let shown = hover.or(self.grid_key);
        for r in 0..rows {
            for c in 0..cols {
                let cr = Rect::from_min_size(
                    origin + vec2(f32::from(c) * (cell + gap), f32::from(r) * (cell + gap)),
                    vec2(cell, cell),
                );
                let lit = shown.is_some_and(|(hr, hc)| r < hr && c < hc);
                ui.painter()
                    .rect_filled(cr, 1.0, if lit { t.accent_subtle } else { t.field });
                ui.painter().rect_stroke(
                    cr,
                    1.0,
                    Stroke::new(1.0, if lit { t.accent } else { t.field_border }),
                    StrokeKind::Inside,
                );
            }
        }
        resp.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Other, true, "Insert Table grid")
        });
        if resp.clicked()
            && let Some((rows, cols)) = if ui_kit::activated_by_keyboard(ui, &resp) {
                self.grid_key
            } else {
                hover
            }
        {
            cx.push(AppCommand::InsertTable { rows, cols });
            self.grid_key = None;
            ui.close();
        }
    }

    // -----------------------------------------------------------------------------------
    // Spin boxes, alignment grid, markup combo
    // -----------------------------------------------------------------------------------

    fn spin_value(field: SpinField, cx: &RibbonCx) -> f32 {
        let s = cx.state;
        match field {
            SpinField::IndentLeft => s.paragraph.indent_left,
            SpinField::IndentRight => s.paragraph.indent_right,
            SpinField::SpaceBefore => s.paragraph.space_before,
            SpinField::SpaceAfter => s.paragraph.space_after,
            SpinField::HeaderDistance => s.header_footer.header_distance,
            SpinField::FooterDistance => s.header_footer.footer_distance,
            SpinField::RowHeight => s.table.row_height,
            SpinField::ColumnWidth => s.table.column_width,
            SpinField::PictureHeight => s.picture.height,
            SpinField::PictureWidth => s.picture.width,
        }
    }

    fn spin_box(
        &mut self,
        ui: &mut Ui,
        rect: Rect,
        control: &Control,
        field: SpinField,
        cx: &mut RibbonCx,
    ) {
        let t = cx.tokens;
        let units = if field.is_length() {
            cx.view.units
        } else {
            MeasurementUnit::Points
        };
        let value = Self::spin_value(field, cx);
        let mut x = rect.left() + 2.0;
        if let Some(icon) = control.icon {
            cx.icons.paint(
                ui,
                Rect::from_min_size(pos2(x, rect.center().y - 8.0), vec2(16.0, 16.0)),
                icon,
                16.0,
                t.text,
                t.accent,
            );
            x += 20.0;
        }
        let label_w = spin_label_width(ui, control.label);
        ui.painter().text(
            pos2(x, rect.center().y),
            Align2::LEFT_CENTER,
            control.label,
            fonts::ui(LABEL_FONT),
            t.text,
        );
        x += label_w;
        let box_r = Rect::from_min_max(
            pos2(x, rect.top() + 1.0),
            pos2(rect.right() - 2.0, rect.bottom() - 1.0),
        );
        let edit_id = Id::new((control.id, "edit"));
        let focused = ui.memory(|m| m.has_focus(edit_id));
        let arrows_r = Rect::from_min_max(pos2(box_r.right() - 14.0, box_r.top()), box_r.max);
        ui_kit::field_frame(ui, box_r, focused, false, t);
        let mut buf = match &self.spin_edit {
            Some((f, s)) if *f == field && focused => s.clone(),
            _ => units.format(value),
        };
        let resp = ui.put(
            Rect::from_min_max(box_r.min, pos2(arrows_r.left(), box_r.bottom())),
            egui::TextEdit::singleline(&mut buf)
                .id(edit_id)
                .frame(egui::Frame::NONE.inner_margin(egui::Margin::symmetric(4, 2)))
                .font(fonts::ui(12.0)),
        );
        if self.focus_spin == Some(control.id) {
            // Its KeyTip (Alt, P, S, B: Spacing Before): the value selected.
            self.focus_spin = None;
            resp.request_focus();
            select_all(ui.ctx(), edit_id, &buf);
        }
        if resp.has_focus() {
            self.spin_edit = Some((field, buf.clone()));
        }
        let (lo, hi) = field.range();
        if resp.lost_focus() {
            if let Some(v) = units.parse_length(&buf)
                && (v - value).abs() > 1e-3
            {
                cx.push(field.command(v.clamp(lo, hi)));
            }
            self.spin_edit = None;
        }
        let resp = screen_tip(resp, control.label.trim_end_matches(':'), None, control.tip);
        resp.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::WidgetType::DragValue,
                true,
                control.label.trim_end_matches(':'),
            )
        });
        let half = arrows_r.height() / 2.0;
        for (i, dir) in [Dir::Up, Dir::Down].iter().enumerate() {
            let r = Rect::from_min_size(
                pos2(arrows_r.left(), arrows_r.top() + i as f32 * half),
                vec2(arrows_r.width(), half),
            );
            // Part of the spin box (its box takes Up and Down): no Tab stop of its own.
            let a = ui.interact(r, Id::new((control.id, "arrow", i)), Sense::CLICK);
            if a.hovered() {
                ui.painter().rect_filled(r.shrink(1.0), 2.0, t.hover);
            }
            chevron(ui.painter(), r.center(), 6.0, *dir, t.text);
            a11y_button(&a, if i == 0 { "Increase" } else { "Decrease" }, true);
            if a.clicked() {
                let step = field.step_points();
                let next = if i == 0 { value + step } else { value - step };
                cx.push(
                    field
                        .command((next * 100.0).round() / 100.0)
                        .clone_clamped(lo, hi),
                );
            }
        }
    }

    fn cell_align_grid(&mut self, ui: &mut Ui, rect: Rect, cx: &mut RibbonCx) {
        let t = cx.tokens;
        let cell = vec2(22.0, 21.0);
        for (ri, v) in [
            CellVertical::Top,
            CellVertical::Center,
            CellVertical::Bottom,
        ]
        .iter()
        .enumerate()
        {
            for (ci, h) in [Justify::Left, Justify::Center, Justify::Right]
                .iter()
                .enumerate()
            {
                let r = Rect::from_min_size(
                    rect.min + vec2(ci as f32 * cell.x, ri as f32 * (cell.y + 1.0)),
                    cell,
                );
                let resp = ui.interact(r, Id::new(("ribbon.cellalign", ri, ci)), Sense::click());
                paint_state(ui, r, &resp, false, true, t);
                let inner = r.shrink2(vec2(5.0, 5.0));
                let y0 = match v {
                    CellVertical::Top => inner.top(),
                    CellVertical::Center => inner.center().y - 3.0,
                    CellVertical::Bottom => inner.bottom() - 6.0,
                };
                for (li, len) in [1.0f32, 0.6, 1.0].iter().enumerate() {
                    let w = inner.width() * len;
                    let x0 = match h {
                        Justify::Center => inner.center().x - w / 2.0,
                        Justify::Right => inner.right() - w,
                        _ => inner.left(),
                    };
                    ui.painter().hline(
                        x0..=(x0 + w),
                        y0 + li as f32 * 3.0,
                        Stroke::new(1.0, t.text),
                    );
                }
                let label = format!(
                    "Align {} {}",
                    ["Top", "Center", "Bottom"][ri],
                    ["Left", "Center", "Right"][ci]
                );
                a11y_button(&resp, &label, true);
                if resp.on_hover_text(label).clicked() {
                    cx.push(AppCommand::CellAlignment {
                        vertical: *v,
                        horizontal: *h,
                    });
                }
            }
        }
    }

    fn markup_combo(&mut self, ui: &mut Ui, rect: Rect, cx: &mut RibbonCx) {
        let t = cx.tokens;
        let r = rect.shrink2(vec2(2.0, 0.5));
        let resp = ui.interact(r, Id::new("ribbon.markup-combo"), Sense::click());
        ui_kit::field_frame(ui, r, resp.has_focus(), resp.hovered(), t);
        ui_kit::focus_ring_if(ui, &resp, r, t);
        let current = cx.state.markup_view;
        ui.painter().text(
            pos2(r.left() + 6.0, r.center().y),
            Align2::LEFT_CENTER,
            current.label(),
            fonts::ui(LABEL_FONT),
            t.text,
        );
        chevron(
            ui.painter(),
            pos2(r.right() - 9.0, r.center().y),
            7.0,
            Dir::Down,
            t.text,
        );
        a11y_button(
            &resp,
            &format!("Display for Review: {}", current.label()),
            true,
        );
        let resp = screen_tip(
            resp,
            "Display for Review",
            None,
            "Choose how you'd like to see changes in this document.",
        );
        if self.take_open_request(ui.ctx(), "review.tracking.display") {
            Popup::open_id(ui.ctx(), Popup::default_response_id(&resp));
        }
        Popup::menu(&resp).show(|ui| {
            ui.set_min_width(r.width());
            for v in MarkupView::ALL {
                if ui_kit::menu_row(ui, cx.icons, t, None, v.label(), v == current, None, true)
                    .clicked()
                {
                    cx.push(AppCommand::DisplayForReview(v));
                }
            }
        });
    }
}

trait ClampCommand {
    fn clone_clamped(self, lo: f32, hi: f32) -> AppCommand;
}

impl ClampCommand for AppCommand {
    fn clone_clamped(self, lo: f32, hi: f32) -> AppCommand {
        use AppCommand as C;
        let c = |v: f32| v.clamp(lo, hi);
        match self {
            C::SetIndentLeft(v) => C::SetIndentLeft(c(v)),
            C::SetIndentRight(v) => C::SetIndentRight(c(v)),
            C::SetSpaceBefore(v) => C::SetSpaceBefore(c(v)),
            C::SetSpaceAfter(v) => C::SetSpaceAfter(c(v)),
            C::SetHeaderDistance(v) => C::SetHeaderDistance(c(v)),
            C::SetFooterDistance(v) => C::SetFooterDistance(c(v)),
            C::SetRowHeight(v) => C::SetRowHeight(c(v)),
            C::SetColumnWidth(v) => C::SetColumnWidth(c(v)),
            C::SetPictureHeight(v) => C::SetPictureHeight(c(v)),
            C::SetPictureWidth(v) => C::SetPictureWidth(c(v)),
            other => other,
        }
    }
}

/// Whether a ribbon control for `command` can run now (greyed out otherwise).
/// The id of a style's tile in the Styles gallery (`salt` "gallery") or its drop-down
/// ("more").
fn style_tile_id(salt: &str, style_id: &str) -> Id {
    Id::new(("ribbon.style", salt, style_id))
}

fn command_enabled(s: &RibbonState, command: &AppCommand) -> bool {
    match command {
        // Nothing can be undone or redone while only viewing (Word greys both out).
        AppCommand::Undo | AppCommand::UndoMany(_) => !s.read_only && s.undo_label.is_some(),
        AppCommand::Redo => !s.read_only && (s.redo_label.is_some() || s.repeat_label.is_some()),
        AppCommand::Copy => s.has_selection,
        AppCommand::Cut => s.has_selection && !s.read_only,
        c => !(s.read_only && (c.modifies_document() || c.opens_editing_dialog())),
    }
}

/// The command a colour picker sends for `choice`.
fn color_command(target: ColorTarget, choice: ColorChoice) -> AppCommand {
    match target {
        ColorTarget::FontColor => AppCommand::FontColor(choice),
        ColorTarget::Shading => AppCommand::Shading(choice),
        ColorTarget::TableShading => AppCommand::TableShading(choice),
        ColorTarget::UnderlineColor => AppCommand::UnderlineColor(choice),
        ColorTarget::Highlight => AppCommand::Highlight(Highlight::None),
    }
}

/// A style preview's ink on the gallery: the style's colour while it reads well; in
/// the dark theme automatic (black or grey) text is drawn like the labels, as Word does,
/// and coloured text is lightened until it is as legible.
fn preview_color(color: Color32, bg: Color32, t: &Tokens) -> Color32 {
    if !t.dark {
        return if contrast(color, bg) < 3.0 {
            t.text
        } else {
            color
        };
    }
    if contrast(color, bg) >= 4.5 {
        return color;
    }
    let (r, g, b) = (
        i32::from(color.r()),
        i32::from(color.g()),
        i32::from(color.b()),
    );
    let neutral = (r.max(g).max(b) - r.min(g).min(b)) < 24;
    if neutral {
        return t.text;
    }
    (1..=10)
        .map(|i| ui_kit::blend(color, Color32::WHITE, i as f32 / 10.0))
        .find(|c| contrast(*c, bg) >= 4.5)
        .unwrap_or(t.text)
}

/// A gallery tile's style name in one line that fits `width`, cut with an ellipsis when
/// it is too long ("Subtle Emph..."), as Word does: it never runs under the neighbouring
/// tile or the scroll column.
fn fit_label(ui: &Ui, name: &str, width: f32, color: Color32) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::single_section(
        name.to_owned(),
        egui::TextFormat::simple(fonts::ui(11.0), color),
    );
    job.wrap = egui::text::TextWrapping {
        max_width: width,
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('\u{2026}'),
    };
    ui.painter().layout_job(job)
}

/// Whether a menu item has anything to show (unsupported commands are hidden).
fn menu_item_visible(item: &MenuItem, cx: &RibbonCx) -> bool {
    match item {
        MenuItem::Command { command, .. }
        | MenuItem::Toggle { command, .. }
        | MenuItem::Rich { command, .. } => (cx.supports)(command),
        MenuItem::Header(_) | MenuItem::Separator | MenuItem::SymbolGrid => true,
        MenuItem::Submenu { menu, .. } => {
            let mut cmds = Vec::new();
            model_collect(menu, &mut cmds);
            cmds.iter().any(|c| (cx.supports)(c))
        }
        MenuItem::IconRow(row) => row.iter().any(|(_, _, c)| (cx.supports)(c)),
        MenuItem::Tiles(tiles) => tiles.iter().any(|tile| (cx.supports)(&tile.command)),
        MenuItem::ColorPicker(target) => (cx.supports)(&target.sample_command()),
    }
}

/// The items a menu shows: the visible ones, with a separator only between two visible
/// groups (none first, last or doubled, as when "More Columns..." is hidden).
pub fn shown_menu_items(items: &[MenuItem], visible: impl Fn(&MenuItem) -> bool) -> Vec<&MenuItem> {
    separated(
        items.iter(),
        |i| matches!(i, MenuItem::Separator),
        |i| visible(i),
    )
}

/// Keep the visible items of `items` and the separators that fall between two of them
/// (at most one in a row).
fn separated<T>(
    items: impl Iterator<Item = T>,
    is_separator: impl Fn(&T) -> bool,
    visible: impl Fn(&T) -> bool,
) -> Vec<T> {
    let mut out = Vec::new();
    let mut pending = None;
    for item in items {
        if is_separator(&item) {
            if !out.is_empty() {
                pending = Some(item);
            }
        } else if visible(&item) {
            if let Some(sep) = pending.take() {
                out.push(sep);
            }
            out.push(item);
        }
    }
    out
}

/// Run `paint` greyed out and inert when `enabled` is false: a child of `ui` over
/// `rect` that takes no clicks or keyboard and is drawn faded (Viewing mode's font
/// boxes, Indent and Spacing fields, galleries ...).
fn with_enabled<R>(ui: &mut Ui, rect: Rect, enabled: bool, paint: impl FnOnce(&mut Ui) -> R) -> R {
    if enabled || !ui.is_enabled() {
        return paint(ui);
    }
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    child.disable();
    paint(&mut child)
}

fn model_collect(menu: &Menu, out: &mut Vec<AppCommand>) {
    let probe = Control {
        id: "",
        label: "",
        icon: None,
        tip: "",
        kind: ControlKind::Dropdown(menu.clone()),
        show_label: false,
    };
    out.extend(probe.commands());
}

/// The group with unsupported controls removed (`None` when nothing is left).
fn visible_group(group: &Group, cx: &RibbonCx) -> Option<Group> {
    let mut g = group.clone();
    g.items = g
        .items
        .into_iter()
        .filter_map(|item| match item {
            Item::Large(c) => cx.visible(&c).then_some(Item::Large(c)),
            Item::Stack(cs) => {
                let cs: Vec<Control> = cs.into_iter().filter(|c| cx.visible(c)).collect();
                (!cs.is_empty()).then_some(Item::Stack(cs))
            }
            Item::Rows(rows) => {
                let rows: Vec<Vec<Control>> = rows
                    .into_iter()
                    .map(|r| r.into_iter().filter(|c| cx.visible(c)).collect::<Vec<_>>())
                    .filter(|r| !r.is_empty())
                    .collect();
                let real = rows.iter().flatten().any(|c| c.kind != ControlKind::Label);
                (real).then_some(Item::Rows(rows))
            }
            Item::Gallery(GalleryKind::Styles) => {
                (cx.supports)(&AppCommand::ApplyStyle(String::new()))
                    .then_some(Item::Gallery(GalleryKind::Styles))
            }
            Item::Gallery(GalleryKind::TableStyles) => {
                (cx.supports)(&AppCommand::ApplyTableStyle(String::new()))
                    .then_some(Item::Gallery(GalleryKind::TableStyles))
            }
        })
        .collect();
    if g.launcher.as_ref().is_some_and(|(c, _)| !(cx.supports)(c)) {
        g.launcher = None;
    }
    (!g.items.is_empty()).then_some(g)
}

fn spin_label_width(ui: &Ui, label: &str) -> f32 {
    (text_width(ui, label, fonts::ui(LABEL_FONT)) + 6.0).max(if label.len() > 10 {
        0.0
    } else {
        46.0
    })
}

/// Width of an item in a mode.
fn item_width(
    ui: &Ui,
    item: &Item,
    mode: GroupMode,
    tiles: &HashMap<GalleryKind, usize>,
    cx: &RibbonCx,
) -> f32 {
    match item {
        Item::Large(c) => {
            let has_menu = matches!(
                c.kind,
                ControlKind::Dropdown(_)
                    | ControlKind::Split { .. }
                    | ControlKind::TableGrid(_)
                    | ControlKind::ColorSplit(_)
                    | ControlKind::BorderSplit { .. }
            );
            large_width(ui, c.label, has_menu)
        }
        Item::Stack(cs) => cs
            .iter()
            .filter(|c| cx.visible(c))
            .map(|c| small_width(ui, c, c.show_label && mode == GroupMode::Full))
            .fold(0.0, f32::max),
        Item::Rows(rows) => rows
            .iter()
            .map(|r| {
                let ws: Vec<f32> = r
                    .iter()
                    .filter(|c| cx.visible(c))
                    .map(|c| small_width(ui, c, c.show_label))
                    .collect();
                ws.iter().sum::<f32>() + (ws.len().saturating_sub(1)) as f32
            })
            .fold(0.0, f32::max),
        Item::Gallery(kind) => {
            let n = tiles.get(kind).copied().unwrap_or(3) as f32;
            match kind {
                GalleryKind::Styles => n * STYLE_TILE.0 + GALLERY_SCROLL_W + 2.0,
                GalleryKind::TableStyles => n * TABLE_TILE.0 + GALLERY_SCROLL_W + 2.0,
            }
        }
    }
}

/// Split a large-button label over two lines like Word ("Spelling &\nGrammar").
fn large_lines(ui: &Ui, label: &str, has_menu: bool) -> (String, Option<String>) {
    let font = fonts::ui(LABEL_FONT);
    let one_line = text_width(ui, label, font.clone());
    if one_line <= 54.0 || !label.contains(' ') {
        return if has_menu {
            (label.to_owned(), Some(String::new()))
        } else {
            (label.to_owned(), None)
        };
    }
    let words: Vec<&str> = label.split(' ').collect();
    let mut best = (f32::MAX, 1);
    for k in 1..words.len() {
        let a = words[..k].join(" ");
        let b = words[k..].join(" ");
        let w = text_width(ui, &a, font.clone())
            .max(text_width(ui, &b, font.clone()) + if has_menu { 12.0 } else { 0.0 });
        if w < best.0 {
            best = (w, k);
        }
    }
    (words[..best.1].join(" "), Some(words[best.1..].join(" ")))
}

fn large_width(ui: &Ui, label: &str, has_menu: bool) -> f32 {
    let font = fonts::ui(LABEL_FONT);
    let (a, b) = large_lines(ui, label, has_menu);
    let wa = text_width(ui, &a, font.clone());
    let wb = b.map_or(0.0, |b| {
        text_width(ui, &b, font) + if has_menu { 12.0 } else { 0.0 }
    });
    (wa.max(wb) + 12.0).max(44.0)
}

fn small_width(ui: &Ui, c: &Control, show_label: bool) -> f32 {
    let font = fonts::ui(LABEL_FONT);
    let label_w = if show_label {
        text_width(ui, c.label, font.clone()) + 5.0
    } else {
        0.0
    };
    match &c.kind {
        ControlKind::FontName => 132.0,
        ControlKind::FontSize => 46.0,
        ControlKind::Split { .. }
        | ControlKind::ColorSplit(_)
        | ControlKind::BorderSplit { .. } => {
            (if c.icon.is_some() { 24.0 } else { 6.0 })
                + label_w
                + 13.0
                + if show_label { 4.0 } else { 0.0 }
        }
        ControlKind::Dropdown(_) => {
            (if c.icon.is_some() { 24.0 } else { 6.0 })
                + label_w
                + if show_label { 14.0 } else { 9.0 }
        }
        ControlKind::Check(..) => 4.0 + 14.0 + 6.0 + text_width(ui, c.label, font) + 8.0,
        ControlKind::Spin(_) => {
            2.0 + if c.icon.is_some() { 20.0 } else { 0.0 } + spin_label_width(ui, c.label) + 72.0
        }
        ControlKind::Label => text_width(ui, c.label, fonts::semibold(LABEL_FONT)) + 4.0,
        ControlKind::CellAlignGrid => 66.0,
        ControlKind::MarkupCombo => 128.0,
        ControlKind::TableGrid(_) => large_width(ui, c.label, true),
        ControlKind::Button(_) | ControlKind::Toggle(..) => {
            (if c.icon.is_some() { 24.0 } else { 8.0 })
                + label_w
                + if show_label { 4.0 } else { 0.0 }
        }
    }
}

/// Paint a large button face (32 px icon over the label) and return its response.
#[allow(clippy::too_many_arguments)]
fn large_face(
    ui: &mut Ui,
    cx: &mut RibbonCx,
    rect: Rect,
    id: Id,
    icon: Option<&str>,
    label: &str,
    has_menu: bool,
    checked: bool,
    enabled: bool,
) -> Response {
    let t = cx.tokens;
    let resp = ui.interact(
        rect,
        id,
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    paint_state(ui, rect, &resp, checked, enabled, t);
    if let Some(icon) = icon {
        cx.icons.paint(
            ui,
            Rect::from_center_size(pos2(rect.center().x, rect.top() + 20.0), vec2(32.0, 32.0)),
            icon,
            32.0,
            ink(enabled, t),
            if enabled { t.accent } else { t.disabled },
        );
    }
    let label_rect = Rect::from_min_max(pos2(rect.left(), rect.top() + 38.0), rect.max);
    paint_large_label(ui, label_rect, label, has_menu, ink(enabled, t));
    if checked {
        a11y_toggle(&resp, label, enabled, checked, false);
    } else {
        a11y_button(&resp, label, enabled);
    }
    resp
}

/// A large button whose icon accent is a specific colour.
#[allow(clippy::too_many_arguments)]
fn large_face_tinted(
    ui: &mut Ui,
    cx: &mut RibbonCx,
    rect: Rect,
    id: Id,
    icon: Option<&str>,
    label: &str,
    checked: bool,
    enabled: bool,
    accent: Color32,
) -> Response {
    let t = cx.tokens;
    let resp = ui.interact(
        rect,
        id,
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    paint_state(ui, rect, &resp, checked, enabled, t);
    if let Some(icon) = icon {
        cx.icons.paint(
            ui,
            Rect::from_center_size(pos2(rect.center().x, rect.top() + 20.0), vec2(32.0, 32.0)),
            icon,
            32.0,
            ink(enabled, t),
            accent,
        );
    }
    paint_large_label(
        ui,
        Rect::from_min_max(pos2(rect.left(), rect.top() + 38.0), rect.max),
        label,
        false,
        ink(enabled, t),
    );
    a11y_button(&resp, label, enabled);
    resp
}

fn paint_large_label(ui: &Ui, rect: Rect, label: &str, has_menu: bool, color: Color32) {
    let font = fonts::ui(LABEL_FONT);
    let (a, b) = large_lines(ui, label, has_menu);
    let line_h = 14.0;
    let y1 = rect.top() + 8.0;
    ui.painter().text(
        pos2(rect.center().x, y1),
        Align2::CENTER_CENTER,
        &a,
        font.clone(),
        color,
    );
    if let Some(b) = b {
        let y2 = y1 + line_h;
        if b.is_empty() {
            if has_menu {
                chevron(
                    ui.painter(),
                    pos2(rect.center().x, y2),
                    7.0,
                    Dir::Down,
                    color,
                );
            }
        } else {
            let bw = text_width(ui, &b, font.clone());
            let total = bw + if has_menu { 11.0 } else { 0.0 };
            let x0 = rect.center().x - total / 2.0;
            ui.painter()
                .text(pos2(x0, y2), Align2::LEFT_CENTER, &b, font, color);
            if has_menu {
                chevron(
                    ui.painter(),
                    pos2(x0 + bw + 7.0, y2 + 1.0),
                    7.0,
                    Dir::Down,
                    color,
                );
            }
        }
    }
}

/// Paint a small control's face: 16 px icon, optional label, optional ▾.
fn small_face(
    ui: &mut Ui,
    cx: &mut RibbonCx,
    rect: Rect,
    control: &Control,
    show_label: bool,
    has_menu: bool,
    enabled: bool,
) {
    let t = cx.tokens;
    let color = ink(enabled, t);
    let mut x = rect.left() + 4.0;
    if let Some(icon) = control.icon {
        let r = if show_label || has_menu {
            Rect::from_min_size(pos2(x, rect.center().y - 8.0), vec2(16.0, 16.0))
        } else {
            Rect::from_center_size(rect.center(), vec2(16.0, 16.0))
        };
        cx.icons.paint(
            ui,
            r,
            icon,
            16.0,
            color,
            if enabled { t.accent } else { t.disabled },
        );
        x = r.right() + 5.0;
    }
    if show_label {
        let galley =
            ui.painter()
                .layout_no_wrap(control.label.to_owned(), fonts::ui(LABEL_FONT), color);
        let w = galley.size().x;
        ui.painter().galley(
            pos2(x, rect.center().y - galley.size().y / 2.0),
            galley,
            color,
        );
        x += w + 3.0;
    }
    if has_menu {
        chevron(
            ui.painter(),
            pos2(x + 4.0, rect.center().y + 1.0),
            7.0,
            Dir::Down,
            color,
        );
    }
}

fn paint_color_bar(ui: &Ui, rect: Rect, color: Option<Color32>, t: &Tokens) {
    match color {
        Some(c) => {
            ui.painter().rect_filled(rect, 0.0, c);
            if c == Color32::WHITE || (t.dark && c == Color32::BLACK) {
                ui.painter()
                    .rect_stroke(rect, 0.0, Stroke::new(0.5, t.muted), StrokeKind::Inside);
            }
        }
        None => {
            ui.painter()
                .rect_stroke(rect, 0.0, Stroke::new(0.5, t.muted), StrokeKind::Inside);
        }
    }
}

/// Draw a border-choice glyph: a dotted square with the chosen edges solid.
pub fn paint_border_glyph(
    painter: &egui::Painter,
    rect: Rect,
    choice: BorderChoice,
    color: Color32,
) {
    let r = rect;
    let solid = Stroke::new(1.4, color);
    let dots = |a: egui::Pos2, b: egui::Pos2| {
        painter.extend(egui::Shape::dotted_line(
            &[a, b],
            color.gamma_multiply(0.45),
            2.0,
            0.5,
        ));
    };
    let (l, rt, tp, bt, cx, cy) = (
        r.left(),
        r.right(),
        r.top(),
        r.bottom(),
        r.center().x,
        r.center().y,
    );
    dots(pos2(l, tp), pos2(rt, tp));
    dots(pos2(l, bt), pos2(rt, bt));
    dots(pos2(l, tp), pos2(l, bt));
    dots(pos2(rt, tp), pos2(rt, bt));
    dots(pos2(cx, tp), pos2(cx, bt));
    dots(pos2(l, cy), pos2(rt, cy));
    let seg = |a: egui::Pos2, b: egui::Pos2| {
        painter.line_segment([a, b], solid);
    };
    use BorderChoice as B;
    match choice {
        B::Bottom => seg(pos2(l, bt), pos2(rt, bt)),
        B::Top => seg(pos2(l, tp), pos2(rt, tp)),
        B::Left => seg(pos2(l, tp), pos2(l, bt)),
        B::Right => seg(pos2(rt, tp), pos2(rt, bt)),
        B::None => {}
        B::All => {
            for (a, b) in [
                (pos2(l, tp), pos2(rt, tp)),
                (pos2(l, bt), pos2(rt, bt)),
                (pos2(l, tp), pos2(l, bt)),
                (pos2(rt, tp), pos2(rt, bt)),
                (pos2(cx, tp), pos2(cx, bt)),
                (pos2(l, cy), pos2(rt, cy)),
            ] {
                seg(a, b);
            }
        }
        B::Outside => {
            for (a, b) in [
                (pos2(l, tp), pos2(rt, tp)),
                (pos2(l, bt), pos2(rt, bt)),
                (pos2(l, tp), pos2(l, bt)),
                (pos2(rt, tp), pos2(rt, bt)),
            ] {
                seg(a, b);
            }
        }
        B::Inside => {
            seg(pos2(cx, tp), pos2(cx, bt));
            seg(pos2(l, cy), pos2(rt, cy));
        }
        B::InsideHorizontal => seg(pos2(l, cy), pos2(rt, cy)),
        B::InsideVertical => seg(pos2(cx, tp), pos2(cx, bt)),
        B::DiagonalDown => seg(pos2(l, tp), pos2(rt, bt)),
        B::DiagonalUp => seg(pos2(l, bt), pos2(rt, tp)),
        B::HorizontalLine => seg(pos2(l, cy), pos2(rt, cy)),
    }
}

/// A menu row with an icon, a bold title and a detail line (Margins, Breaks, Editing).
#[allow(clippy::too_many_arguments)]
pub fn rich_row(
    ui: &mut Ui,
    icons: &mut IconCache,
    t: &Tokens,
    icon: Option<&str>,
    label: &str,
    detail: &str,
    checked: bool,
    height: f32,
) -> Response {
    let natural = 24.0
        + if icon.is_some() { 38.0 } else { 0.0 }
        + text_width(ui, label, fonts::semibold(12.5)).max(
            detail
                .lines()
                .map(|l| text_width(ui, l, fonts::ui(11.5)))
                .fold(0.0, f32::max),
        )
        + 16.0;
    let w = ui_kit::fill_width(ui, natural.clamp(200.0, 420.0));
    let (rect, resp) = ui.allocate_exact_size(vec2(w, height), Sense::click());
    ui_kit::menu_item(ui, &resp);
    if ui_kit::activated_by_keyboard(ui, &resp) {
        ui.close();
    }
    let tip = ui_kit::menu_key_tip(ui, &resp, label);
    if checked {
        ui.painter()
            .rect_filled(rect.shrink2(vec2(2.0, 1.0)), 4.0, t.checked);
    } else if resp.hovered() || resp.has_focus() {
        ui.painter()
            .rect_filled(rect.shrink2(vec2(2.0, 1.0)), 4.0, t.menu_hover);
    }
    if checked {
        ui_kit::focus_ring_if(ui, &resp, rect.shrink2(vec2(4.0, 3.0)), t);
    } else if resp.has_focus() {
        ui_kit::mark_focus_shown(ui.ctx(), resp.id);
    }
    let mut x = rect.left() + 10.0;
    if let Some(icon) = icon {
        let size = if height >= 40.0 { 28.0 } else { 20.0 };
        icons.paint(
            ui,
            Rect::from_min_size(pos2(x, rect.center().y - size / 2.0), vec2(size, size)),
            icon,
            size,
            t.text,
            t.accent,
        );
        x += size + 10.0;
    }
    if detail.is_empty() {
        ui_kit::paint_underlined_text(
            ui,
            pos2(x, rect.center().y),
            Align2::LEFT_CENTER,
            label,
            fonts::semibold(12.5),
            t.text,
            tip,
        );
    } else {
        ui_kit::paint_underlined_text(
            ui,
            pos2(x, rect.top() + 7.0),
            Align2::LEFT_TOP,
            label,
            fonts::semibold(12.5),
            t.text,
            tip,
        );
        let galley = ui.painter().layout(
            detail.to_owned(),
            fonts::ui(11.5),
            t.muted,
            w - (x - rect.left()) - 10.0,
        );
        ui.painter()
            .galley(pos2(x, rect.top() + 23.0), galley, t.muted);
    }
    if checked {
        a11y_toggle(&resp, label, true, true, false);
    } else {
        a11y_button(&resp, label, true);
    }
    resp
}

/// "12", "10.5".
pub fn format_size(size: f32) -> String {
    if (size.fract()).abs() < 0.01 {
        format!("{}", size.round() as i64)
    } else {
        format!("{size:.1}")
    }
}

/// Typed "Aptos (Body)" / "Aptos Display (Headings)" map to the theme-font tokens.
pub fn theme_font_alias(name: &str) -> String {
    match name.trim() {
        n if n.eq_ignore_ascii_case("Aptos (Body)") => "+Body".into(),
        n if n.eq_ignore_ascii_case("Aptos Display (Headings)") => "+Headings".into(),
        n => n.to_owned(),
    }
}

fn select_all(ctx: &egui::Context, id: Id, text: &str) {
    if let Some(mut state) = egui::TextEdit::load_state(ctx, id) {
        let range = egui::text::CCursorRange::two(
            egui::text::CCursor::new(0),
            egui::text::CCursor::new(text.chars().count()),
        );
        state.cursor.set_char_range(Some(range));
        state.store(ctx, id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gallery_labels_fit_their_tile() {
        let ctx = egui::Context::default();
        crate::fonts::install(&ctx);
        let mut out = ctx.run_ui(egui::RawInput::default(), |_| {});
        out.textures_delta.clear();
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            let w = STYLE_TILE.0 - 8.0;
            let long = fit_label(ui, "Subtle Emphasis Extra", w, Color32::BLACK);
            assert!(long.size().x <= w + 0.5, "{} > {w}", long.size().x);
            let shown = |g: &egui::Galley| -> String {
                g.rows
                    .iter()
                    .flat_map(|r| r.row.glyphs.iter().map(|gl| gl.chr))
                    .collect()
            };
            assert_eq!(long.rows.len(), 1);
            assert!(shown(&long).ends_with('\u{2026}'), "{}", shown(&long));
            let short = fit_label(ui, "Title", w, Color32::BLACK);
            assert_eq!(shown(&short), "Title");
        });
        out.textures_delta.clear();
    }

    #[test]
    fn dark_gallery_previews_stay_legible() {
        let t = Tokens::for_dark(true);
        // Automatic (black) text is drawn like the labels; coloured text is lightened.
        assert_eq!(preview_color(Color32::BLACK, t.field, t), t.text);
        assert_eq!(preview_color(Color32::from_gray(0x59), t.field, t), t.text);
        let heading = preview_color(Color32::from_rgb(0x0F, 0x47, 0x61), t.field, t);
        assert!(contrast(heading, t.field) >= 4.5);
        assert_ne!(heading, t.text, "keeps its hue");
        // Light theme: unchanged unless unreadable.
        let l = Tokens::for_dark(false);
        let blue = Color32::from_rgb(0x0F, 0x47, 0x61);
        assert_eq!(preview_color(blue, l.field, l), blue);
        assert_eq!(preview_color(Color32::WHITE, l.field, l), l.text);
    }

    #[test]
    fn menus_drop_separators_next_to_hidden_items() {
        let item = |label, command| MenuItem::Command {
            label,
            icon: None,
            command,
            check: None,
        };
        let items = vec![
            item("One", AppCommand::Bold),
            MenuItem::Separator,
            item("More Columns...", AppCommand::MoreColumns),
        ];
        let shown = shown_menu_items(&items, |i| {
            !matches!(
                i,
                MenuItem::Command {
                    command: AppCommand::MoreColumns,
                    ..
                }
            )
        });
        assert_eq!(shown.len(), 1, "no trailing separator");
        let items = vec![
            MenuItem::Separator,
            item("A", AppCommand::Bold),
            MenuItem::Separator,
            MenuItem::Separator,
            item("Hidden", AppCommand::MoreColumns),
            MenuItem::Separator,
            item("B", AppCommand::Italic),
        ];
        let shown = shown_menu_items(&items, |i| {
            !matches!(
                i,
                MenuItem::Command {
                    command: AppCommand::MoreColumns,
                    ..
                }
            )
        });
        assert_eq!(shown.len(), 3, "A | B");
        assert!(matches!(shown[1], MenuItem::Separator));
    }

    #[test]
    fn viewing_greys_out_the_formatting_launchers() {
        let mut s = RibbonState::default();
        for c in [
            AppCommand::FontDialog,
            AppCommand::ParagraphDialog,
            AppCommand::PageSetupDialog,
            AppCommand::Bold,
            AppCommand::Find,
        ] {
            assert!(command_enabled(&s, &c), "{c:?} while editing");
        }
        s.undo_label = Some("Typing".into());
        assert!(command_enabled(&s, &AppCommand::Undo));
        s.read_only = true;
        for c in [
            AppCommand::FontDialog,
            AppCommand::ParagraphDialog,
            AppCommand::PageSetupDialog,
            AppCommand::Bold,
            // Ctrl+K, Ctrl+H and the other dialogs that only lead to an edit.
            AppCommand::InsertLink,
            AppCommand::Replace,
            AppCommand::InsertTableDialog,
            AppCommand::SymbolDialog,
            AppCommand::CustomMargins,
            AppCommand::MorePaperSizes,
            AppCommand::LineSpacingOptions,
            AppCommand::Undo,
            AppCommand::Redo,
        ] {
            assert!(!command_enabled(&s, &c), "{c:?} while viewing");
        }
        for c in [
            AppCommand::Find,
            AppCommand::AdvancedFind,
            AppCommand::GoTo,
            AppCommand::ToggleTableGridlines,
        ] {
            assert!(command_enabled(&s, &c), "{c:?} while viewing");
        }
    }

    #[test]
    fn sizes_format_like_word() {
        assert_eq!(format_size(12.0), "12");
        assert_eq!(format_size(10.5), "10.5");
        assert_eq!(format_size(72.0), "72");
    }

    #[test]
    fn theme_font_names_map_to_tokens() {
        assert_eq!(theme_font_alias("Aptos (Body)"), "+Body");
        assert_eq!(theme_font_alias("aptos display (headings)"), "+Headings");
        assert_eq!(theme_font_alias("Carlito"), "Carlito");
    }

    #[test]
    fn context_switching_follows_word() {
        let mut r = RibbonUi::new();
        r.sync_context(ContextFlags {
            header_footer: true,
            ..ContextFlags::default()
        });
        assert_eq!(
            r.active_tab(),
            TabId::HeaderFooter,
            "editing a header opens its tab"
        );
        r.sync_context(ContextFlags::default());
        assert_eq!(
            r.active_tab(),
            TabId::Home,
            "leaving the header leaves its tab"
        );
        r.select_tab(TabId::Insert);
        r.sync_context(ContextFlags {
            table: true,
            ..ContextFlags::default()
        });
        assert_eq!(r.active_tab(), TabId::Insert, "tables do not steal the tab");
        r.select_tab(TabId::TableLayout);
        r.sync_context(ContextFlags::default());
        assert_eq!(r.active_tab(), TabId::Home);
    }

    #[test]
    fn collapse_and_focus_requests() {
        let mut r = RibbonUi::new();
        r.set_collapsed(true);
        assert!(r.is_collapsed() && !r.overlay_open());
        r.request_focus(FocusTarget::FontSize);
        assert!(
            r.overlay_open(),
            "focusing the font box shows the collapsed ribbon"
        );
        r.close_overlay();
        assert!(!r.overlay_open());
    }

    #[test]
    fn alt_letter_key_tips_show_their_tab() {
        use crate::keymap::{KeyTipKey, key_tip_char, key_tip_letter};
        assert_eq!(key_tip_letter(egui::Key::H), Some('H'));
        assert_eq!(key_tip_letter(egui::Key::Num1), None);
        assert_eq!(key_tip_letter(egui::Key::F1), None);
        assert_eq!(key_tip_char(egui::Key::Num1), Some('1'));
        assert_eq!(key_tip_char(egui::Key::F1), None);
        let mut r = RibbonUi::new();
        let state = RibbonState::default();
        let all = |_: &AppCommand| true;
        let mut out = Vec::new();
        for (letter, tab) in [
            ('N', TabId::Insert),
            ('P', TabId::Layout),
            ('S', TabId::References),
            ('R', TabId::Review),
            ('W', TabId::View),
            ('Y', TabId::Help),
            ('H', TabId::Home),
        ] {
            // Alt+letter shows the tab with its controls' KeyTips.
            let shown = r.key_tip(KeyTipKey::Chord(letter), &state, &all, &mut out);
            assert_eq!(shown, Some(true), "{letter}");
            assert_eq!(r.active_tab(), tab);
            r.key_tip(KeyTipKey::Dismiss, &state, &all, &mut out);
        }
        // A letter that is no tab's KeyTip changes nothing.
        assert_eq!(
            r.key_tip(KeyTipKey::Chord('A'), &state, &all, &mut out),
            None
        );
        assert_eq!(r.active_tab(), TabId::Home);
        assert!(!r.key_tips_showing());
        // Collapsed ribbon: the tab shows over the document.
        r.set_collapsed(true);
        r.key_tip(KeyTipKey::Chord('W'), &state, &all, &mut out);
        assert_eq!(r.active_tab(), TabId::View);
        assert!(r.overlay_open());
        assert!(out.is_empty());
    }
}
