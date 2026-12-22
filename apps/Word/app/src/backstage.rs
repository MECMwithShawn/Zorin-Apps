//! Backstage, the File tab (research/word-features.md §2): a coloured left rail with a back
//! arrow, Home / New / Open, then Info / Save / Save As / Print / Export / Close, and
//! Account / Options at the bottom. It replaces the window below the title bar; Esc or the
//! back arrow returns to the document.

use std::path::{Path, PathBuf};

use eframe::egui::{
    self, Align2, Color32, Id, Popup, PopupCloseBehavior, Rect, RichText, Sense, Shadow, Stroke,
    StrokeKind, Ui, pos2, vec2,
};

use crate::command::{
    AppCommand, BackstagePage, MarginPreset, Orientation, PaperSize, PrintRange, PrintSettings,
    PrintSides, SaveFormat, TemplateKind,
};
use crate::desktop::{Printer, greeting};
use crate::fonts;
use crate::host::{DocProperties, DocStatus, RibbonState};
use crate::icons::IconCache;
use crate::recent::{LocalDate, RecentEntry, RecentGroup, RecentList, describe_time, now_secs};
use crate::settings::{Settings, ThemeMode};
use crate::theme::Tokens;
use crate::ui_kit::{self, a11y_button, paint_state, text_width};

/// Requests Backstage makes of the shell, beyond plain commands.
#[derive(Clone, Debug, PartialEq)]
pub enum BackstageAction {
    Command(AppCommand),
    /// Store edited File > Info properties.
    SetProperties(DocProperties),
    PinRecent(PathBuf, bool),
    RemoveRecent(PathBuf),
    ClearUnpinnedRecent,
    CopyPath(PathBuf),
    OpenFolder(PathBuf),
    /// Save As into `folder` with `name` (no extension) and `format`; `None` folder means
    /// "Browse" (the file chooser).
    SaveAsIn {
        folder: Option<PathBuf>,
        name: String,
        format: SaveFormat,
    },
    /// (Re)load the printer list.
    RefreshPrinters,
    /// Open the AutoRecover folder ("Recover Unsaved Documents").
    RecoverUnsaved,
}

/// The printer list as Backstage Print shows it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PrinterList {
    #[default]
    NotLoaded,
    Loading,
    Loaded(Vec<Printer>),
}

/// What Backstage reads in one frame.
pub struct BackstageCx<'a> {
    pub tokens: &'a Tokens,
    pub icons: &'a mut IconCache,
    pub title: &'a str,
    pub path: Option<&'a Path>,
    pub dirty: bool,
    pub state: &'a RibbonState,
    pub status: &'a DocStatus,
    pub properties: DocProperties,
    pub recent: &'a RecentList,
    pub settings: &'a Settings,
    pub home_dir: &'a Path,
    pub documents_dir: PathBuf,
    /// Personal templates (File > New).
    pub templates: &'a [PathBuf],
    pub templates_dir: PathBuf,
    pub printers: &'a PrinterList,
    pub suggested_name: String,
    /// Page sizes in points (print preview).
    pub page_sizes: Vec<(f32, f32)>,
    pub supports: &'a dyn Fn(&AppCommand) -> bool,
    pub out: &'a mut Vec<BackstageAction>,
}

impl BackstageCx<'_> {
    fn command(&mut self, c: AppCommand) {
        self.out.push(BackstageAction::Command(c));
    }
}

/// Backstage state (open page and the fields it edits).
pub struct Backstage {
    pub page: BackstagePage,
    save_name: String,
    save_format: SaveFormat,
    save_folder: Option<PathBuf>,
    print: PrintSettings,
    print_paper: PaperSize,
    print_margins: MarginPreset,
    pages_text: String,
    props: Option<DocProperties>,
    open_pinned_only: bool,
    /// Print preview: the page shown (0-based).
    preview_index: usize,
    /// The preview page to paint this frame: (page, page rect, clip), drawn by the
    /// document host after Backstage (see [`Backstage::take_preview`]).
    preview: Option<(usize, Rect, Rect)>,
    /// Backstage's Tab stops as last drawn, in order ([`Backstage::tab_ring`]).
    tab_ring: Vec<Id>,
    /// Word's KeyTips show on the rail (after Alt, F, or Alt in Backstage).
    key_tips: bool,
}

impl Default for Backstage {
    fn default() -> Self {
        Self {
            page: BackstagePage::Home,
            save_name: String::new(),
            save_format: SaveFormat::Docx,
            save_folder: None,
            print: PrintSettings::default(),
            print_paper: PaperSize::Letter,
            print_margins: MarginPreset::Normal,
            pages_text: String::new(),
            props: None,
            open_pinned_only: false,
            preview_index: 0,
            preview: None,
            tab_ring: Vec::new(),
            key_tips: false,
        }
    }
}

const RAIL_WIDTH: f32 = 196.0;

impl Backstage {
    /// Open on `page`, resetting per-visit fields.
    pub fn open(&mut self, page: BackstagePage, suggested_name: &str) {
        self.key_tips = false;
        self.page = page;
        self.save_name = suggested_name.to_owned();
        self.props = None;
        self.preview_index = 0;
    }

    /// The print preview page to paint over Backstage this frame, if Print is showing:
    /// (page index, page rectangle, clip rectangle).
    pub fn take_preview(&mut self) -> Option<(usize, Rect, Rect)> {
        self.preview.take()
    }

    /// Show or hide the rail's KeyTips (Alt, F shows them as Backstage opens).
    pub fn show_key_tips(&mut self, on: bool) {
        self.key_tips = on;
    }

    /// Whether the rail's KeyTips show.
    pub fn key_tips_showing(&self) -> bool {
        self.key_tips
    }

    /// One KeyTip key while Backstage has the keyboard ([`crate::keymap::KeyTips::filter`]):
    /// a lone Alt shows or hides the rail's KeyTips, a letter picks a rail entry (I Info,
    /// A Save As, P Print, C Close ...), Esc or another key puts them away. Returns
    /// whether they show after it and a command the pick runs (Save, Close, Options);
    /// `None` for an Alt+letter chord that names no entry.
    pub fn key_tip(
        &mut self,
        key: crate::keymap::KeyTipKey,
        supports: &dyn Fn(&AppCommand) -> bool,
    ) -> Option<(bool, Option<AppCommand>)> {
        use crate::keymap::KeyTipKey;
        let mut run = None;
        match key {
            KeyTipKey::Alt => self.key_tips = !self.key_tips,
            KeyTipKey::Back | KeyTipKey::Dismiss => self.key_tips = false,
            KeyTipKey::Chord(c) => {
                let entry = rail_entries()
                    .into_iter()
                    .find(|e| e.tip == c.to_string())?;
                run = self.pick(entry, supports);
            }
            KeyTipKey::Tip(c) => {
                if self.key_tips
                    && let Some(entry) = rail_entries().into_iter().find(|e| e.tip == c.to_string())
                {
                    run = self.pick(entry, supports);
                }
            }
        }
        Some((self.key_tips, run))
    }

    /// Pick a rail entry from the keyboard: a page shows, an action runs.
    fn pick(
        &mut self,
        entry: RailEntry,
        supports: &dyn Fn(&AppCommand) -> bool,
    ) -> Option<AppCommand> {
        match entry.action {
            AppCommand::ShowBackstage(p) => {
                self.key_tips = false;
                self.page = p;
                self.props = None;
                None
            }
            other if supports(&other) => {
                self.key_tips = false;
                Some(other)
            }
            // Not offered in this window: the KeyTips stay up (Word ignores the key).
            _ => None,
        }
    }

    /// Backstage's Tab stops as last drawn (the back arrow, the rail, then the page), so
    /// Tab and Shift+Tab go round them and never on to the title bar (Word).
    pub fn tab_ring(&self) -> &[Id] {
        &self.tab_ring
    }

    /// Paint Backstage into `ui`'s rect.
    pub fn show(&mut self, ui: &mut Ui, cx: &mut BackstageCx) {
        let t = cx.tokens;
        let rect = ui.max_rect();
        ui.painter().rect_filled(rect, 0.0, t.ribbon);
        let rail = Rect::from_min_size(rect.min, vec2(RAIL_WIDTH, rect.height()));
        self.rail(ui, rail, cx);
        let content = Rect::from_min_max(pos2(rail.right(), rect.top()), rect.max);
        let mut child =
            ui.new_child(egui::UiBuilder::new().max_rect(content.shrink2(vec2(36.0, 24.0))));
        egui::ScrollArea::vertical()
            .id_salt(("backstage", self.page.label()))
            .auto_shrink(false)
            .show(&mut child, |ui| match self.page {
                BackstagePage::Home => self.home(ui, cx),
                BackstagePage::New => self.new_page(ui, cx),
                BackstagePage::Open => self.open_page(ui, cx),
                BackstagePage::Info => self.info(ui, cx),
                BackstagePage::SaveAs => self.save_as(ui, cx),
                BackstagePage::Print => self.print_page(ui, cx),
                BackstagePage::Export => self.export(ui, cx),
                BackstagePage::Account => self.account(ui, cx),
            });
        self.tab_ring = ui_kit::focusable_in(ui.ctx(), ui.layer_id(), rect.shrink(1.0));
    }

    fn rail(&mut self, ui: &mut Ui, rail: Rect, cx: &mut BackstageCx) {
        let t = cx.tokens;
        ui.painter().rect_filled(rail, 0.0, t.backstage_nav);
        let fg = Color32::WHITE;
        let mut y = rail.top() + 12.0;
        // Back arrow.
        let back = Rect::from_min_size(pos2(rail.left() + 12.0, y), vec2(36.0, 36.0));
        let resp = ui.interact(back, Id::new("backstage.back"), Sense::click());
        if resp.hovered() {
            ui.painter()
                .circle_filled(back.center(), 18.0, t.backstage_nav_hover);
        }
        ui.painter()
            .circle_stroke(back.center(), 15.0, Stroke::new(1.2, fg));
        cx.icons.paint(ui, back, "arrow_left", 18.0, fg, fg);
        ui_kit::focus_ring_colored(ui, &resp, back.expand(1.0), fg);
        a11y_button(&resp, "Back", true);
        if resp.on_hover_text("Back (Esc)").clicked() {
            cx.command(AppCommand::CloseBackstage);
        }
        y = back.bottom() + 16.0;

        enum Entry {
            Page(BackstagePage, Option<&'static str>),
            Action(&'static str, AppCommand),
            Gap,
        }
        let top = [
            Entry::Page(BackstagePage::Home, Some("home")),
            Entry::Page(BackstagePage::New, Some("document_add")),
            Entry::Page(BackstagePage::Open, Some("folder_open")),
            Entry::Gap,
            Entry::Page(BackstagePage::Info, None),
            Entry::Action("Save", AppCommand::Save),
            Entry::Page(BackstagePage::SaveAs, None),
            Entry::Page(BackstagePage::Print, None),
            Entry::Page(BackstagePage::Export, None),
            Entry::Action("Close", AppCommand::CloseDocument),
        ];
        let bottom = [
            Entry::Page(BackstagePage::Account, None),
            Entry::Action("Options", AppCommand::Options),
        ];
        let draw =
            |this: &mut Self, ui: &mut Ui, cx: &mut BackstageCx, entry: &Entry, y: &mut f32| {
                let (label, icon, selected, action): (&str, Option<&str>, bool, AppCommand) =
                    match entry {
                        Entry::Gap => {
                            ui.painter().hline(
                                (rail.left() + 16.0)..=(rail.right() - 16.0),
                                *y + 6.0,
                                Stroke::new(1.0, Color32::from_white_alpha(60)),
                            );
                            *y += 13.0;
                            return;
                        }
                        Entry::Page(p, icon) => (
                            p.label(),
                            *icon,
                            this.page == *p,
                            AppCommand::ShowBackstage(*p),
                        ),
                        Entry::Action(label, c) => (*label, None, false, c.clone()),
                    };
                if !(cx.supports)(&action) && !matches!(action, AppCommand::ShowBackstage(_)) {
                    return;
                }
                let r = Rect::from_min_size(pos2(rail.left(), *y), vec2(rail.width(), 40.0));
                let resp = ui.interact(r, Id::new(("backstage.rail", label)), Sense::click());
                if selected {
                    ui.painter().rect_filled(r, 0.0, t.backstage_nav_checked);
                    ui.painter().rect_filled(
                        Rect::from_min_size(r.min, vec2(4.0, r.height())),
                        0.0,
                        fg,
                    );
                } else if resp.hovered() {
                    ui.painter().rect_filled(r, 0.0, t.backstage_nav_hover);
                }
                let mut x = r.left() + 22.0;
                if let Some(icon) = icon {
                    cx.icons.paint(
                        ui,
                        Rect::from_min_size(pos2(x, r.center().y - 10.0), vec2(20.0, 20.0)),
                        icon,
                        20.0,
                        fg,
                        fg,
                    );
                    x += 30.0;
                }
                ui.painter().text(
                    pos2(x, r.center().y),
                    Align2::LEFT_CENTER,
                    label,
                    if selected {
                        fonts::semibold(14.0)
                    } else {
                        fonts::ui(14.0)
                    },
                    fg,
                );
                ui_kit::focus_ring_colored(ui, &resp, r.shrink(2.0), fg);
                if this.key_tips
                    && let Some(tip) = rail_tip(label)
                {
                    crate::ribbon::paint_key_tip(
                        ui,
                        Rect::from_min_size(pos2(r.left() + 4.0, r.top()), vec2(14.0, 24.0)),
                        tip,
                        t,
                    );
                }
                a11y_button(&resp, label, true);
                if resp.clicked() {
                    match action {
                        AppCommand::ShowBackstage(p) => {
                            this.page = p;
                            this.props = None;
                        }
                        other => cx.command(other),
                    }
                }
                *y += 40.0;
            };
        for e in &top {
            draw(self, ui, cx, e, &mut y);
        }
        let mut yb = rail.bottom() - 8.0 - 40.0 * bottom.len() as f32;
        for e in &bottom {
            draw(self, ui, cx, e, &mut yb);
        }
    }

    // ----- Home ------------------------------------------------------------------------

    fn home(&mut self, ui: &mut Ui, cx: &mut BackstageCx) {
        let t = cx.tokens;
        let now = LocalDate::from_unix(now_secs());
        heading(ui, t, greeting(now.hour));
        ui.add_space(16.0);
        ui.label(
            RichText::new("New")
                .font(fonts::semibold(14.0))
                .color(t.text),
        );
        ui.add_space(8.0);
        self.template_tiles(ui, cx);
        ui.add_space(26.0);
        ui.horizontal(|ui| {
            for (label, pinned) in [("Recent", false), ("Pinned", true)] {
                let selected = self.open_pinned_only == pinned;
                let font = if selected {
                    fonts::semibold(14.0)
                } else {
                    fonts::ui(14.0)
                };
                let w = text_width(ui, label, font.clone()) + 16.0;
                let (r, resp) = ui.allocate_exact_size(vec2(w, 30.0), Sense::click());
                ui.painter()
                    .text(r.center(), Align2::CENTER_CENTER, label, font, t.text);
                if selected {
                    ui.painter().rect_filled(
                        Rect::from_center_size(
                            pos2(r.center().x, r.bottom() - 2.0),
                            vec2(w - 12.0, 3.0),
                        ),
                        1.5,
                        t.accent,
                    );
                }
                ui_kit::focus_ring_if(ui, &resp, r, t);
                a11y_button(&resp, label, true);
                if resp.clicked() {
                    self.open_pinned_only = pinned;
                }
            }
        });
        ui.add_space(4.0);
        let pinned_only = self.open_pinned_only;
        let entries: Vec<RecentEntry> = cx
            .recent
            .entries()
            .iter()
            .filter(|e| !pinned_only || e.pinned)
            .take(12)
            .cloned()
            .collect();
        recent_table(ui, cx, &entries, false);
        ui.add_space(10.0);
        if link(ui, t, "More documents \u{2192}").clicked() {
            self.page = BackstagePage::Open;
        }
    }

    fn template_tiles(&mut self, ui: &mut Ui, cx: &mut BackstageCx) {
        let t = cx.tokens;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 18.0;
            for template in [TemplateKind::Blank, TemplateKind::SingleSpaced] {
                ui.vertical(|ui| {
                    let (r, resp) = ui.allocate_exact_size(vec2(132.0, 170.0), Sense::click());
                    let page = r.shrink(4.0);
                    let shadow = Shadow {
                        offset: [0, 1],
                        blur: 6,
                        spread: 0,
                        color: t.page_shadow,
                    };
                    ui.painter().add(shadow.as_shape(page, 2.0));
                    ui.painter().rect_filled(page, 2.0, Color32::WHITE);
                    let border = if resp.hovered() || resp.has_focus() {
                        Stroke::new(2.0, t.accent)
                    } else {
                        Stroke::new(1.0, t.panel_border)
                    };
                    ui_kit::focus_ring_if(ui, &resp, r, t);
                    ui.painter()
                        .rect_stroke(page, 2.0, border, StrokeKind::Outside);
                    if template == TemplateKind::SingleSpaced {
                        let grey = Color32::from_gray(0xC8);
                        for i in 0..9 {
                            let y = page.top() + 26.0 + i as f32 * 9.0;
                            let w = if i % 4 == 3 {
                                50.0
                            } else {
                                page.width() - 36.0
                            };
                            ui.painter().hline(
                                (page.left() + 18.0)..=(page.left() + 18.0 + w),
                                y,
                                Stroke::new(2.0, grey),
                            );
                        }
                    }
                    a11y_button(&resp, template.label(), true);
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(template.label())
                            .font(fonts::ui(12.5))
                            .color(t.text),
                    );
                    if resp.clicked() {
                        cx.command(AppCommand::NewFromTemplate(template));
                    }
                });
            }
        });
    }

    // ----- New -------------------------------------------------------------------------

    fn new_page(&mut self, ui: &mut Ui, cx: &mut BackstageCx) {
        heading(ui, cx.tokens, "New");
        ui.add_space(20.0);
        self.template_tiles(ui, cx);
        ui.add_space(22.0);
        let t = cx.tokens;
        ui.label(
            RichText::new("Personal")
                .font(fonts::semibold(14.0))
                .color(t.text),
        );
        ui.add_space(8.0);
        if cx.templates.is_empty() {
            ui.label(
                RichText::new(format!(
                    "Save a document as a Word Template (.dotx) in {} and it appears here.",
                    cx.templates_dir.display()
                ))
                .font(fonts::ui(12.5))
                .color(t.muted),
            );
            return;
        }
        let templates = cx.templates.to_vec();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(18.0, 12.0);
            for path in templates {
                let name = path
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                ui.vertical(|ui| {
                    ui.set_width(132.0);
                    let (r, resp) = ui.allocate_exact_size(vec2(132.0, 170.0), Sense::click());
                    let page = r.shrink(4.0);
                    let shadow = Shadow {
                        offset: [0, 1],
                        blur: 6,
                        spread: 0,
                        color: t.page_shadow,
                    };
                    ui.painter().add(shadow.as_shape(page, 2.0));
                    ui.painter().rect_filled(page, 2.0, Color32::WHITE);
                    let border = if resp.hovered() || resp.has_focus() {
                        Stroke::new(2.0, t.accent)
                    } else {
                        Stroke::new(1.0, t.panel_border)
                    };
                    ui_kit::focus_ring_if(ui, &resp, r, t);
                    ui.painter()
                        .rect_stroke(page, 2.0, border, StrokeKind::Outside);
                    // A heading bar and a few text lines.
                    ui.painter().rect_filled(
                        Rect::from_min_size(page.min + vec2(18.0, 22.0), vec2(60.0, 8.0)),
                        1.0,
                        t.accent,
                    );
                    for i in 0..6 {
                        let y = page.top() + 46.0 + i as f32 * 10.0;
                        let w = if i % 3 == 2 {
                            48.0
                        } else {
                            page.width() - 36.0
                        };
                        ui.painter().hline(
                            (page.left() + 18.0)..=(page.left() + 18.0 + w),
                            y,
                            Stroke::new(2.0, Color32::from_gray(0xC8)),
                        );
                    }
                    a11y_button(&resp, &name, true);
                    ui.add_space(4.0);
                    ui.add(
                        egui::Label::new(RichText::new(&name).font(fonts::ui(12.5)).color(t.text))
                            .truncate(),
                    );
                    if resp.on_hover_text(path.display().to_string()).clicked() {
                        cx.command(AppCommand::NewFromTemplateFile(path.clone()));
                    }
                });
            }
        });
    }

    // ----- Open ------------------------------------------------------------------------

    fn open_page(&mut self, ui: &mut Ui, cx: &mut BackstageCx) {
        let t = cx.tokens;
        heading(ui, t, "Open");
        ui.add_space(18.0);
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(210.0);
                place_row(ui, cx.icons, t, "history", "Recent", true);
                if place_row(ui, cx.icons, t, "folder_open", "Browse", false).clicked() {
                    cx.command(AppCommand::OpenFileDialog);
                }
            });
            ui.add_space(24.0);
            ui.vertical(|ui| {
                ui.set_min_width(ui.available_width().max(320.0));
                let now = now_secs();
                let mut current: Option<RecentGroup> = None;
                let entries = cx.recent.entries().to_vec();
                if entries.is_empty() {
                    ui.label(RichText::new("You haven't opened any files recently. Click Browse to look for a file.").font(fonts::ui(13.0)).color(t.muted));
                }
                for entry in &entries {
                    let group = RecentGroup::classify(entry, now);
                    if current != Some(group) {
                        ui.add_space(10.0);
                        ui.label(RichText::new(group.label()).font(fonts::semibold(13.0)).color(t.text));
                        ui.add_space(2.0);
                        current = Some(group);
                    }
                    recent_row(ui, cx, entry, true);
                }
                ui.add_space(16.0);
                if link(ui, t, "Recover Unsaved Documents").clicked() {
                    cx.out.push(BackstageAction::RecoverUnsaved);
                }
            });
        });
    }

    // ----- Info ------------------------------------------------------------------------

    fn info(&mut self, ui: &mut Ui, cx: &mut BackstageCx) {
        let t = cx.tokens;
        heading(ui, t, "Info");
        ui.add_space(6.0);
        ui.label(RichText::new(cx.title).font(fonts::ui(15.0)).color(t.text));
        match cx.path {
            Some(path) => {
                ui.label(
                    RichText::new(path.display().to_string())
                        .font(fonts::ui(12.0))
                        .color(t.muted),
                );
                ui.horizontal(|ui| {
                    if link(ui, t, "Open file location").clicked() {
                        cx.out.push(BackstageAction::OpenFolder(path.to_path_buf()));
                    }
                    if link(ui, t, "Copy path").clicked() {
                        cx.out.push(BackstageAction::CopyPath(path.to_path_buf()));
                    }
                });
            }
            None => {
                ui.label(
                    RichText::new("This document hasn't been saved yet.")
                        .font(fonts::ui(12.0))
                        .color(t.muted),
                );
            }
        }
        ui.add_space(16.0);
        let props = self.props.get_or_insert_with(|| cx.properties.clone());
        let mut changed = false;
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(380.0);
                info_tile(
                    ui,
                    cx.icons,
                    t,
                    "history",
                    "Manage Document",
                    "Recover unsaved changes from AutoRecover snapshots.",
                );
                if ui_kit::secondary_button(ui, t, "Recover Unsaved Documents", 220.0).clicked() {
                    cx.out.push(BackstageAction::RecoverUnsaved);
                }
            });
            ui.add_space(30.0);
            ui.vertical(|ui| {
                ui.set_width(320.0);
                ui.label(
                    RichText::new("Properties")
                        .font(fonts::semibold(15.0))
                        .color(t.text),
                );
                ui.add_space(6.0);
                let size = props
                    .size_bytes
                    .map_or_else(|| "Not saved yet".to_owned(), human_size);
                prop_row(ui, t, "Size", &size);
                prop_row(ui, t, "Pages", &cx.status.pages.to_string());
                prop_row(
                    ui,
                    t,
                    "Words",
                    &crate::statusbar::thousands(cx.status.words),
                );
                prop_row(
                    ui,
                    t,
                    "Total Editing Time",
                    &format!("{} Minutes", props.total_editing_minutes),
                );
                changed |= prop_edit(ui, t, "Title", &mut props.title, "Add a title");
                changed |= prop_edit(ui, t, "Tags", &mut props.tags, "Add a tag");
                changed |= prop_edit(ui, t, "Comments", &mut props.comments, "Add comments");
                ui.add_space(10.0);
                ui.label(
                    RichText::new("Related Dates")
                        .font(fonts::semibold(13.0))
                        .color(t.text),
                );
                let now = now_secs();
                let modified = info_date(props.modified.as_deref(), now);
                prop_row(ui, t, "Last Modified", &modified);
                let created = info_date(props.created.as_deref(), now);
                prop_row(ui, t, "Created", &created);
                ui.add_space(10.0);
                ui.label(
                    RichText::new("Related People")
                        .font(fonts::semibold(13.0))
                        .color(t.text),
                );
                changed |= prop_edit(ui, t, "Author", &mut props.author, &cx.settings.user_name);
                prop_row(
                    ui,
                    t,
                    "Last Modified By",
                    if props.last_modified_by.is_empty() {
                        "-"
                    } else {
                        &props.last_modified_by
                    },
                );
            });
        });
        if changed {
            cx.out.push(BackstageAction::SetProperties(props.clone()));
        }
    }

    // ----- Save As ---------------------------------------------------------------------

    fn save_as(&mut self, ui: &mut Ui, cx: &mut BackstageCx) {
        let t = cx.tokens;
        heading(ui, t, "Save As");
        ui.add_space(18.0);
        if self.save_name.is_empty() {
            self.save_name = cx.suggested_name.clone();
        }
        let default_folder = cx
            .settings
            .save
            .default_local_folder
            .clone()
            .unwrap_or_else(|| cx.documents_dir.clone());
        let folder = self.save_folder.clone().unwrap_or(default_folder.clone());
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(210.0);
                if place_row(
                    ui,
                    cx.icons,
                    t,
                    "folder",
                    "This PC",
                    self.save_folder.is_none(),
                )
                .clicked()
                {
                    self.save_folder = None;
                }
                if place_row(ui, cx.icons, t, "folder_open", "Browse", false).clicked() {
                    cx.out.push(BackstageAction::SaveAsIn {
                        folder: None,
                        name: self.save_name.clone(),
                        format: self.save_format,
                    });
                }
            });
            ui.add_space(24.0);
            ui.vertical(|ui| {
                ui.set_width(ui.available_width().clamp(320.0, 560.0));
                ui.label(
                    RichText::new(display_folder(&folder, cx.home_dir))
                        .font(fonts::semibold(13.0))
                        .color(t.text),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let edit = egui::TextEdit::singleline(&mut self.save_name)
                        .font(fonts::ui(13.0))
                        .desired_width(280.0)
                        .hint_text("Enter file name here");
                    ui.add(edit).widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, "File name")
                    });
                    let ext_label = self.save_format.label();
                    egui::ComboBox::from_id_salt("backstage.saveas.type")
                        .selected_text(ext_label)
                        .width(200.0)
                        .show_ui(ui, |ui| {
                            for f in SaveFormat::ALL {
                                ui.selectable_value(&mut self.save_format, f, f.label());
                            }
                        });
                });
                ui.add_space(10.0);
                let name_ok = !self.save_name.trim().is_empty() && !self.save_name.contains('/');
                ui.add_enabled_ui(name_ok, |ui| {
                    if ui_kit::primary_button(ui, t, "Save", 90.0).clicked() {
                        cx.out.push(BackstageAction::SaveAsIn {
                            folder: Some(folder.clone()),
                            name: self.save_name.trim().to_owned(),
                            format: self.save_format,
                        });
                    }
                });
                // Recent folders from the Recent list.
                let mut folders: Vec<PathBuf> = Vec::new();
                for e in cx.recent.entries() {
                    if let Some(p) = e.path.parent()
                        && !folders.iter().any(|f| f == p)
                    {
                        folders.push(p.to_path_buf());
                    }
                }
                if !folders.is_empty() {
                    ui.add_space(18.0);
                    ui.label(
                        RichText::new("Recent folders")
                            .font(fonts::semibold(13.0))
                            .color(t.text),
                    );
                    for f in folders.into_iter().take(8) {
                        let selected = self.save_folder.as_deref() == Some(f.as_path());
                        if place_row(
                            ui,
                            cx.icons,
                            t,
                            "folder",
                            &display_folder(&f, cx.home_dir),
                            selected,
                        )
                        .clicked()
                        {
                            self.save_folder = Some(f);
                        }
                    }
                }
            });
        });
    }

    // ----- Print -----------------------------------------------------------------------

    fn print_page(&mut self, ui: &mut Ui, cx: &mut BackstageCx) {
        let t = cx.tokens;
        if *cx.printers == PrinterList::NotLoaded {
            cx.out.push(BackstageAction::RefreshPrinters);
        }
        heading(ui, t, "Print");
        ui.add_space(14.0);
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(300.0);
                ui.horizontal(|ui| {
                    let (r, resp) = ui.allocate_exact_size(vec2(84.0, 84.0), Sense::click());
                    let fill = if resp.is_pointer_button_down_on() {
                        t.pressed
                    } else if resp.hovered() {
                        t.hover
                    } else {
                        t.panel
                    };
                    ui.painter().rect_filled(r, 6.0, fill);
                    ui.painter().rect_stroke(
                        r,
                        6.0,
                        Stroke::new(1.0, t.panel_border),
                        StrokeKind::Inside,
                    );
                    ui_kit::focus_ring_if(ui, &resp, r, t);
                    cx.icons.paint(
                        ui,
                        Rect::from_center_size(r.center() - vec2(0.0, 10.0), vec2(36.0, 36.0)),
                        "print",
                        36.0,
                        t.text,
                        t.accent,
                    );
                    ui.painter().text(
                        pos2(r.center().x, r.bottom() - 16.0),
                        Align2::CENTER_CENTER,
                        "Print",
                        fonts::semibold(13.0),
                        t.text,
                    );
                    a11y_button(&resp, "Print", true);
                    let printers = match cx.printers {
                        PrinterList::Loaded(p) => p.clone(),
                        _ => Vec::new(),
                    };
                    if resp.clicked() {
                        let mut settings = self.print.clone();
                        settings.range = if self.pages_text.trim().is_empty() {
                            settings.range.clone()
                        } else {
                            PrintRange::Custom(self.pages_text.trim().to_owned())
                        };
                        if settings.printer.is_none() {
                            settings.printer = printers
                                .iter()
                                .find(|p| p.is_default)
                                .or(printers.first())
                                .map(|p| p.name.clone());
                        }
                        cx.command(AppCommand::PrintDocument(settings));
                    }
                    ui.add_space(12.0);
                    ui.vertical(|ui| {
                        ui.add_space(20.0);
                        ui.label(RichText::new("Copies:").font(fonts::ui(13.0)).color(t.text));
                        ui.add(
                            egui::DragValue::new(&mut self.print.copies)
                                .range(1..=999)
                                .speed(0.1),
                        );
                    });
                });
                ui.add_space(14.0);
                ui.label(
                    RichText::new("Printer")
                        .font(fonts::semibold(14.0))
                        .color(t.text),
                );
                match cx.printers {
                    PrinterList::NotLoaded | PrinterList::Loading => {
                        ui.label(
                            RichText::new("Looking for printers...")
                                .font(fonts::ui(12.5))
                                .color(t.muted),
                        );
                    }
                    PrinterList::Loaded(list) if list.is_empty() => {
                        ui.label(
                            RichText::new("No printers installed")
                                .font(fonts::ui(13.0))
                                .color(t.text),
                        );
                        ui.label(
                            RichText::new(
                                "Add a printer in Settings, or save the document as a PDF.",
                            )
                            .font(fonts::ui(12.0))
                            .color(t.muted),
                        );
                        if link(ui, t, "Export to PDF instead").clicked() {
                            cx.command(AppCommand::ExportPdf);
                        }
                    }
                    PrinterList::Loaded(list) => {
                        let current = self
                            .print
                            .printer
                            .clone()
                            .or_else(|| list.iter().find(|p| p.is_default).map(|p| p.name.clone()))
                            .unwrap_or_default();
                        egui::ComboBox::from_id_salt("backstage.print.printer")
                            .selected_text(&current)
                            .width(280.0)
                            .show_ui(ui, |ui| {
                                for p in list {
                                    let label = if p.is_default {
                                        format!("{} (default)", p.name)
                                    } else {
                                        p.name.clone()
                                    };
                                    if ui.selectable_label(current == p.name, label).clicked() {
                                        self.print.printer = Some(p.name.clone());
                                    }
                                }
                            });
                    }
                }
                if link(ui, t, "Refresh printers").clicked() {
                    cx.out.push(BackstageAction::RefreshPrinters);
                }
                ui.add_space(14.0);
                ui.label(
                    RichText::new("Settings")
                        .font(fonts::semibold(14.0))
                        .color(t.text),
                );
                ui.add_space(4.0);
                let range_label = match &self.print.range {
                    PrintRange::All => "Print All Pages",
                    PrintRange::Selection => "Print Selection",
                    PrintRange::CurrentPage => "Print Current Page",
                    PrintRange::Custom(_) => "Custom Print",
                };
                egui::ComboBox::from_id_salt("backstage.print.range")
                    .selected_text(range_label)
                    .width(280.0)
                    .show_ui(ui, |ui| {
                        for (r, l) in [
                            (PrintRange::All, "Print All Pages"),
                            (PrintRange::Selection, "Print Selection"),
                            (PrintRange::CurrentPage, "Print Current Page"),
                            (PrintRange::Custom(String::new()), "Custom Print"),
                        ] {
                            let selected = std::mem::discriminant(&self.print.range)
                                == std::mem::discriminant(&r);
                            if ui.selectable_label(selected, l).clicked() {
                                self.print.range = r;
                            }
                        }
                    });
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Pages:").font(fonts::ui(12.5)).color(t.text));
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut self.pages_text)
                            .desired_width(200.0)
                            .hint_text("e.g. 1-3, 5"),
                    );
                    if resp.changed() && !self.pages_text.trim().is_empty() {
                        self.print.range = PrintRange::Custom(self.pages_text.trim().to_owned());
                    }
                });
                let sides_label = match self.print.sides {
                    PrintSides::OneSided => "Print One Sided",
                    PrintSides::BothSidesLongEdge => "Print on Both Sides (long edge)",
                    PrintSides::BothSidesShortEdge => "Print on Both Sides (short edge)",
                };
                egui::ComboBox::from_id_salt("backstage.print.sides")
                    .selected_text(sides_label)
                    .width(280.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut self.print.sides,
                            PrintSides::OneSided,
                            "Print One Sided",
                        );
                        ui.selectable_value(
                            &mut self.print.sides,
                            PrintSides::BothSidesLongEdge,
                            "Print on Both Sides (long edge)",
                        );
                        ui.selectable_value(
                            &mut self.print.sides,
                            PrintSides::BothSidesShortEdge,
                            "Print on Both Sides (short edge)",
                        );
                    });
                egui::ComboBox::from_id_salt("backstage.print.collate")
                    .selected_text(if self.print.collated {
                        "Collated  1,2,3  1,2,3"
                    } else {
                        "Uncollated  1,1,1  2,2,2"
                    })
                    .width(280.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut self.print.collated,
                            true,
                            "Collated  1,2,3  1,2,3",
                        );
                        ui.selectable_value(
                            &mut self.print.collated,
                            false,
                            "Uncollated  1,1,1  2,2,2",
                        );
                    });
                egui::ComboBox::from_id_salt("backstage.print.orientation")
                    .selected_text(if self.print.orientation == Orientation::Portrait {
                        "Portrait Orientation"
                    } else {
                        "Landscape Orientation"
                    })
                    .width(280.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut self.print.orientation,
                            Orientation::Portrait,
                            "Portrait Orientation",
                        );
                        ui.selectable_value(
                            &mut self.print.orientation,
                            Orientation::Landscape,
                            "Landscape Orientation",
                        );
                    });
                egui::ComboBox::from_id_salt("backstage.print.paper")
                    .selected_text(format!(
                        "{} {}",
                        self.print_paper.label(),
                        self.print_paper.dimensions_label()
                    ))
                    .width(280.0)
                    .show_ui(ui, |ui| {
                        for p in PaperSize::ALL {
                            ui.selectable_value(
                                &mut self.print_paper,
                                p,
                                format!("{} {}", p.label(), p.dimensions_label()),
                            );
                        }
                    });
                egui::ComboBox::from_id_salt("backstage.print.margins")
                    .selected_text(format!("{} Margins", self.print_margins.label()))
                    .width(280.0)
                    .show_ui(ui, |ui| {
                        for m in MarginPreset::ALL {
                            ui.selectable_value(
                                &mut self.print_margins,
                                m,
                                format!("{} Margins", m.label()),
                            );
                        }
                    });
                egui::ComboBox::from_id_salt("backstage.print.pps")
                    .selected_text(format!(
                        "{} Page{} Per Sheet",
                        self.print.pages_per_sheet,
                        if self.print.pages_per_sheet == 1 {
                            ""
                        } else {
                            "s"
                        }
                    ))
                    .width(280.0)
                    .show_ui(ui, |ui| {
                        for n in [1u8, 2, 4, 6, 8, 16] {
                            ui.selectable_value(
                                &mut self.print.pages_per_sheet,
                                n,
                                format!("{n} Page{} Per Sheet", if n == 1 { "" } else { "s" }),
                            );
                        }
                    });
                ui.add_space(6.0);
                if link(ui, t, "Page Setup").clicked() {
                    cx.command(AppCommand::PageSetupDialog);
                }
            });
            ui.add_space(30.0);
            // Preview: one page at fit size, drawn by the document host; the arrows page
            // through the document as in Word.
            ui.vertical(|ui| {
                let pages = cx.page_sizes.len().max(1);
                self.preview_index = self.preview_index.min(pages - 1);
                let avail = ui.available_width().max(260.0);
                let (pw, ph) = cx
                    .page_sizes
                    .get(self.preview_index)
                    .copied()
                    .filter(|(w, h)| *w > 0.0 && *h > 0.0)
                    .unwrap_or(cx.state.page.size);
                let h = 520.0f32.min(ui.available_height().max(380.0) - 40.0);
                let scale = (h / ph).min((avail - 40.0) / pw);
                let size = vec2(pw * scale, ph * scale);
                let (area, _) = ui.allocate_exact_size(vec2(avail, size.y + 20.0), Sense::hover());
                ui.painter().rect_filled(area, 4.0, t.canvas);
                let page = Rect::from_center_size(area.center(), size);
                let shadow = Shadow {
                    offset: [0, 1],
                    blur: 8,
                    spread: 0,
                    color: t.page_shadow,
                };
                ui.painter().add(shadow.as_shape(page, 0.0));
                ui.painter().rect_filled(page, 0.0, Color32::WHITE);
                if !cx.page_sizes.is_empty() {
                    self.preview = Some((self.preview_index, page, area.intersect(ui.clip_rect())));
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add_space((avail / 2.0 - 70.0).max(0.0));
                    let prev = ui
                        .add_enabled(
                            self.preview_index > 0,
                            egui::Button::new("\u{25C0}").frame(false),
                        )
                        .on_hover_text("Previous Page");
                    ui_kit::focus_ring_if(ui, &prev, prev.rect, t);
                    if prev.clicked() {
                        self.preview_index -= 1;
                    }
                    ui.label(
                        RichText::new(format!("{} of {}", self.preview_index + 1, pages))
                            .font(fonts::ui(12.5))
                            .color(t.text),
                    );
                    let next = ui
                        .add_enabled(
                            self.preview_index + 1 < pages,
                            egui::Button::new("\u{25B6}").frame(false),
                        )
                        .on_hover_text("Next Page");
                    ui_kit::focus_ring_if(ui, &next, next.rect, t);
                    if next.clicked() {
                        self.preview_index += 1;
                    }
                });
            });
        });
    }

    // ----- Export ----------------------------------------------------------------------

    fn export(&mut self, ui: &mut Ui, cx: &mut BackstageCx) {
        let t = cx.tokens;
        heading(ui, t, "Export");
        ui.add_space(18.0);
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(250.0);
                place_row(ui, cx.icons, t, "document_pdf", "Create PDF Document", true);
            });
            ui.add_space(24.0);
            ui.vertical(|ui| {
                ui.set_width(420.0);
                ui.label(
                    RichText::new("Create a PDF Document")
                        .font(fonts::semibold(15.0))
                        .color(t.text),
                );
                ui.add_space(6.0);
                for line in [
                    "Preserves layout, formatting, fonts, and images",
                    "Content can't be easily changed",
                    "Free viewers are available on the web",
                ] {
                    ui.label(
                        RichText::new(format!("\u{2022}  {line}"))
                            .font(fonts::ui(13.0))
                            .color(t.text),
                    );
                }
                ui.add_space(14.0);
                if (cx.supports)(&AppCommand::ExportPdf)
                    && ui_kit::primary_button(ui, t, "Create PDF", 140.0).clicked()
                {
                    cx.command(AppCommand::ExportPdf);
                }
                ui.add_space(26.0);
                ui.label(
                    RichText::new("Change File Type")
                        .font(fonts::semibold(15.0))
                        .color(t.text),
                );
                ui.add_space(6.0);
                for f in SaveFormat::ALL {
                    if place_row(
                        ui,
                        cx.icons,
                        t,
                        if f == SaveFormat::Pdf {
                            "document_pdf"
                        } else {
                            "document"
                        },
                        f.label(),
                        false,
                    )
                    .clicked()
                    {
                        cx.command(AppCommand::SaveAsFormat(f));
                    }
                }
            });
        });
    }

    // ----- Account ---------------------------------------------------------------------

    fn account(&mut self, ui: &mut Ui, cx: &mut BackstageCx) {
        let t = cx.tokens;
        heading(ui, t, "Account");
        ui.add_space(18.0);
        ui.label(
            RichText::new("User Information")
                .font(fonts::semibold(14.0))
                .color(t.text),
        );
        ui.label(
            RichText::new(&cx.settings.user_name)
                .font(fonts::ui(13.0))
                .color(t.text),
        );
        ui.label(
            RichText::new("Change your name and initials in Options > General.")
                .font(fonts::ui(12.0))
                .color(t.muted),
        );
        ui.add_space(16.0);
        ui.label(
            RichText::new("Office Theme")
                .font(fonts::semibold(14.0))
                .color(t.text),
        );
        let current = cx.settings.theme;
        egui::ComboBox::from_id_salt("backstage.account.theme")
            .selected_text(current.label())
            .width(220.0)
            .show_ui(ui, |ui| {
                for m in [ThemeMode::System, ThemeMode::Light, ThemeMode::Dark] {
                    if ui.selectable_label(current == m, m.label()).clicked() {
                        cx.command(AppCommand::SetTheme(m));
                    }
                }
            });
        ui.add_space(22.0);
        ui.label(
            RichText::new("Product Information")
                .font(fonts::semibold(14.0))
                .color(t.text),
        );
        ui.label(
            RichText::new(format!(
                "{} {}",
                crate::identity::PRODUCT_NAME,
                crate::identity::display_version()
            ))
            .font(fonts::ui(13.0))
            .color(t.text),
        );
        ui.label(
            RichText::new("Native Rust word processor for Zorin OS 18 and Ubuntu 24.04.")
                .font(fonts::ui(12.0))
                .color(t.muted),
        );
        ui.add_space(8.0);
        if ui_kit::secondary_button(ui, t, "About Axentra Word", 160.0).clicked() {
            cx.command(AppCommand::About);
        }
    }
}

/// One rail entry that a KeyTip picks: its label, KeyTip and what it does.
struct RailEntry {
    tip: &'static str,
    action: AppCommand,
}

/// Word's Backstage KeyTips, by rail label (Alt, F, then I is Info, A Save As ...).
pub fn rail_tip(label: &str) -> Option<&'static str> {
    Some(match label {
        "Home" => "H",
        "New" => "N",
        "Open" => "O",
        "Info" => "I",
        "Save" => "S",
        "Save As" => "A",
        "Print" => "P",
        "Export" => "E",
        "Close" => "C",
        "Account" => "D",
        "Options" => "T",
        _ => return None,
    })
}

/// The rail's entries that KeyTips pick.
fn rail_entries() -> Vec<RailEntry> {
    let pages = [
        BackstagePage::Home,
        BackstagePage::New,
        BackstagePage::Open,
        BackstagePage::Info,
        BackstagePage::SaveAs,
        BackstagePage::Print,
        BackstagePage::Export,
        BackstagePage::Account,
    ];
    let mut out: Vec<RailEntry> = pages
        .into_iter()
        .filter_map(|p| {
            Some(RailEntry {
                tip: rail_tip(p.label())?,
                action: AppCommand::ShowBackstage(p),
            })
        })
        .collect();
    for (label, action) in [
        ("Save", AppCommand::Save),
        ("Close", AppCommand::CloseDocument),
        ("Options", AppCommand::Options),
    ] {
        if let Some(tip) = rail_tip(label) {
            out.push(RailEntry { tip, action });
        }
    }
    out
}

fn heading(ui: &mut Ui, t: &Tokens, text: &str) {
    ui.label(RichText::new(text).font(fonts::light(30.0)).color(t.text));
}

fn link(ui: &mut Ui, t: &Tokens, text: &str) -> egui::Response {
    let font = fonts::ui(13.0);
    let w = text_width(ui, text, font.clone());
    let (r, resp) = ui.allocate_exact_size(vec2(w, 20.0), Sense::click());
    let color = if resp.hovered() {
        t.accent_strong
    } else {
        t.accent
    };
    ui.painter()
        .text(r.left_center(), Align2::LEFT_CENTER, text, font, color);
    if resp.hovered() {
        ui.painter()
            .hline(r.x_range(), r.bottom() - 2.0, Stroke::new(1.0, color));
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    ui_kit::focus_ring_if(ui, &resp, r, t);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Link, true, text));
    resp
}

fn place_row(
    ui: &mut Ui,
    icons: &mut IconCache,
    t: &Tokens,
    icon: &str,
    label: &str,
    selected: bool,
) -> egui::Response {
    let w = ui.available_width().max(200.0);
    let (r, resp) = ui.allocate_exact_size(vec2(w, 44.0), Sense::click());
    paint_state(ui, r, &resp, selected, true, t);
    icons.paint(
        ui,
        Rect::from_min_size(pos2(r.left() + 12.0, r.center().y - 12.0), vec2(24.0, 24.0)),
        icon,
        24.0,
        t.text,
        t.accent,
    );
    ui.painter().text(
        pos2(r.left() + 48.0, r.center().y),
        Align2::LEFT_CENTER,
        label,
        fonts::ui(13.5),
        t.text,
    );
    a11y_button(&resp, label, true);
    resp
}

fn info_tile(
    ui: &mut Ui,
    icons: &mut IconCache,
    t: &Tokens,
    icon: &str,
    title: &str,
    detail: &str,
) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 64.0), Sense::hover());
    ui.painter().rect_filled(r, 6.0, t.panel);
    ui.painter()
        .rect_stroke(r, 6.0, Stroke::new(1.0, t.panel_border), StrokeKind::Inside);
    icons.paint(
        ui,
        Rect::from_min_size(pos2(r.left() + 14.0, r.center().y - 16.0), vec2(32.0, 32.0)),
        icon,
        32.0,
        t.text,
        t.accent,
    );
    ui.painter().text(
        pos2(r.left() + 60.0, r.top() + 18.0),
        Align2::LEFT_CENTER,
        title,
        fonts::semibold(14.0),
        t.text,
    );
    ui.painter().text(
        pos2(r.left() + 60.0, r.top() + 40.0),
        Align2::LEFT_CENTER,
        detail,
        fonts::ui(12.0),
        t.muted,
    );
    ui.add_space(8.0);
}

fn prop_row(ui: &mut Ui, t: &Tokens, label: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.add_sized(
            [130.0, 20.0],
            egui::Label::new(RichText::new(label).font(fonts::ui(12.5)).color(t.muted)),
        );
        ui.label(RichText::new(value).font(fonts::ui(12.5)).color(t.text));
    });
}

fn prop_edit(ui: &mut Ui, t: &Tokens, label: &str, value: &mut String, hint: &str) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.add_sized(
            [130.0, 20.0],
            egui::Label::new(RichText::new(label).font(fonts::ui(12.5)).color(t.muted)),
        );
        let resp = ui.add(
            egui::TextEdit::singleline(value)
                .desired_width(180.0)
                .hint_text(hint)
                .font(fonts::ui(12.5)),
        );
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::TextEdit, true, label));
        changed = resp.lost_focus();
    });
    changed
}

fn recent_table(ui: &mut Ui, cx: &mut BackstageCx, entries: &[RecentEntry], grouped: bool) {
    let t = cx.tokens;
    let (hdr, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
    ui.painter().text(
        pos2(hdr.left() + 46.0, hdr.center().y),
        Align2::LEFT_CENTER,
        "Name",
        fonts::ui(12.0),
        t.muted,
    );
    ui.painter().text(
        pos2(hdr.right() - 220.0, hdr.center().y),
        Align2::LEFT_CENTER,
        "Date modified",
        fonts::ui(12.0),
        t.muted,
    );
    ui.painter()
        .hline(hdr.x_range(), hdr.bottom(), Stroke::new(1.0, t.divider));
    if entries.is_empty() {
        ui.add_space(10.0);
        ui.label(
            RichText::new("Your recently opened documents appear here.")
                .font(fonts::ui(13.0))
                .color(t.muted),
        );
    }
    for e in entries {
        recent_row(ui, cx, e, grouped);
    }
}

fn recent_row(ui: &mut Ui, cx: &mut BackstageCx, entry: &RecentEntry, _grouped: bool) {
    let t = cx.tokens;
    let w = ui.available_width();
    let (r, resp) = ui.allocate_exact_size(vec2(w, 46.0), Sense::click());
    if resp.hovered() || resp.has_focus() {
        ui.painter().rect_filled(r, 4.0, t.hover);
    }
    ui_kit::focus_ring_if(ui, &resp, r.shrink(2.0), t);
    cx.icons.paint(
        ui,
        Rect::from_min_size(pos2(r.left() + 12.0, r.center().y - 12.0), vec2(24.0, 24.0)),
        "document_text",
        24.0,
        t.accent,
        t.accent,
    );
    let clip = ui.painter().with_clip_rect(Rect::from_min_max(
        r.min,
        pos2(r.right() - 230.0, r.bottom()),
    ));
    clip.text(
        pos2(r.left() + 46.0, r.top() + 15.0),
        Align2::LEFT_CENTER,
        entry.file_name(),
        fonts::ui(13.0),
        t.text,
    );
    clip.text(
        pos2(r.left() + 46.0, r.top() + 32.0),
        Align2::LEFT_CENTER,
        entry.folder_display(cx.home_dir),
        fonts::ui(11.5),
        t.muted,
    );
    ui.painter().text(
        pos2(r.right() - 220.0, r.center().y),
        Align2::LEFT_CENTER,
        describe_time(entry.last_opened, now_secs()),
        fonts::ui(12.0),
        t.muted,
    );
    // Pin toggle on hover (always shown when pinned).
    let pin_r = Rect::from_center_size(pos2(r.right() - 24.0, r.center().y), vec2(26.0, 26.0));
    let pin = ui.interact(
        pin_r,
        Id::new(("recent.pin", entry.path.as_path())),
        Sense::click(),
    );
    if resp.hovered() || resp.has_focus() || pin.hovered() || pin.has_focus() || entry.pinned {
        paint_state(ui, pin_r, &pin, false, true, t);
        cx.icons.paint(
            ui,
            pin_r,
            if entry.pinned { "pin_off" } else { "pin" },
            16.0,
            t.text,
            t.accent,
        );
    }
    let pin_label = if entry.pinned {
        "Unpin from list"
    } else {
        "Pin to list"
    };
    a11y_button(&pin, pin_label, true);
    if pin.on_hover_text(pin_label).clicked() {
        cx.out.push(BackstageAction::PinRecent(
            entry.path.clone(),
            !entry.pinned,
        ));
        return;
    }
    a11y_button(&resp, &entry.file_name(), true);
    if resp.clicked() {
        cx.command(AppCommand::OpenPath(entry.path.clone()));
    }
    Popup::context_menu(&resp)
        .close_behavior(PopupCloseBehavior::CloseOnClick)
        .show(|ui| {
            ui.set_min_width(220.0);
            if ui_kit::menu_row(
                ui,
                cx.icons,
                t,
                Some("folder_open"),
                "Open",
                false,
                None,
                true,
            )
            .clicked()
            {
                cx.command(AppCommand::OpenPath(entry.path.clone()));
            }
            if ui_kit::menu_row(
                ui,
                cx.icons,
                t,
                Some("copy"),
                "Copy path to clipboard",
                false,
                None,
                true,
            )
            .clicked()
            {
                cx.out.push(BackstageAction::CopyPath(entry.path.clone()));
            }
            if ui_kit::menu_row(
                ui,
                cx.icons,
                t,
                Some("folder"),
                "Open file location",
                false,
                None,
                true,
            )
            .clicked()
            {
                cx.out.push(BackstageAction::OpenFolder(entry.path.clone()));
            }
            if ui_kit::menu_row(
                ui,
                cx.icons,
                t,
                Some(if entry.pinned { "pin_off" } else { "pin" }),
                pin_label,
                false,
                None,
                true,
            )
            .clicked()
            {
                cx.out.push(BackstageAction::PinRecent(
                    entry.path.clone(),
                    !entry.pinned,
                ));
            }
            ui_kit::menu_separator(ui, t);
            if ui_kit::menu_row(
                ui,
                cx.icons,
                t,
                Some("dismiss"),
                "Remove from list",
                false,
                None,
                true,
            )
            .clicked()
            {
                cx.out
                    .push(BackstageAction::RemoveRecent(entry.path.clone()));
            }
            if ui_kit::menu_row(
                ui,
                cx.icons,
                t,
                Some("delete"),
                "Clear unpinned items",
                false,
                None,
                true,
            )
            .clicked()
            {
                cx.out.push(BackstageAction::ClearUnpinnedRecent);
            }
        });
}

fn display_folder(folder: &Path, home: &Path) -> String {
    match folder.strip_prefix(home) {
        Ok(rest) if rest.as_os_str().is_empty() => "Home".into(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => folder.display().to_string(),
    }
}

/// "12.4 KB".
pub fn human_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    let b = bytes as f64;
    if b < KB {
        format!("{bytes} bytes")
    } else if b < KB * KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{:.1} MB", b / KB / KB)
    }
}

/// A File > Info date (a document property, stored as W3CDTF UTC such as
/// `2026-10-22T06:12:26Z`) in local time, as Word shows it: "Today, 1:12 AM",
/// "Yesterday, 4:32 PM", else "10/18/2026 2:31 PM". "-" when there is none; text that is
/// no date is shown as it is.
pub fn info_date(stored: Option<&str>, now: u64) -> String {
    let Some(s) = stored.map(str::trim).filter(|s| !s.is_empty()) else {
        return "-".to_owned();
    };
    let Some(secs) = crate::recent::parse_utc(s) else {
        return s.to_owned();
    };
    let then = LocalDate::from_unix(secs);
    match LocalDate::from_unix(now).day_number - then.day_number {
        0 => format!("Today, {}", then.time_12h()),
        1 => format!("Yesterday, {}", then.time_12h()),
        _ => format!("{} {}", then.short_date(), then.time_12h()),
    }
}

/// Personal templates in `dir`: `.dotx` (and `.docx`) files, sorted by name.
pub fn list_templates(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && !p
                    .file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with(['.', '~']))
                && p.extension().is_some_and(|e| {
                    ["dotx", "dotm", "docx"]
                        .iter()
                        .any(|x| e.eq_ignore_ascii_case(x))
                })
        })
        .collect();
    out.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()));
    out.truncate(60);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn info_dates_are_local_and_read_like_word() {
        let stored = "2026-10-22T06:12:26Z";
        let secs = crate::recent::parse_utc(stored).unwrap();
        let local = LocalDate::from_unix(secs);
        assert_eq!(
            info_date(Some(stored), secs + 60),
            format!("Today, {}", local.time_12h())
        );
        assert_eq!(
            info_date(Some(stored), secs + 86_400),
            format!("Yesterday, {}", local.time_12h())
        );
        assert_eq!(
            info_date(Some(stored), secs + 9 * 86_400),
            format!("{} {}", local.short_date(), local.time_12h())
        );
        assert!(
            !info_date(Some(stored), secs).contains("2026-10-22T"),
            "no raw UTC text"
        );
        assert_eq!(info_date(None, secs), "-");
        assert_eq!(info_date(Some("  "), secs), "-");
        assert_eq!(info_date(Some("last spring"), secs), "last spring");
    }

    #[test]
    fn personal_templates_include_macro_enabled_ones() {
        let dir = crate::test_support::temp_dir("templates-list");
        for f in [
            "Memo.dotx",
            "macro.dotm",
            "Letter.docx",
            "notes.txt",
            ".hidden.dotx",
        ] {
            std::fs::write(dir.join(f), b"x").unwrap();
        }
        let names: Vec<String> = list_templates(&dir)
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["Letter.docx", "macro.dotm", "Memo.dotx"]);
    }

    #[test]
    fn sizes_and_folders() {
        assert_eq!(human_size(512), "512 bytes");
        assert_eq!(human_size(2048), "2.0 KB");
        assert_eq!(human_size(3 * 1024 * 1024), "3.0 MB");
        assert_eq!(
            display_folder(Path::new("/home/u/Documents"), Path::new("/home/u")),
            "~/Documents"
        );
        assert_eq!(
            display_folder(Path::new("/home/u"), Path::new("/home/u")),
            "Home"
        );
        assert_eq!(
            display_folder(Path::new("/srv"), Path::new("/home/u")),
            "/srv"
        );
    }

    #[test]
    fn key_tips_pick_backstage_pages_and_actions() {
        use crate::keymap::KeyTipKey as K;
        let all = |_: &AppCommand| true;
        let mut b = Backstage::default();
        b.open(BackstagePage::Home, "Document1");
        assert!(!b.key_tips_showing());
        b.show_key_tips(true);
        // I is Info, A Save As, P Print: the page changes and the KeyTips go away.
        assert_eq!(b.key_tip(K::Tip('I'), &all), Some((false, None)));
        assert_eq!(b.page, BackstagePage::Info);
        b.show_key_tips(true);
        // A key that names nothing does nothing; Esc puts them away.
        assert_eq!(b.key_tip(K::Tip('9'), &all), Some((true, None)));
        assert_eq!(b.page, BackstagePage::Info);
        assert_eq!(b.key_tip(K::Back, &all), Some((false, None)));
        // A lone Alt shows them again; C runs Close, S Save, T Options.
        assert_eq!(b.key_tip(K::Alt, &all), Some((true, None)));
        assert_eq!(
            b.key_tip(K::Tip('C'), &all),
            Some((false, Some(AppCommand::CloseDocument)))
        );
        b.show_key_tips(true);
        assert_eq!(b.key_tip(K::Tip('A'), &all), Some((false, None)));
        assert_eq!(b.page, BackstagePage::SaveAs);
        // Not offered in this window: the key is ignored.
        b.show_key_tips(true);
        let no_options = |c: &AppCommand| *c != AppCommand::Options;
        assert_eq!(b.key_tip(K::Tip('T'), &no_options), Some((true, None)));
        // Every rail entry has a KeyTip of its own.
        let tips: Vec<&str> = rail_entries().iter().map(|e| e.tip).collect();
        assert_eq!(tips.len(), 11);
        for (i, a) in tips.iter().enumerate() {
            assert!(!tips[i + 1..].contains(a), "{a} twice");
        }
        // Alt+letter in Backstage that is no entry is left to the keymap.
        assert_eq!(b.key_tip(K::Chord('Q'), &all), None);
    }

    #[test]
    fn opening_resets_per_visit_fields() {
        let mut b = Backstage::default();
        b.open(BackstagePage::SaveAs, "Report");
        assert_eq!(b.page, BackstagePage::SaveAs);
        assert_eq!(b.save_name, "Report");
    }
}
