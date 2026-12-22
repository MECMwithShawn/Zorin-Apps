//! The window: panels, command dispatch, the close guard, file choosers, settings and the
//! QA hooks (`--screenshot`, `--ui-smoke`).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use eframe::egui::{self, Frame, Id, Rect, Vec2, ViewportCommand, pos2, vec2};

use crate::backstage::{Backstage, BackstageAction, BackstageCx, PrinterList};
use crate::chrome::{self, TitleBar, TitleCx};
use crate::cli;
use crate::command::{
    AppCommand, BackstagePage, EditingMode, RibbonMode, SaveFormat, ViewMode, ZoomCommand,
};
use crate::desktop::{self, SchemeMonitor};
use crate::dialogs::{ConfirmToken, DialogCx, DialogOutcome, DialogRequest, Dialogs, SaveChoice};
use crate::font_catalog::FontCatalog;
use crate::fonts;
use crate::host::{CommandOutcome, DocumentHost, HostError, HostQuestion, ViewState};
use crate::icons::IconCache;
use crate::identity;
use crate::instance::{self, InstanceServer};
use crate::keymap::{InputFocus, Keymap};
use crate::navpane::{self, NavCx, NavPane};
use crate::paths::Paths;
use crate::recent::RecentList;
use crate::ribbon::{self, FocusTarget, RibbonCx, RibbonUi};
use crate::settings::{Settings, ThemeMode};
use crate::statusbar::{self, StatusCx};
use crate::theme::{self, Tokens};
use crate::ui_kit;
use crate::window_chrome;

/// Set when a `--screenshot` run could not save its image (main exits non-zero).
pub static SCREENSHOT_FAILED: AtomicBool = AtomicBool::new(false);
/// Set when a `--run-commands` step failed (main exits non-zero).
pub static QA_FAILED: AtomicBool = AtomicBool::new(false);

/// The `--type-text` / `--run-commands` script (see `engine::qa`), one step per frame.
#[derive(Default)]
struct QaScript {
    steps: std::collections::VecDeque<crate::engine::qa::Step>,
    /// Close the window when the script is done.
    exit: bool,
    /// Frames still to wait before the next step.
    wait: u32,
    /// An input step was injected this frame (commands wait for the next frame).
    injected: bool,
    /// Frame the last step ran on.
    done_frame: Option<u64>,
    active: bool,
}

/// AutoSave waits this many seconds after the last edit before saving.
const AUTOSAVE_DELAY: f64 = 2.0;

/// Results of file choosers run on worker threads.
enum Chooser {
    Open(Option<PathBuf>),
    SaveAs(Option<PathBuf>, SaveFormat),
    ExportPdf(Option<PathBuf>),
    Picture(Option<PathBuf>),
    LinkTarget(Option<PathBuf>),
}

struct Screenshot {
    path: PathBuf,
    at_frame: u64,
    requested: bool,
}

/// Everything `WordApp::new` needs.
pub struct Startup {
    pub options: cli::Options,
    pub paths: Paths,
    pub settings: Settings,
    pub host: Box<dyn DocumentHost>,
    /// A file named on the command line could not be used (a corrupt template): shown
    /// as the Open error once the window is up, as a corrupt document is.
    pub open_error: Option<String>,
}

/// The Axentra Word window.
pub struct WordApp {
    host: Box<dyn DocumentHost>,
    paths: Paths,
    settings: Settings,
    /// The settings as last loaded or saved (the base of [`Settings::save_merged`]).
    settings_base: Settings,
    settings_dirty: bool,
    settings_saved_at: f64,
    recent: RecentList,
    ribbon: RibbonUi,
    titlebar: TitleBar,
    backstage: Backstage,
    backstage_open: bool,
    dialogs: Dialogs,
    nav: NavPane,
    keymap: Keymap,
    icons: IconCache,
    view: ViewState,
    theme_override: Option<ThemeMode>,
    dark: bool,
    scheme_monitor: Option<SchemeMonitor>,
    fonts: FontCatalog,
    printers: PrinterList,
    printers_rx: Option<mpsc::Receiver<Vec<desktop::Printer>>>,
    chooser: Option<mpsc::Receiver<Chooser>>,
    allow_close: bool,
    close_after_save: bool,
    message: Option<(String, f64)>,
    /// The message is a warning ([`Self::warn`]): kept until the next action.
    message_sticky: bool,
    window_title: String,
    /// Whether the open file is read-only for this user, checked when the path changes.
    read_only_file: Option<(PathBuf, bool)>,
    autosave: bool,
    last_autosave: f64,
    /// Time of the last keyboard, IME or mouse-button input (AutoSave's debounce).
    last_input: f64,
    editing_mode: EditingMode,
    last_autorecover: f64,
    instance: Option<InstanceServer>,
    screenshot: Option<Screenshot>,
    ui_smoke: bool,
    frame_no: u64,
    zoom_accum: f32,
    startup_dialog: Option<DialogRequest>,
    canvas_size: Vec2,
    pending_files: Vec<PathBuf>,
    /// The Documents folder, resolved when Backstage opens (not every frame).
    documents_dir: PathBuf,
    /// Personal templates shown on File > New (listed when Backstage opens).
    templates: Vec<PathBuf>,
    qa: QaScript,
    /// Input held back to the next frame so its shortcuts run after what was typed
    /// before them ([`Keymap::order_cut`]).
    deferred_input: Vec<egui::Event>,
    /// The modifier state before the next frame's first event.
    input_mods: egui::Modifiers,
    /// Word's KeyTips after a lone Alt.
    key_tips: crate::keymap::KeyTips,
    /// Commands KeyTips picked before the frame (Alt, then F: File).
    key_tip_commands: Vec<AppCommand>,
    /// The last Tab was Shift+Tab ([`ui_kit::skip_invisible_stops`]).
    last_tab_shift: bool,
}

impl WordApp {
    /// Build the window state (called from eframe's creation callback).
    pub fn new(cc: &eframe::CreationContext<'_>, startup: Startup) -> Self {
        let ctx = &cc.egui_ctx;
        let Startup {
            options,
            paths,
            settings,
            host,
            open_error,
        } = startup;
        let report = fonts::install(ctx);
        log::info!(
            "UI fonts: {:?}; fallbacks: {:?}",
            report.loaded,
            report.fallbacks
        );
        ctx.options_mut(|o| {
            // Word owns Ctrl+Plus/Minus/0 (zoom the document) and Ctrl+Q (reset paragraph).
            o.zoom_with_keyboard = false;
            o.quit_shortcuts.clear();
        });
        let theme_override = options.theme;
        let mode = theme_override.unwrap_or(settings.theme);
        let dark = resolve_dark(mode);
        theme::install(ctx, dark);
        let scheme_monitor =
            (mode == ThemeMode::System && options.screenshot.is_none()).then(|| {
                let c = ctx.clone();
                SchemeMonitor::start(move || c.request_repaint())
            });
        let app_icon = crate::window_icon_image()
            .map(|img| ctx.load_texture("app-icon", img, egui::TextureOptions::LINEAR));
        let mut ribbon = RibbonUi::new();
        ribbon.set_collapsed(settings.ribbon.collapsed || options.collapsed_ribbon);
        if let Some(tab) = options.tab {
            ribbon.select_tab(tab);
        }
        if let Some(p) = &options.popup {
            ribbon.open_popup(p);
        }
        let screenshot_mode = options.screenshot.is_some();
        let mut caret = if screenshot_mode {
            crate::host::CaretBlink {
                enabled: false,
                ..Default::default()
            }
        } else {
            desktop::caret_blink()
        };
        if !caret.enabled {
            caret.timeout = Duration::ZERO;
        }
        let tokens = Tokens::for_dark(dark);
        let view = ViewState {
            zoom: 1.0,
            mode: ViewMode::PrintLayout,
            show_marks: settings.display.show_all_marks,
            show_ruler: settings.display.show_ruler,
            show_gridlines: settings.display.show_gridlines,
            show_table_gridlines: settings.display.show_table_gridlines,
            show_white_space: settings.display.show_white_space,
            show_crop_marks: settings.display.show_crop_marks,
            navigation_pane: options.navigation_pane,
            focus_mode: false,
            dark,
            colors: tokens.canvas_colors(false),
            caret,
            units: settings.display.units,
            double_click: if screenshot_mode {
                Duration::from_millis(400)
            } else {
                desktop::double_click()
            },
            modal: false,
            focus_at_start: None,
            modal_just_closed: false,
            find_dialog: false,
        };
        let instance = paths.ensure_runtime_dir().ok().and_then(|dir| {
            let c = ctx.clone();
            InstanceServer::start(dir, move || c.request_repaint())
                .map_err(|e| log::warn!("window socket unavailable: {e}"))
                .ok()
        });
        let fonts_catalog = if screenshot_mode {
            FontCatalog::fixed(vec![
                "Aptos".into(),
                "Carlito".into(),
                "Caladea".into(),
                "Liberation Serif".into(),
                "Noto Sans".into(),
            ])
        } else {
            let c = ctx.clone();
            FontCatalog::load(move || c.request_repaint())
        };
        let recent = RecentList::load(&paths.recent_file());
        let autosave = settings.save.autosave_default;
        let qa = match crate::engine::qa::parse_script(
            options.type_text.as_deref(),
            options.run_commands.as_deref(),
        ) {
            Ok(steps) => QaScript {
                active: !steps.is_empty() || options.exit_after_commands,
                steps: steps.into(),
                exit: options.exit_after_commands,
                ..QaScript::default()
            },
            Err(e) => {
                crate::stdio::err!("qa: {e}");
                QA_FAILED.store(true, Ordering::SeqCst);
                QaScript::default()
            }
        };
        let mut app = Self {
            host,
            settings_base: settings.clone(),
            settings,
            settings_dirty: false,
            settings_saved_at: 0.0,
            recent,
            ribbon,
            titlebar: TitleBar::new(app_icon),
            backstage: Backstage::default(),
            backstage_open: false,
            dialogs: Dialogs::default(),
            nav: NavPane::default(),
            keymap: Keymap::word(),
            icons: IconCache::default(),
            view,
            theme_override,
            dark,
            scheme_monitor: scheme_monitor.flatten(),
            fonts: fonts_catalog,
            printers: PrinterList::NotLoaded,
            printers_rx: None,
            chooser: None,
            allow_close: false,
            close_after_save: false,
            message: None,
            message_sticky: false,
            window_title: String::new(),
            read_only_file: None,
            autosave,
            last_autosave: 0.0,
            last_input: 0.0,
            editing_mode: EditingMode::Editing,
            last_autorecover: 0.0,
            instance,
            screenshot: options.screenshot.clone().map(|path| Screenshot {
                path,
                at_frame: u64::from(options.frames.max(2)),
                requested: false,
            }),
            ui_smoke: options.ui_smoke,
            frame_no: 0,
            zoom_accum: 0.0,
            startup_dialog: options.dialog.clone().or(open_error.map(|text| {
                DialogRequest::Message {
                    title: "Open".into(),
                    text,
                }
            })),
            canvas_size: vec2(1000.0, 700.0),
            pending_files: options.files.clone(),
            documents_dir: paths.documents_dir(),
            templates: crate::backstage::list_templates(&paths.templates_dir()),
            paths,
            qa,
            deferred_input: Vec::new(),
            input_mods: egui::Modifiers::NONE,
            key_tips: crate::keymap::KeyTips::default(),
            key_tip_commands: Vec::new(),
            last_tab_shift: false,
        };
        if let Some(page) = options.backstage {
            app.open_backstage(page);
        }
        app
    }

    fn tokens(&self) -> &'static Tokens {
        Tokens::for_dark(self.dark)
    }

    fn set_dark(&mut self, ctx: &egui::Context, dark: bool) {
        if self.dark != dark {
            self.dark = dark;
            theme::install(ctx, dark);
            self.view.dark = dark;
        }
    }

    fn effective_theme(&self) -> ThemeMode {
        self.theme_override.unwrap_or(self.settings.theme)
    }

    /// Adopt `settings.theme` (from the Account page or Options): drop any `--theme`
    /// override, repaint in the resolved scheme, and watch the desktop only while the
    /// choice is "Use system setting" (a stale monitor is stopped, a needed one started).
    fn apply_theme_mode(&mut self, ctx: &egui::Context) {
        self.theme_override = None;
        let mode = self.settings.theme;
        let dark = resolve_dark(mode);
        self.set_dark(ctx, dark);
        if mode != ThemeMode::System {
            self.scheme_monitor = None;
        } else if self.scheme_monitor.is_none() && self.screenshot.is_none() {
            let c = ctx.clone();
            self.scheme_monitor = SchemeMonitor::start(move || c.request_repaint());
        }
    }

    fn notify(&mut self, ctx: &egui::Context, text: impl Into<String>) {
        let now = ctx.input(|i| i.time);
        self.message = Some((text.into(), now + 6.0));
        self.message_sticky = false;
        ctx.request_repaint_after(Duration::from_secs(6));
    }

    /// [`Self::notify`] for a warning: it stays at least as long, then until the next key
    /// or click.
    fn warn(&mut self, ctx: &egui::Context, text: impl Into<String>) {
        self.notify(ctx, text);
        self.message_sticky = true;
    }

    fn show_error(&mut self, title: &str, text: String) {
        let state = self.host.ribbon_state().clone();
        self.dialogs.open(
            DialogRequest::Message {
                title: title.to_owned(),
                text,
            },
            &state,
            &self.view,
            &self.settings,
        );
    }

    /// Whether the open file is one this user can't write (Word opens it read-only).
    /// Checked again only when the document's path changes.
    fn file_is_read_only(&mut self) -> bool {
        let Some(path) = self.host.path() else {
            self.read_only_file = None;
            return false;
        };
        match &self.read_only_file {
            Some((p, ro)) if p == path => *ro,
            _ => {
                let ro = crate::paths::is_read_only_file(path);
                self.read_only_file = Some((path.to_path_buf(), ro));
                ro
            }
        }
    }

    fn open_dialog(&mut self, request: DialogRequest) {
        let state = self.host.ribbon_state().clone();
        self.dialogs
            .open(request, &state, &self.view, &self.settings);
    }

    fn open_backstage(&mut self, page: BackstagePage) {
        // Refresh what other windows may have changed, once per visit rather than per
        // frame: the Recent list and the Documents folder (`user-dirs.dirs`).
        self.recent.reload(&self.paths.recent_file());
        self.documents_dir = self.paths.documents_dir();
        self.templates = crate::backstage::list_templates(&self.paths.templates_dir());
        let name = self.host.suggested_file_name();
        self.backstage.open(page, &name);
        self.backstage_open = true;
    }

    fn mark_settings(&mut self) {
        self.settings_dirty = true;
    }

    fn save_settings_now(&mut self) {
        let path = self.paths.settings_file();
        // Merge with what other windows saved since (one process per window).
        match self.settings.save_merged(&path, &self.settings_base) {
            Ok(merged) => {
                self.settings = merged.clone();
                self.settings_base = merged;
            }
            Err(e) => log::warn!("could not save settings to {}: {e}", path.display()),
        }
        self.settings_dirty = false;
    }

    // -----------------------------------------------------------------------------------
    // Files
    // -----------------------------------------------------------------------------------

    fn run_chooser(
        &mut self,
        ctx: &egui::Context,
        frame: &eframe::Frame,
        kind: &str,
        format: SaveFormat,
    ) {
        if self.chooser.is_some() {
            return;
        }
        let default_folder = self
            .settings
            .save
            .default_local_folder
            .clone()
            .unwrap_or_else(|| self.documents_dir.clone());
        let documents = chooser_folder(
            kind,
            self.host.path(),
            self.host.save_as_folder(),
            &default_folder,
        );
        let mut dlg = rfd::FileDialog::new()
            .set_parent(frame)
            .set_directory(&documents);
        // Without the portal (zenity), the folder only gets there through the file name.
        let portal = desktop::file_portal_reachable();
        let file_name = |name: &str| desktop::chooser_file_name(&documents, name, portal);
        if let Some(folder) = file_name("") {
            dlg = dlg.set_file_name(folder);
        }
        let (tx, rx) = mpsc::channel();
        let c = ctx.clone();
        let job: Box<dyn FnOnce() -> Chooser + Send> = match kind {
            "open" => {
                dlg = dlg
                    .set_title("Open")
                    .add_filter(
                        "All Word Documents",
                        &["docx", "dotx", "docm", "dotm", "txt"],
                    )
                    .add_filter("Word Document", &["docx"])
                    .add_filter("Word Template", &["dotx"])
                    .add_filter("Plain Text", &["txt"])
                    .add_filter("All Files", &["*"]);
                Box::new(move || Chooser::Open(dlg.pick_file()))
            }
            "save" => {
                let ext = format.save_as_extension(self.host.path());
                let name = format!(
                    "{}.{}",
                    sanitize_file_name(&self.host.suggested_file_name()),
                    ext
                );
                dlg = dlg.set_title("Save As");
                if let Some(name) = file_name(&name) {
                    dlg = dlg.set_file_name(name);
                }
                if ext != format.extension() {
                    // A macro-enabled document: its own type comes first (Word's default).
                    let label = if format == SaveFormat::Dotx {
                        "Word Macro-Enabled Template"
                    } else {
                        "Word Macro-Enabled Document"
                    };
                    dlg = dlg.add_filter(label, &[ext]);
                }
                dlg = dlg.add_filter(format.filter_name(), &[format.extension()]);
                for other in SaveFormat::ALL.into_iter().filter(|f| *f != format) {
                    dlg = dlg.add_filter(other.filter_name(), &[other.extension()]);
                }
                Box::new(move || {
                    let path = dlg.save_file();
                    let format = path
                        .as_deref()
                        .and_then(SaveFormat::from_path)
                        .unwrap_or(format);
                    Chooser::SaveAs(path, format)
                })
            }
            "pdf" => {
                let name = format!(
                    "{}.pdf",
                    sanitize_file_name(&self.host.suggested_file_name())
                );
                dlg = dlg.set_title("Publish as PDF").add_filter("PDF", &["pdf"]);
                if let Some(name) = file_name(&name) {
                    dlg = dlg.set_file_name(name);
                }
                Box::new(move || Chooser::ExportPdf(dlg.save_file()))
            }
            "picture" => {
                dlg = dlg
                    .set_title("Insert Picture")
                    .add_filter(
                        "All Pictures",
                        &["png", "jpg", "jpeg", "gif", "bmp", "webp"],
                    )
                    .add_filter("All Files", &["*"]);
                Box::new(move || Chooser::Picture(dlg.pick_file()))
            }
            _ => {
                dlg = dlg.set_title("Link to File");
                Box::new(move || Chooser::LinkTarget(dlg.pick_file()))
            }
        };
        let spawned = std::thread::Builder::new()
            .name("file-chooser".into())
            .spawn(move || {
                let _ = tx.send(job());
                c.request_repaint();
            });
        match spawned {
            Ok(_) => self.chooser = Some(rx),
            Err(e) => self.show_error(
                "File chooser",
                format!("The file chooser could not be started: {e}"),
            ),
        }
    }

    fn poll_chooser(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.chooser else { return };
        let Ok(result) = rx.try_recv() else { return };
        self.chooser = None;
        match result {
            Chooser::Open(Some(p)) => self.open_path(ctx, &p),
            Chooser::SaveAs(Some(p), format) => {
                let (path, format, renamed) = with_format_extension(p, format);
                self.save_checked(ctx, path, format, renamed);
            }
            Chooser::ExportPdf(Some(p)) => {
                // Word goes back to the document after Publish.
                self.backstage_open = false;
                let (path, _, renamed) = with_format_extension(p, SaveFormat::Pdf);
                self.save_checked(ctx, path, SaveFormat::Pdf, renamed);
            }
            Chooser::Picture(Some(p)) => self.dispatch_host(ctx, AppCommand::InsertPictureFile(p)),
            Chooser::LinkTarget(Some(p)) => self.dialogs.set_link_address(p.display().to_string()),
            Chooser::SaveAs(None, _) => self.close_after_save = false,
            _ => {}
        }
    }

    /// Open `path` here when this window is pristine, else in a new window, unless another
    /// window already has it.
    fn open_path(&mut self, ctx: &egui::Context, path: &Path) {
        let path = desktop::absolute_path(path);
        if self.host.path().is_some_and(|p| p == path) {
            self.backstage_open = false;
            return;
        }
        if instance::focus_owner(&self.paths.runtime_dir, &path) {
            self.notify(
                ctx,
                format!("{} is already open in another window.", file_name(&path)),
            );
            return;
        }
        if !self.host.is_pristine() {
            if let Err(e) = desktop::spawn_window(&[path.clone().into_os_string()]) {
                self.show_error("Open", format!("A new window could not be started: {e}"));
            }
            self.backstage_open = false;
            return;
        }
        match self.host.open(&path) {
            Ok(()) => {
                self.backstage_open = false;
                // A recovered unsaved copy opens untitled and stays out of Recent.
                if self.host.path().is_some()
                    && let Err(e) = self.recent.touch(&self.paths.recent_file(), &path)
                {
                    log::warn!("recent list: {e}");
                }
            }
            Err(HostError::Io(e)) => self.show_error(
                "Open",
                format!("{} could not be opened: {e}", file_name(&path)),
            ),
            Err(e) => self.show_error("Open", e.to_string()),
        }
    }

    /// Save (or export) to a path a file chooser returned. When the name was changed
    /// after the chooser (an extension was added), the chooser never asked about
    /// replacing an existing file of that name, so ask here.
    fn save_checked(
        &mut self,
        ctx: &egui::Context,
        path: PathBuf,
        format: SaveFormat,
        renamed: bool,
    ) {
        if renamed && path.exists() && self.host.path() != Some(path.as_path()) {
            self.open_dialog(DialogRequest::Confirm {
                title: "Confirm Save As".into(),
                text: format!(
                    "{} already exists.\nDo you want to replace it?",
                    file_name(&path)
                ),
                token: ConfirmToken::Overwrite { path, format },
            });
        } else {
            self.save_to(ctx, &path, format);
        }
    }

    fn save_to(&mut self, ctx: &egui::Context, path: &Path, format: SaveFormat) {
        if format == SaveFormat::Pdf {
            self.dispatch_host(
                ctx,
                AppCommand::ExportPdfTo {
                    path: path.to_path_buf(),
                    options: crate::command::PdfOptions::default(),
                },
            );
            return;
        }
        // Word asks before a format drops content (plain text, macros in a .docx).
        if let Some(check) = self.host.save_check(path, format) {
            let (title, text, token) = save_question(check, path, format);
            self.open_dialog(DialogRequest::Confirm { title, text, token });
            return;
        }
        self.write_document(ctx, path, format);
    }

    /// Write the document (after any question [`Self::save_to`] asked).
    fn write_document(&mut self, ctx: &egui::Context, path: &Path, format: SaveFormat) {
        let note_before = self.host.status().message;
        match self.host.save(path, format) {
            Ok(()) => {
                self.backstage_open = false;
                if let Err(e) = self.recent.touch(&self.paths.recent_file(), path) {
                    log::warn!("recent list: {e}");
                }
                // What the save could not keep stays in view: "Saved to ..." never
                // covers it.
                let mut notes = self.host.take_save_notes();
                if notes.is_empty() {
                    notes.extend(
                        self.host
                            .status()
                            .message
                            .filter(|m| note_before.as_ref() != Some(m)),
                    );
                }
                match saved_message(path, &notes) {
                    (text, true) => self.warn(ctx, text),
                    (text, false) => self.notify(ctx, text),
                }
                if self.close_after_save {
                    self.allow_close = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
            }
            Err(e) => {
                self.close_after_save = false;
                self.show_error("Save", e.to_string());
            }
        }
    }

    fn save(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        // The file's own format: a .md, .csv or README opened as text is saved as text
        // (asking first when formatting would be lost), never replaced by a .docx zip.
        let format = self.host.file_format();
        match self.host.path().map(Path::to_path_buf) {
            Some(path) if crate::paths::is_read_only_file(&path) => {
                // Word: a read-only file is saved under a new name (Save As).
                self.notify(ctx, crate::engine::files::read_only_message(&path));
                self.run_chooser(ctx, frame, "save", format);
            }
            Some(path) => self.save_to(ctx, &path, format),
            // A new document is a Word document; one recovered from a text file keeps
            // being text.
            None => self.run_chooser(ctx, frame, "save", format),
        }
    }

    // -----------------------------------------------------------------------------------
    // Commands
    // -----------------------------------------------------------------------------------

    fn dispatch_host(&mut self, ctx: &egui::Context, cmd: AppCommand) {
        if self.editing_mode == EditingMode::Viewing && cmd.modifies_document() {
            self.notify(
                ctx,
                "This document is open for viewing. Switch to Editing to make changes.",
            );
            return;
        }
        match &cmd {
            AppCommand::ExportPdfTo { path, options } => {
                let (path, options) = (path.clone(), options.clone());
                match self.host.export_pdf(&path, &options) {
                    Ok(()) => {
                        self.notify(ctx, format!("Published {}", path.display()));
                        if options.open_after_publishing {
                            let _ = desktop::open_uri(&path.to_string_lossy());
                        }
                    }
                    Err(e) => self.show_error("Create PDF", e.to_string()),
                }
                return;
            }
            AppCommand::PrintDocument(settings) => {
                let settings = settings.clone();
                match self.host.print(&settings) {
                    Ok(()) => {
                        self.backstage_open = false;
                        self.notify(ctx, "Sent to the printer.");
                    }
                    Err(e) => self.show_error("Print", e.to_string()),
                }
                return;
            }
            _ => {}
        }
        match self.host.apply(&cmd) {
            CommandOutcome::Done => {}
            CommandOutcome::Ask(HostQuestion::SearchRemainder { replaced, query }) => {
                let (title, text) = crate::dialogs::search_remainder_question(replaced);
                self.open_dialog(DialogRequest::Confirm {
                    title,
                    text,
                    token: ConfirmToken::SearchRemainder { query },
                });
            }
            CommandOutcome::Unavailable(text) => self.notify(ctx, text),
            CommandOutcome::Ignored => self.notify(
                ctx,
                format!("{} is not available in this build yet.", cmd.title()),
            ),
        }
    }

    /// Run one command.
    pub fn dispatch(&mut self, ctx: &egui::Context, frame: &eframe::Frame, cmd: AppCommand) {
        use AppCommand as C;
        log::debug!("command {cmd:?}");
        if !self.host.supports(&cmd) {
            // Only a shortcut (or a script) can reach a hidden command: say so rather
            // than swallow the key silently.
            self.notify(ctx, unavailable_note(&cmd));
            return;
        }
        if cmd.opens_editing_dialog() && self.host.ribbon_state().read_only {
            // Ctrl+D and the like while viewing: the ribbon greys these out (Word).
            self.notify(
                ctx,
                "This document is open for viewing. Switch to Editing to make changes.",
            );
            return;
        }
        match cmd {
            C::NewDocument => {
                if let Err(e) = desktop::spawn_window(&["--new".into()]) {
                    self.show_error("New", format!("A new window could not be started: {e}"));
                }
            }
            C::NewFromTemplate(template) => {
                if self.host.is_pristine() {
                    self.host.new_document(template);
                    self.backstage_open = false;
                } else if let Err(e) = desktop::spawn_window(&[
                    "--new".into(),
                    "--template".into(),
                    template.cli_name().into(),
                ]) {
                    self.show_error("New", format!("A new window could not be started: {e}"));
                } else {
                    self.backstage_open = false;
                }
            }
            C::NewFromTemplateFile(path) => {
                if self.host.is_pristine() {
                    match self.host.new_from_template_file(&path) {
                        Ok(()) => self.backstage_open = false,
                        Err(e) => self.show_error("New", e.to_string()),
                    }
                } else if let Err(e) =
                    desktop::spawn_window(&["--template".into(), path.clone().into_os_string()])
                {
                    self.show_error("New", format!("A new window could not be started: {e}"));
                } else {
                    self.backstage_open = false;
                }
            }
            C::ShowBackstage(page) => self.open_backstage(page),
            C::CloseBackstage => self.backstage_open = false,
            C::OpenFileDialog => self.run_chooser(ctx, frame, "open", SaveFormat::Docx),
            C::OpenPath(p) => self.open_path(ctx, &p),
            C::Save => self.save(ctx, frame),
            C::SaveAs => self.run_chooser(ctx, frame, "save", SaveFormat::Docx),
            C::SaveAsFormat(f) => self.run_chooser(ctx, frame, "save", f),
            C::SaveTo { path, format } => self.save_to(ctx, &path, format),
            C::ExportPdf => self.run_chooser(ctx, frame, "pdf", SaveFormat::Pdf),
            C::Print => self.open_backstage(BackstagePage::Print),
            C::CloseDocument => ctx.send_viewport_cmd(ViewportCommand::Close),
            C::Options => self.open_dialog(DialogRequest::Options),
            C::ToggleAutoSave => {
                let unavailable = self.host.path().filter(|_| !self.autosave).and_then(|p| {
                    if crate::paths::is_read_only_file(p) {
                        return Some(READ_ONLY_AUTOSAVE);
                    }
                    let format = self.host.file_format();
                    autosave_unavailable(format, self.host.save_check(p, format))
                });
                if self.host.path().is_none() && !self.autosave {
                    self.notify(ctx, "Save the document first; AutoSave then saves your changes as you work.");
                    self.run_chooser(ctx, frame, "save", SaveFormat::Docx);
                } else if let Some(why) = unavailable {
                    self.notify(ctx, why);
                } else {
                    self.autosave = !self.autosave;
                    self.notify(ctx, if self.autosave { "AutoSave is on." } else { "AutoSave is off." });
                }
            }
            C::RenameDocument => self.run_chooser(ctx, frame, "save", self.host.file_format()),
            C::Help => self.open_dialog(DialogRequest::Message {
                title: "Axentra Word Help".into(),
                text: "Use the ribbon tabs for commands, File for opening, saving and printing, and the Search box (Alt+Q) to find any command by name. Help > Keyboard Shortcuts lists every shortcut.".into(),
            }),
            C::KeyboardShortcuts => self.open_dialog(DialogRequest::KeyboardShortcuts),
            C::About => self.open_dialog(DialogRequest::About),
            C::SetTheme(mode) => {
                self.settings.theme = mode;
                self.mark_settings();
                self.apply_theme_mode(ctx);
            }
            C::FontDialog => self.open_dialog(DialogRequest::Font),
            C::ParagraphDialog | C::LineSpacingOptions => self.open_dialog(DialogRequest::Paragraph),
            C::PageSetupDialog | C::CustomMargins => self.open_dialog(DialogRequest::PageSetup { tab: 0 }),
            C::MorePaperSizes => self.open_dialog(DialogRequest::PageSetup { tab: 1 }),
            C::InsertTableDialog => self.open_dialog(DialogRequest::InsertTable),
            C::AdvancedFind | C::Replace | C::GoTo => {
                let tab = match cmd {
                    C::AdvancedFind => 0,
                    C::Replace => 1,
                    _ => 2,
                };
                // From the Navigation pane's box (Ctrl+H, Ctrl+G) without a selection,
                // Find what takes the pane's search text.
                let nav_text = (ctx.memory(|m| m.has_focus(Id::new(navpane::SEARCH_ID)))
                    && !self.nav.search_text().is_empty())
                .then(|| self.nav.search_text().to_owned());
                let seed = self.host.ribbon_state().find_seed.clone().or(nav_text);
                self.open_dialog(DialogRequest::FindReplace { tab });
                self.dialogs.seed_find(seed);
            }
            C::Find => {
                // Word puts a short selection in the search box and searches for it.
                let seed = self.host.ribbon_state().find_seed.clone();
                self.view.navigation_pane = true;
                self.nav.focus_search(seed);
            }
            C::WordCount => {
                let body = self.host.word_count(false);
                let with_notes = self.host.word_count(true);
                self.open_dialog(DialogRequest::WordCount { body, with_notes });
            }
            C::ZoomDialog => self.open_dialog(DialogRequest::Zoom),
            C::SymbolDialog => self.open_dialog(DialogRequest::Symbol),
            C::InsertLink => {
                let init = self.host.link_dialog_init();
                self.open_dialog(DialogRequest::Hyperlink);
                self.dialogs.prefill_link(init);
            }
            C::LanguageDialog => self.open_dialog(DialogRequest::Language { dictionaries: desktop::installed_dictionaries() }),
            C::InsertPicture => self.run_chooser(ctx, frame, "picture", SaveFormat::Docx),
            C::Zoom(z) => {
                let page = self.host.ribbon_state().page.size;
                self.view.apply_zoom(z, page, self.canvas_size);
            }
            C::SetView(mode) => {
                self.view.mode = mode;
                self.dispatch_host_silent(&C::SetView(mode));
            }
            C::Focus => self.view.focus_mode = !self.view.focus_mode,
            C::ToggleRuler => {
                self.view.show_ruler = !self.view.show_ruler;
                self.settings.display.show_ruler = self.view.show_ruler;
                self.mark_settings();
            }
            C::ToggleTableGridlines => {
                self.view.show_table_gridlines = !self.view.show_table_gridlines;
                self.settings.display.show_table_gridlines = self.view.show_table_gridlines;
                self.mark_settings();
            }
            C::ToggleNavigationPane => self.view.navigation_pane = !self.view.navigation_pane,
            C::ShowMarks => {
                self.view.show_marks = !self.view.show_marks;
                self.settings.display.show_all_marks = self.view.show_marks;
                self.mark_settings();
                self.dispatch_host_silent(&C::ShowMarks);
            }
            C::ToggleRibbon => {
                let collapsed = !self.ribbon.is_collapsed();
                self.ribbon.set_collapsed(collapsed);
                self.settings.ribbon.collapsed = collapsed;
                self.mark_settings();
            }
            C::SetRibbonMode(mode) => {
                let collapsed = mode == RibbonMode::TabsOnly;
                self.ribbon.set_collapsed(collapsed);
                self.settings.ribbon.collapsed = collapsed;
                self.mark_settings();
            }
            C::FocusSearch => self.titlebar.focus_search(),
            C::FocusFontName => self.ribbon.request_focus(FocusTarget::FontName),
            C::FocusFontSize => self.ribbon.request_focus(FocusTarget::FontSize),
            C::Escape => {
                if self.backstage_open {
                    self.backstage_open = false;
                } else if self.dialogs.find_active() {
                    // Esc closes Find and Replace while it is the active window (Word).
                    self.dialogs.close_find();
                } else if self.ribbon.overlay_open() {
                    self.ribbon.close_overlay();
                } else if self.view.focus_mode {
                    self.view.focus_mode = false;
                } else {
                    self.dispatch_host_silent(&C::Escape);
                }
            }
            C::NewWindow => {
                // One process per document window: a second process asked for this file
                // would only bring this window to the front and exit (instance routing),
                // so say so instead of starting it.
                if self.host.path().is_some() {
                    self.notify(ctx, "This document is already open in this window; each document has one window.");
                } else if let Err(e) = desktop::spawn_window(&["--new".into()]) {
                    self.show_error("New Window", format!("A new window could not be started: {e}"));
                }
            }
            C::SetEditingMode(mode) => {
                self.editing_mode = mode;
                self.dispatch_host_silent(&C::SetEditingMode(mode));
            }
            C::MoreColors => self.notify(ctx, "Use More Colors... in the Font Color, Underline Color or Shading menus."),
            C::ContextMenu => self.dispatch_host_silent(&cmd),
            cmd => {
                match &cmd {
                    C::SetFont(name) if !name.starts_with('+') => {
                        self.settings.note_recent_font(name);
                        self.mark_settings();
                    }
                    C::InsertSymbol(c) if !c.is_whitespace() && !c.is_control() && *c != crate::command::SOFT_HYPHEN => {
                        self.settings.note_recent_symbol(*c);
                        self.mark_settings();
                    }
                    C::FontColor(choice) => {
                        if let Some(rgb) = choice.rgb() {
                            self.settings.last_font_color = rgb;
                            self.mark_settings();
                        }
                    }
                    C::Highlight(h) if *h != aw_model::Highlight::None => {
                        self.settings.last_highlight = h.as_ooxml().to_owned();
                        self.mark_settings();
                    }
                    C::Shading(choice) | C::TableShading(choice) => {
                        self.settings.last_shading = choice.rgb();
                        self.mark_settings();
                    }
                    _ => {}
                }
                self.dispatch_host(ctx, cmd);
            }
        }
    }

    /// Tell the host about a view change without reporting unhandled commands.
    fn dispatch_host_silent(&mut self, cmd: &AppCommand) {
        let _ = self.host.apply(cmd);
    }

    fn handle_backstage(
        &mut self,
        ctx: &egui::Context,
        frame: &eframe::Frame,
        actions: Vec<BackstageAction>,
    ) {
        let file = self.paths.recent_file();
        for action in actions {
            let result = match action {
                BackstageAction::Command(c) => {
                    self.dispatch(ctx, frame, c);
                    Ok(())
                }
                BackstageAction::SetProperties(p) => {
                    self.host.set_properties(p);
                    Ok(())
                }
                BackstageAction::PinRecent(p, pinned) => self.recent.set_pinned(&file, &p, pinned),
                BackstageAction::RemoveRecent(p) => self.recent.remove(&file, &p),
                BackstageAction::ClearUnpinnedRecent => self.recent.clear_unpinned(&file),
                BackstageAction::CopyPath(p) => {
                    ctx.copy_text(p.display().to_string());
                    self.notify(ctx, "Path copied to the clipboard.");
                    Ok(())
                }
                BackstageAction::OpenFolder(p) => desktop::open_containing_folder(&p),
                BackstageAction::RecoverUnsaved => {
                    let dir = self.paths.autorecover_dir();
                    crate::paths::ensure_dir(&dir)
                        .and_then(|()| desktop::open_uri(&dir.to_string_lossy()))
                }
                BackstageAction::RefreshPrinters => {
                    self.load_printers(ctx);
                    Ok(())
                }
                BackstageAction::SaveAsIn {
                    folder: None,
                    format,
                    ..
                } => {
                    self.run_chooser(ctx, frame, "save", format);
                    Ok(())
                }
                BackstageAction::SaveAsIn {
                    folder: Some(folder),
                    name,
                    format,
                } => {
                    let path = folder.join(format!(
                        "{}.{}",
                        sanitize_file_name(&name),
                        format.extension()
                    ));
                    if path.exists() && self.host.path() != Some(path.as_path()) {
                        let state = self.host.ribbon_state().clone();
                        self.dialogs.open(
                            DialogRequest::Confirm {
                                title: "Confirm Save As".into(),
                                text: format!(
                                    "{} already exists.\nDo you want to replace it?",
                                    file_name(&path)
                                ),
                                token: ConfirmToken::Overwrite { path, format },
                            },
                            &state,
                            &self.view,
                            &self.settings,
                        );
                    } else {
                        self.save_to(ctx, &path, format);
                    }
                    Ok(())
                }
            };
            if let Err(e) = result {
                self.notify(ctx, e.to_string());
            }
        }
    }

    fn handle_dialogs(
        &mut self,
        ctx: &egui::Context,
        frame: &eframe::Frame,
        outcomes: Vec<DialogOutcome>,
    ) {
        for outcome in outcomes {
            match outcome {
                DialogOutcome::Command(c) => self.dispatch(ctx, frame, c),
                DialogOutcome::SaveChoice(SaveChoice::Save) => {
                    self.close_after_save = true;
                    self.save(ctx, frame);
                }
                DialogOutcome::SaveChoice(SaveChoice::DontSave) => {
                    self.allow_close = true;
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
                DialogOutcome::SaveChoice(SaveChoice::Cancel) => self.close_after_save = false,
                DialogOutcome::Settings(s) => {
                    let theme_changed = s.theme != self.settings.theme;
                    self.settings = *s;
                    self.view.units = self.settings.display.units;
                    self.view.show_white_space = self.settings.display.show_white_space;
                    self.view.show_crop_marks = self.settings.display.show_crop_marks;
                    self.view.show_marks = self.settings.display.show_all_marks;
                    self.host.settings_changed(&self.settings);
                    self.mark_settings();
                    if theme_changed {
                        self.apply_theme_mode(ctx);
                    }
                }
                DialogOutcome::Confirmed {
                    token: ConfirmToken::Overwrite { path, format },
                    yes,
                } => {
                    if yes {
                        self.save_to(ctx, &path, format);
                    } else {
                        // "No" cancels a Save that was closing the window.
                        self.close_after_save = false;
                    }
                }
                DialogOutcome::Confirmed {
                    token: ConfirmToken::KeepPlainText { path },
                    yes,
                } => {
                    if yes {
                        self.write_document(ctx, &path, SaveFormat::Txt);
                    } else {
                        // Save in the Word format instead (nothing is written as text).
                        self.run_chooser(ctx, frame, "save", SaveFormat::Docx);
                    }
                }
                DialogOutcome::Confirmed {
                    token: ConfirmToken::SaveWithoutMacros { path, format },
                    yes,
                } => {
                    if yes {
                        self.write_document(ctx, &path, format);
                    } else {
                        // Word returns to Save As to pick a macro-enabled type.
                        self.run_chooser(ctx, frame, "save", format);
                    }
                }
                DialogOutcome::Confirmed {
                    token: ConfirmToken::TextEncoding { path },
                    yes,
                } => {
                    // File Conversion: Yes saves as UTF-8, No keeps the encoding. The
                    // host takes the answer for this save; Keep Text Only? may follow.
                    self.host
                        .apply(&AppCommand::TextFileEncoding { keep: !yes });
                    self.save_to(ctx, &path, SaveFormat::Txt);
                }
                DialogOutcome::Confirmed {
                    token: ConfirmToken::SearchRemainder { query },
                    yes,
                } => {
                    if yes {
                        // Only Yes goes on to the rest of the document: after No or Esc
                        // the next Replace All searches the selection and asks again.
                        self.dispatch(ctx, frame, AppCommand::ReplaceRemainder(query));
                    }
                    // Back to Find and Replace, as in Word.
                    self.dialogs.focus_find();
                }
                DialogOutcome::ConfirmCancelled {
                    token: ConfirmToken::SearchRemainder { .. },
                } => self.dialogs.focus_find(),
                DialogOutcome::ConfirmCancelled { .. } => {
                    // Esc or ✕ on a save question: nothing is saved, and a close that
                    // was waiting for the save stays open.
                    self.close_after_save = false;
                }
                DialogOutcome::BrowseForLink => {
                    self.run_chooser(ctx, frame, "link", SaveFormat::Docx)
                }
            }
        }
    }

    fn load_printers(&mut self, ctx: &egui::Context) {
        if self.printers_rx.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let c = ctx.clone();
        if std::thread::Builder::new()
            .name("printers".into())
            .spawn(move || {
                let _ = tx.send(desktop::list_printers());
                c.request_repaint();
            })
            .is_ok()
        {
            self.printers = PrinterList::Loading;
            self.printers_rx = Some(rx);
        }
    }

    // -----------------------------------------------------------------------------------
    // Frame
    // -----------------------------------------------------------------------------------

    /// Where the keyboard is, for [`Keymap::translate_in`].
    fn input_focus(&self, ctx: &egui::Context) -> InputFocus {
        let focused = ctx.memory(|m| m.focused());
        InputFocus {
            // A Find and Replace button or check box has the keyboard as its boxes do:
            // the document's shortcuts stay out (Word's dialog is a window of its own).
            text_field: focused.is_some_and(|id| egui::TextEdit::load_state(ctx, id).is_some())
                || self.dialogs.find_has_keyboard(ctx),
            popup_open: egui::Popup::is_any_open(ctx),
            backstage: self.backstage_open,
            search_box: focused == Some(Id::new(navpane::SEARCH_ID)),
        }
    }

    fn handle_keyboard(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        if self.dialogs.modal_open() || self.ribbon.modal_open() {
            return;
        }
        let focus = self.input_focus(ctx);
        let (events, mods) = ctx.input(|i| (i.events.clone(), i.modifiers));
        let translated = self.keymap.translate_in(&events, mods, focus);
        // (Alt+letter KeyTips were taken out before the frame, in `order_input`.)
        let consumed: HashSet<usize> = translated
            .iter()
            .flat_map(|t| t.consumed.iter().copied())
            .collect();
        if consumed.is_empty() {
            return;
        }
        ctx.input_mut(|i| {
            let mut k = 0usize;
            i.events.retain(|_| {
                let keep = !consumed.contains(&k);
                k += 1;
                keep
            });
        });
        for t in translated {
            self.dispatch(ctx, frame, t.command);
        }
    }

    /// Before egui sees a frame's input: Word's KeyTips take the keys they use (a lone
    /// Alt, then every key until one is picked; an Alt+letter chord), Alt chords lose
    /// their text, Tab stays inside Find and Replace, and input after a shortcut that
    /// follows typing waits for the next frame, so shortcuts and typing run in the order
    /// they were pressed ([`Keymap::order_cut`]).
    fn order_input(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        let modal = self.dialogs.modal_open() || self.ribbon.modal_open();
        let focus = self.input_focus(ctx);
        // The new events only: the held-back ones went through these filters last frame.
        let new_start = crate::keymap::modifiers_after(&self.deferred_input, self.input_mods);
        // KeyTips need the keyboard; a collapsed group their KeyTip dropped down keeps
        // them (its controls' KeyTips work inside it).
        let popup_ok = !focus.popup_open || self.ribbon.key_tips_in_group();
        let allowed = !modal && !focus.text_field && popup_ok && !focus.backstage;
        let was_showing = self.ribbon.key_tips_showing() || self.backstage.key_tips_showing();
        if focus.backstage && !modal && !focus.text_field && !focus.popup_open {
            // Backstage's own KeyTips (Word: Alt, F, then I Info, A Save As, P Print ...).
            let host = &*self.host;
            let supports = |c: &AppCommand| host.supports(c);
            let backstage = &mut self.backstage;
            let commands = &mut self.key_tip_commands;
            self.key_tips.filter(&mut raw.events, true, &mut |k| {
                let (showing, run) = backstage.key_tip(k, &supports)?;
                commands.extend(run);
                Some(showing)
            });
        } else {
            let state = self.host.ribbon_state().clone();
            let host = &*self.host;
            let supports = |c: &AppCommand| host.supports(c);
            self.ribbon
                .set_qat(chrome::qat_commands(&self.settings.ribbon, &supports));
            ribbon_key_tips(
                &mut self.key_tips,
                &mut self.ribbon,
                &self.keymap,
                &mut raw.events,
                allowed,
                &state,
                &supports,
                &mut self.key_tip_commands,
            );
        }
        let showing = self.ribbon.key_tips_showing() || self.backstage.key_tips_showing();
        if showing != was_showing || !self.key_tip_commands.is_empty() {
            ctx.request_repaint();
        }
        self.keep_tab_in_surface(ctx, &mut raw.events, modal);
        crate::keymap::drop_alt_chord_text(&mut raw.events, new_start);
        let start = self.input_mods;
        if !self.deferred_input.is_empty() {
            let mut events = std::mem::take(&mut self.deferred_input);
            events.append(&mut raw.events);
            raw.events = events;
        }
        if !modal {
            let mods = crate::keymap::modifiers_after(&raw.events, start);
            if let Some(at) = self.keymap.order_cut(&raw.events, mods, focus) {
                // egui follows the modifiers through the events, so this frame ends with
                // the state at the cut (a click before Ctrl+B is no Ctrl+click).
                self.deferred_input = raw.events.split_off(at);
                ctx.request_repaint();
            }
        }
        self.input_mods = crate::keymap::modifiers_after(&raw.events, start);
    }

    /// Tab and Shift+Tab stay inside the surface that has the keyboard, as in Word: an
    /// open drop-down or menu goes round its own items (one with none takes no Tab),
    /// Find and Replace round its controls, and Backstage round its own items. They never
    /// reach the title bar's caption buttons (which take no keyboard focus at all).
    fn keep_tab_in_surface(
        &mut self,
        ctx: &egui::Context,
        events: &mut Vec<egui::Event>,
        modal: bool,
    ) {
        if ui_kit::keep_tab_in_popup(ctx, events) {
            return;
        }
        if modal {
            // egui keeps the keyboard inside the modal dialog's layer.
            return;
        }
        self.dialogs.keep_tab_in_find(ctx, events);
        if self.backstage_open && !self.dialogs.find_has_keyboard(ctx) {
            ui_kit::keep_tab_in_ring(ctx, events, self.backstage.tab_ring());
        }
        // The Navigation pane's resize edge is one of egui's Tab stops, with nothing to
        // show for it: the keyboard goes on past it.
        let invisible = [Id::new(navpane::PANEL_ID).with("__resize")];
        ui_kit::skip_invisible_stops(ctx, events, &invisible, &mut self.last_tab_shift);
    }

    fn handle_wheel_zoom(&mut self, ctx: &egui::Context, canvas: Rect) {
        // Word steps 10% per Ctrl+wheel notch. The raw events are used, not egui's
        // smoothed `zoom_delta` (which keeps decaying for frames after one notch): a mouse
        // wheel's line/page steps count one notch per frame that has them (some X servers
        // send two events per click); smooth touchpad deltas and pinches accumulate.
        let (over, line, smooth) = ctx.input(|i| {
            let over = i.pointer.hover_pos().is_some_and(|p| canvas.contains(p));
            let mut line = 0.0f32;
            let mut smooth = 0.0f32;
            for e in &i.events {
                match e {
                    egui::Event::MouseWheel {
                        unit,
                        delta,
                        modifiers,
                        ..
                    } if modifiers.command || modifiers.ctrl => match unit {
                        egui::MouseWheelUnit::Line | egui::MouseWheelUnit::Page => line += delta.y,
                        egui::MouseWheelUnit::Point => smooth += delta.y / 50.0 * 0.08,
                    },
                    egui::Event::Zoom(f) if f.is_finite() && *f > 0.0 => smooth += f.ln(),
                    _ => {}
                }
            }
            (over, line, smooth)
        });
        if !over {
            self.zoom_accum = 0.0;
            return;
        }
        let page = self.host.ribbon_state().page.size;
        if line != 0.0 {
            let cmd = if line > 0.0 {
                ZoomCommand::In
            } else {
                ZoomCommand::Out
            };
            self.view.apply_zoom(cmd, page, self.canvas_size);
            self.zoom_accum = 0.0;
            return;
        }
        self.zoom_accum += smooth;
        while self.zoom_accum > 0.08 {
            self.view
                .apply_zoom(ZoomCommand::In, page, self.canvas_size);
            self.zoom_accum -= 0.08;
        }
        while self.zoom_accum < -0.08 {
            self.view
                .apply_zoom(ZoomCommand::Out, page, self.canvas_size);
            self.zoom_accum += 0.08;
        }
    }

    fn close_guard(&mut self, ctx: &egui::Context) {
        if !ctx.input(|i| i.viewport().close_requested()) || self.allow_close {
            return;
        }
        if self.host.is_dirty() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            if !self.dialogs.save_prompt_open() {
                let name = self.host.title();
                self.open_dialog(DialogRequest::SaveChanges { name });
            }
        }
    }

    fn background(&mut self, ctx: &egui::Context) {
        self.fonts.poll();
        if let Some(rx) = &self.printers_rx
            && let Ok(list) = rx.try_recv()
        {
            self.printers = PrinterList::Loaded(list);
            self.printers_rx = None;
        }
        if let Some(m) = &self.scheme_monitor
            && let Some(scheme) = m.poll()
            && self.effective_theme() == ThemeMode::System
        {
            self.set_dark(ctx, scheme.0.unwrap_or(false));
        }
        if let Some(server) = &self.instance {
            server.set_current(self.host.path());
            for event in server.poll() {
                match event {
                    instance::Event::Focus => ctx.send_viewport_cmd(ViewportCommand::Focus),
                }
            }
        }
        let now = ctx.input(|i| i.time);
        // AutoRecover.
        let interval = f64::from(self.settings.save.clamped_minutes()) * 60.0;
        if self.settings.save.autorecover_enabled
            && self.host.is_dirty()
            && now - self.last_autorecover > interval
        {
            self.last_autorecover = now;
            match self.host.autorecover(&self.paths.autorecover_dir()) {
                Ok(Some(p)) => log::info!("AutoRecover snapshot {}", p.display()),
                Ok(None) => {}
                Err(e) => log::warn!("AutoRecover failed: {e}"),
            }
        }
        if self.settings.save.autorecover_enabled {
            ctx.request_repaint_after(Duration::from_secs(60));
        }
        // AutoSave: about two seconds after the last edit (word-features §1.1), so a run
        // of typing is saved once when it pauses instead of on every keystroke.
        let input = ctx.input(|i| {
            i.events.iter().any(|e| {
                matches!(
                    e,
                    egui::Event::Text(_)
                        | egui::Event::Key { pressed: true, .. }
                        | egui::Event::Paste(_)
                        | egui::Event::Cut
                        | egui::Event::Ime(_)
                        | egui::Event::PointerButton { pressed: true, .. }
                )
            })
        });
        if input {
            self.last_input = now;
        }
        if self.autosave && self.host.is_dirty() {
            let quiet = now - self.last_input;
            if quiet >= AUTOSAVE_DELAY && now - self.last_autosave >= AUTOSAVE_DELAY {
                self.last_autosave = now;
                if let Some(path) = self.host.path().map(Path::to_path_buf) {
                    let format = self.host.file_format();
                    let why = if crate::paths::is_read_only_file(&path) {
                        Some(READ_ONLY_AUTOSAVE)
                    } else {
                        autosave_unavailable(format, self.host.save_check(&path, format))
                    };
                    if let Some(why) = why {
                        // Never save silently what the format would drop (Word offers
                        // AutoSave for Word documents only).
                        self.autosave = false;
                        self.notify(ctx, why);
                    } else if let Err(e) = self.host.save(&path, format) {
                        self.autosave = false;
                        self.show_error("AutoSave", format!("AutoSave was turned off: {e}"));
                    }
                }
            } else {
                // Wake up when the pause is long enough, even if nothing else repaints.
                let wait =
                    (AUTOSAVE_DELAY - quiet).max(AUTOSAVE_DELAY - (now - self.last_autosave));
                ctx.request_repaint_after(Duration::from_secs_f64(
                    wait.clamp(0.05, AUTOSAVE_DELAY),
                ));
            }
        }
        // Remember the window size; save settings at most every two seconds.
        let (size, maximized) = ctx.input(|i| {
            (
                i.viewport().inner_rect.map(|r| r.size()),
                i.viewport().maximized.unwrap_or(false),
            )
        });
        if self.screenshot.is_none()
            && let Some(size) = size
        {
            let new = (!maximized)
                .then_some([size.x.round(), size.y.round()])
                .or(self.settings.window.size);
            if new != self.settings.window.size || maximized != self.settings.window.maximized {
                self.settings.window.size = new;
                self.settings.window.maximized = maximized;
                self.settings_dirty = true;
            }
        }
        if self.settings_dirty && now - self.settings_saved_at > 2.0 && self.screenshot.is_none() {
            self.settings_saved_at = now;
            self.save_settings_now();
        }
        if let Some((_, until)) = &self.message
            && message_expired(*until, self.message_sticky, self.last_input, now)
        {
            self.message = None;
            self.message_sticky = false;
        }
        // Window title.
        let read_only = self.file_is_read_only();
        let title = identity::window_title(&document_title(&self.host.title(), read_only));
        if title != self.window_title {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.window_title = title;
        }
    }

    fn startup_actions(&mut self, ctx: &egui::Context) {
        if self.frame_no != 2 {
            return;
        }
        let dialog = self.startup_dialog.take();
        let files = std::mem::take(&mut self.pending_files);
        let mut iter = files.into_iter();
        if let Some(first) = iter.next() {
            self.open_path(ctx, &first);
        }
        for rest in iter {
            let path = desktop::absolute_path(&rest);
            if !instance::focus_owner(&self.paths.runtime_dir, &path)
                && let Err(e) = desktop::spawn_window(&["--".into(), path.into_os_string()])
            {
                log::warn!("could not open another window: {e}");
            }
        }
        // A window showing a new document takes the next number (Document2 ...);
        // screenshots and smoke tests stay at Document1.
        if self.host.path().is_none()
            && self.screenshot.is_none()
            && !self.ui_smoke
            && let Ok(dir) = self.paths.ensure_runtime_dir()
        {
            let n = instance::next_untitled_number(dir);
            self.host.set_untitled_number(n);
        }
        // `--dialog`, after the file is open so it shows that document's values.
        if let Some(request) = dialog {
            let request = match request {
                DialogRequest::WordCount { .. } => DialogRequest::WordCount {
                    body: self.host.word_count(false),
                    with_notes: self.host.word_count(true),
                },
                DialogRequest::SaveChanges { .. } => DialogRequest::SaveChanges {
                    name: self.host.title(),
                },
                other => other,
            };
            let link = request == DialogRequest::Hyperlink;
            self.open_dialog(request);
            if link {
                self.dialogs.prefill_link(self.host.link_dialog_init());
            }
        }
    }

    fn qa_hooks(&mut self, ctx: &egui::Context) {
        let qa_busy = self.qa.active && (!self.qa.steps.is_empty() || self.qa.wait > 0);
        let qa_settled = self.qa.done_frame.is_none_or(|f| self.frame_no >= f + 4);
        if let Some(shot) = &mut self.screenshot {
            ctx.request_repaint();
            if !shot.requested && self.frame_no >= shot.at_frame && !qa_busy && qa_settled {
                shot.requested = true;
                ctx.send_viewport_cmd(ViewportCommand::Screenshot(egui::UserData::default()));
            }
            let image = ctx.input(|i| {
                i.events.iter().find_map(|e| match e {
                    egui::Event::Screenshot { image, .. } => Some(image.clone()),
                    _ => None,
                })
            });
            if let Some(image) = image {
                let path = shot.path.clone();
                match save_png(&image, &path) {
                    Ok(()) => crate::stdio::out!(
                        "screenshot {}x{} -> {}",
                        image.size[0],
                        image.size[1],
                        path.display()
                    ),
                    Err(e) => {
                        crate::stdio::err!("screenshot failed: {e}");
                        SCREENSHOT_FAILED.store(true, Ordering::SeqCst);
                    }
                }
                self.allow_close = true;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            } else if shot.requested && self.frame_no > shot.at_frame + 240 {
                crate::stdio::err!("screenshot failed: no image arrived");
                SCREENSHOT_FAILED.store(true, Ordering::SeqCst);
                self.allow_close = true;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
        if self.ui_smoke && self.frame_no >= 2 {
            if let Some(path) = std::env::var_os(identity::UI_SMOKE_REPORT_ENV) {
                let report = serde_json::json!({
                    "app_id": identity::APP_ID,
                    "title": self.window_title,
                    "frames": self.frame_no,
                    "pixels_per_point": ctx.pixels_per_point(),
                    "dark": self.dark,
                    "ribbon_tab": format!("{:?}", self.ribbon.active_tab()),
                });
                if let Err(e) =
                    crate::paths::write_atomic(Path::new(&path), report.to_string().as_bytes())
                {
                    crate::stdio::err!("ui smoke report: {e}");
                }
            }
            self.ui_smoke = false;
            self.allow_close = true;
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }
}

impl WordApp {
    /// QA input steps become real input events (the same path as the keyboard/mouse).
    fn inject_qa_input(&mut self, raw: &mut egui::RawInput) {
        use crate::engine::qa::Step;
        self.qa.injected = false;
        // The script stands in for a user at this window: without a window manager (Xvfb)
        // the window never gets focus, and egui gives keyboard focus up in an unfocused
        // window, so typed text would never reach the document.
        if self.qa.active && !self.qa.steps.is_empty() {
            raw.focused = true;
        }
        // Frame 2 opens the command-line files; start after that.
        if !self.qa.active || self.frame_no < 4 || self.qa.wait > 0 {
            return;
        }
        if !self.qa.steps.front().is_some_and(Step::is_input) {
            return;
        }
        let Some(step) = self.qa.steps.pop_front() else {
            return;
        };
        self.qa.injected = true;
        self.qa.done_frame = Some(self.frame_no + 1);
        match step {
            Step::Text(t) => raw.events.push(egui::Event::Text(t)),
            Step::Key(key, modifiers) => raw.events.extend(qa_key_events(key, modifiers)),
            Step::Click {
                x,
                y,
                count,
                secondary,
            } => {
                let pos = pos2(x, y);
                let button = if secondary {
                    egui::PointerButton::Secondary
                } else {
                    egui::PointerButton::Primary
                };
                raw.events.push(egui::Event::PointerMoved(pos));
                for _ in 0..count.max(1) {
                    for pressed in [true, false] {
                        raw.events.push(egui::Event::PointerButton {
                            pos,
                            button,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        });
                    }
                }
            }
            _ => {}
        }
    }

    /// Run the next non-input QA step (one per frame).
    fn run_qa_step(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        use crate::engine::qa::Step;
        if !self.qa.active || self.frame_no < 4 {
            return;
        }
        ctx.request_repaint();
        if self.qa.wait > 0 {
            self.qa.wait -= 1;
            return;
        }
        if self.qa.injected {
            return;
        }
        let next_is_command = self.qa.steps.front().is_some_and(|s| !s.is_input());
        if next_is_command && let Some(step) = self.qa.steps.pop_front() {
            self.qa.done_frame = Some(self.frame_no);
            let report = |what: &str, r: Result<(), HostError>| match r {
                Ok(()) => crate::stdio::out!("qa: {what}: ok"),
                Err(e) => {
                    crate::stdio::err!("qa: {what}: {e}");
                    QA_FAILED.store(true, Ordering::SeqCst);
                }
            };
            match step {
                Step::Wait(n) => self.qa.wait = n,
                Step::Save(path, format) => {
                    let r = self.host.save(&path, format);
                    report(&format!("save {}", path.display()), r);
                }
                Step::ExportPdf(path) => {
                    let r = self
                        .host
                        .export_pdf(&path, &crate::command::PdfOptions::default());
                    report(&format!("export-pdf {}", path.display()), r);
                }
                Step::Open(path) => {
                    let r = self.host.open(&path);
                    report(&format!("open {}", path.display()), r);
                }
                Step::Print => {
                    let r = self.host.print(&crate::engine::qa::print_settings());
                    report("print", r);
                }
                Step::Command(c) => {
                    crate::stdio::out!("qa: {}", c.title());
                    self.dispatch(ctx, frame, c);
                }
                Step::Text(_) | Step::Key(..) | Step::Click { .. } => {}
            }
            return;
        }
        if self.qa.steps.is_empty()
            && self.qa.exit
            && self.screenshot.is_none()
            && self.qa.done_frame.is_none_or(|f| self.frame_no >= f + 3)
        {
            crate::stdio::out!("qa: done");
            self.qa.active = false;
            self.allow_close = true;
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }
}

impl eframe::App for WordApp {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // Frame timing for performance checks (`AXENTRA_WORD_LOG=debug`): frames with
        // keyboard input and frames over 16 ms are logged with their UI-thread time.
        let frame_timing = log::log_enabled!(target: "axentra_word::frames", log::Level::Debug)
            .then(|| {
                let typed = ctx.input(|i| {
                    i.events.iter().any(|e| {
                        matches!(
                            e,
                            egui::Event::Text(_) | egui::Event::Key { pressed: true, .. }
                        )
                    })
                });
                (std::time::Instant::now(), typed)
            });
        self.frame_no += 1;
        self.view.focus_at_start = ctx.memory(|m| m.focused());
        let find_was_open = self.dialogs.find_open();
        self.background(&ctx);
        self.poll_chooser(&ctx);
        self.startup_actions(&ctx);
        for c in std::mem::take(&mut self.key_tip_commands) {
            let file = matches!(c, AppCommand::ShowBackstage(_)) && !self.backstage_open;
            self.dispatch(&ctx, frame, c);
            if file && self.backstage_open {
                // Alt, F: File opens with its KeyTips showing, as in Word.
                self.backstage.show_key_tips(true);
                self.key_tips.showing = true;
            }
        }
        self.handle_keyboard(&ctx, frame);
        strip_text_box_emacs_keys(&ctx);
        self.close_guard(&ctx);

        let t = self.tokens();
        self.view.colors = t.canvas_colors(self.view.focus_mode);
        self.view.dark = self.dark;
        let was_modal = self.view.modal;
        self.view.modal = self.dialogs.modal_open() || self.ribbon.modal_open();
        self.view.modal_just_closed = was_modal && !self.view.modal;
        self.view.find_dialog = self.dialogs.find_open();
        let window = ctx.content_rect();
        let mut commands: Vec<AppCommand> = Vec::new();
        let state = self.host.ribbon_state().clone();
        self.ribbon.sync_context(state.context);
        let status = self.host.status();
        let host_title = self.host.title();
        let host_path = self.host.path().map(Path::to_path_buf);
        let read_only_file = self.file_is_read_only();
        let shown_title = document_title(&host_title, read_only_file);
        let dirty = self.host.is_dirty();

        // Title bar.
        let mut settings_changed = false;
        let last_font_color = self.settings.last_font_color;
        let last_highlight = self.settings.last_highlight.clone();
        let last_shading = self.settings.last_shading;
        egui::Panel::top("titlebar")
            .exact_size(chrome::TITLE_HEIGHT)
            .frame(Frame::NONE)
            .show_separator_line(false)
            .show(ui, |ui| {
                let host = &*self.host;
                let supports = |c: &AppCommand| host.supports(c);
                let mut cx = TitleCx {
                    tokens: t,
                    icons: &mut self.icons,
                    keymap: &self.keymap,
                    model: &self.ribbon.model,
                    state: &state,
                    title: &shown_title,
                    read_only: read_only_file,
                    path: host_path.as_deref(),
                    dirty,
                    autosave: self.autosave,
                    user_name: &self.settings.user_name,
                    user_initials: &self.settings.user_initials,
                    qat: &mut self.settings.ribbon,
                    settings_changed: &mut settings_changed,
                    supports: &supports,
                    quick_color: &|target| {
                        ribbon::quick_color_command(
                            target,
                            last_font_color,
                            &last_highlight,
                            last_shading,
                        )
                    },
                    search_key_tip: self.ribbon.search_badge(),
                    qat_key_tips: self.ribbon.qat_badges(),
                    modal: self.dialogs.modal_open() || self.ribbon.modal_open(),
                    out: &mut commands,
                };
                self.titlebar.show(ui, &mut cx);
            });

        let mut backstage_actions = Vec::new();
        if self.backstage_open {
            egui::CentralPanel::default()
                .frame(Frame::NONE.fill(t.ribbon))
                .show(ui, |ui| {
                    let host = &*self.host;
                    let supports = |c: &AppCommand| host.supports(c);
                    let mut cx = BackstageCx {
                        tokens: t,
                        icons: &mut self.icons,
                        title: &host_title,
                        path: host_path.as_deref(),
                        dirty,
                        state: &state,
                        status: &status,
                        properties: host.properties(),
                        recent: &self.recent,
                        settings: &self.settings,
                        home_dir: &self.paths.home_dir,
                        documents_dir: self.documents_dir.clone(),
                        templates: &self.templates,
                        templates_dir: self.paths.templates_dir(),
                        printers: &self.printers,
                        suggested_name: host.suggested_file_name(),
                        page_sizes: host.page_sizes(),
                        supports: &supports,
                        out: &mut backstage_actions,
                    };
                    self.backstage.show(ui, &mut cx);
                    if let Some((index, rect, clip)) = self.backstage.take_preview() {
                        let painter = ui.painter().with_clip_rect(clip);
                        self.host.paint_page_thumbnail(&painter, index, rect);
                    }
                });
        } else {
            let focus = self.view.focus_mode;
            let mut tab_row_rect = Rect::NOTHING;
            if !focus {
                egui::Panel::top("ribbon.tabs")
                    .exact_size(ribbon::TAB_ROW_HEIGHT)
                    .frame(Frame::NONE)
                    .show_separator_line(false)
                    .show(ui, |ui| {
                        tab_row_rect = ui.max_rect();
                        let host = &*self.host;
                        let supports = |c: &AppCommand| host.supports(c);
                        let families: &[String] = self.fonts.families();
                        let mut cx = RibbonCx {
                            tokens: t,
                            icons: &mut self.icons,
                            keymap: &self.keymap,
                            state: &state,
                            view: &self.view,
                            supports: &supports,
                            settings: &self.settings,
                            font_families: families,
                            fonts_loading: self.fonts.loading(),
                            editing_mode: self.editing_mode,
                            out: &mut commands,
                        };
                        self.ribbon.show_tab_row(ui, &mut cx);
                    });
                if !self.ribbon.is_collapsed() {
                    egui::Panel::top("ribbon.body")
                        .exact_size(ribbon::BODY_HEIGHT)
                        .frame(Frame::NONE)
                        .show_separator_line(false)
                        .show(ui, |ui| {
                            let host = &*self.host;
                            let supports = |c: &AppCommand| host.supports(c);
                            let families: &[String] = self.fonts.families();
                            let mut cx = RibbonCx {
                                tokens: t,
                                icons: &mut self.icons,
                                keymap: &self.keymap,
                                state: &state,
                                view: &self.view,
                                supports: &supports,
                                settings: &self.settings,
                                font_families: families,
                                fonts_loading: self.fonts.loading(),
                                editing_mode: self.editing_mode,
                                out: &mut commands,
                            };
                            self.ribbon.show_body(ui, &mut cx);
                        });
                } else {
                    // A thin rule under the tabs, as Word draws in "Show tabs only".
                    egui::Panel::top("ribbon.rule")
                        .exact_size(1.0)
                        .frame(Frame::NONE.fill(t.divider))
                        .show_separator_line(false)
                        .show(ui, |_| {});
                }
                egui::Panel::bottom("statusbar")
                    .exact_size(statusbar::STATUS_HEIGHT)
                    .frame(Frame::NONE)
                    .show_separator_line(false)
                    .show(ui, |ui| {
                        let host = &*self.host;
                        let supports = |c: &AppCommand| host.supports(c);
                        let message = self.message.as_ref().map(|(m, _)| m.clone());
                        let mut cx = StatusCx {
                            tokens: t,
                            icons: &mut self.icons,
                            status: &status,
                            view: &self.view,
                            items: &mut self.settings.status_bar,
                            settings_changed: &mut settings_changed,
                            message: message.as_deref(),
                            track_changes: state.track_changes,
                            supports: &supports,
                            out: &mut commands,
                        };
                        statusbar::show(ui, &mut cx);
                    });
            }
            if self.view.navigation_pane && !focus {
                egui::Panel::left(navpane::PANEL_ID)
                    .default_size(navpane::DEFAULT_WIDTH)
                    .size_range(200.0..=520.0)
                    .resizable(true)
                    .frame(Frame::NONE.fill(t.ribbon))
                    .show_separator_line(false)
                    .show(ui, |ui| {
                        let mut thumbs = Vec::new();
                        let mut cx = NavCx {
                            tokens: t,
                            icons: &mut self.icons,
                            outline: self.host.outline(),
                            search: status.search,
                            results: self.host.search_results(navpane::MAX_RESULTS),
                            pages: self.host.page_sizes(),
                            current_page: (status.page as usize).saturating_sub(1),
                            thumbs: &mut thumbs,
                            out: &mut commands,
                        };
                        if !self.nav.show(ui, &mut cx) {
                            self.view.navigation_pane = false;
                            commands.push(AppCommand::ClearSearch);
                        }
                        for (index, rect, clip) in thumbs {
                            let painter = ui.painter().with_clip_rect(clip);
                            self.host.paint_page_thumbnail(&painter, index, rect);
                        }
                    });
            }
            let mut canvas_rect = Rect::NOTHING;
            egui::CentralPanel::default()
                .frame(Frame::NONE.fill(self.view.colors.canvas))
                .show(ui, |ui| {
                    canvas_rect = ui.max_rect();
                    self.canvas_size = canvas_rect.size();
                    let view = self.view.clone();
                    self.host.ui_canvas(ui, &view);
                });
            self.handle_wheel_zoom(&ctx, canvas_rect);

            // The collapsed ribbon shown temporarily over the document.
            if self.ribbon.overlay_open() && tab_row_rect.is_finite() {
                let area_rect = Rect::from_min_size(
                    pos2(window.left(), tab_row_rect.bottom()),
                    vec2(window.width(), ribbon::BODY_HEIGHT),
                );
                let before = commands.len();
                let resp = egui::Area::new(Id::new("ribbon.overlay"))
                    .order(egui::Order::Foreground)
                    .fixed_pos(area_rect.min)
                    .show(&ctx, |ui| {
                        let (r, _) = ui.allocate_exact_size(area_rect.size(), egui::Sense::hover());
                        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r));
                        let host = &*self.host;
                        let supports = |c: &AppCommand| host.supports(c);
                        let families: &[String] = self.fonts.families();
                        let mut cx = RibbonCx {
                            tokens: t,
                            icons: &mut self.icons,
                            keymap: &self.keymap,
                            state: &state,
                            view: &self.view,
                            supports: &supports,
                            settings: &self.settings,
                            font_families: families,
                            fonts_loading: self.fonts.loading(),
                            editing_mode: self.editing_mode,
                            out: &mut commands,
                        };
                        self.ribbon.show_body(&mut child, &mut cx);
                        child.painter().hline(
                            r.x_range(),
                            r.bottom() - 0.5,
                            egui::Stroke::new(1.0, t.divider),
                        );
                    });
                // A drop-down opened from it is drawn over it, however often opened.
                ui_kit::keep_under_popups(&ctx, resp.response.layer_id);
                let clicked_outside = ctx.input(|i| i.pointer.any_pressed())
                    && ctx.input(|i| i.pointer.interact_pos()).is_some_and(|p| {
                        !resp.response.rect.contains(p) && !tab_row_rect.contains(p)
                    })
                    && !egui::Popup::is_any_open(&ctx)
                    && !self.ribbon.modal_open();
                if commands.len() > before || clicked_outside {
                    self.ribbon.close_overlay();
                }
            }
        }

        // The ribbon's More Colors dialog, drawn outside the ribbon panels so it stays up
        // when the collapsed-ribbon overlay that opened it closes.
        if self.ribbon.modal_open() {
            let host = &*self.host;
            let supports = |c: &AppCommand| host.supports(c);
            let mut cx = RibbonCx {
                tokens: t,
                icons: &mut self.icons,
                keymap: &self.keymap,
                state: &state,
                view: &self.view,
                supports: &supports,
                settings: &self.settings,
                font_families: self.fonts.families(),
                fonts_loading: self.fonts.loading(),
                editing_mode: self.editing_mode,
                out: &mut commands,
            };
            self.ribbon.show_dialogs(&ctx, &mut cx);
        }

        if settings_changed {
            self.mark_settings();
        }
        // Dialogs.
        let mut outcomes = Vec::new();
        {
            let families: &[String] = self.fonts.families();
            let host = &*self.host;
            let supports = |c: &AppCommand| host.supports(c);
            let mut cx = DialogCx {
                tokens: t,
                icons: &mut self.icons,
                state: &state,
                view: &self.view,
                settings: &self.settings,
                keymap: &self.keymap,
                font_families: families,
                supports: &supports,
                selection_rect: self.host.selection_screen_rect(),
                out: &mut outcomes,
            };
            self.dialogs.show(&ctx, &mut cx);
        }

        // Window frame: resize grips and a hairline border.
        window_chrome::resize_grips(&ctx, window);
        window_chrome::window_border(&ctx, window, t);

        for c in commands {
            self.dispatch(&ctx, frame, c);
        }
        self.handle_backstage(&ctx, frame, backstage_actions);
        self.handle_dialogs(&ctx, frame, outcomes);
        // Requests from the document (context menu: Font..., Paragraph..., Link...).
        for c in crate::engine::take_shell_requests() {
            self.dispatch(&ctx, frame, c);
        }
        // Find and Replace closed (Cancel, ✕ or Esc): the document has the keyboard
        // again, as in Word, without a click into it first.
        if find_was_open
            && !self.dialogs.find_open()
            && !self.dialogs.modal_open()
            && let Some(id) = self.host.focus_id()
        {
            ctx.memory_mut(|m| m.request_focus(id));
        }
        self.run_qa_step(&ctx, frame);
        self.qa_hooks(&ctx);
        if let Some((started, typed)) = frame_timing {
            let ms = started.elapsed().as_secs_f64() * 1000.0;
            if typed || ms > 16.0 {
                log::debug!(
                    target: "axentra_word::frames",
                    "frame {}: {ms:.2} ms in ui(){}; previous frame CPU {:.2} ms",
                    self.frame_no,
                    if typed { " (key input)" } else { "" },
                    frame.info().cpu_usage.unwrap_or(0.0) * 1000.0
                );
            }
        }
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        // Screenshots must not depend on where the virtual display's pointer happens to be.
        if self.screenshot.is_some() {
            raw_input.events.retain(|e| {
                !matches!(
                    e,
                    egui::Event::PointerMoved(_)
                        | egui::Event::PointerButton { .. }
                        | egui::Event::MouseMoved(_)
                )
            });
        }
        self.inject_qa_input(raw_input);
        if ui_kit::take_menu_enter(ctx) {
            // A menu row's KeyTip was picked last frame: Enter runs it.
            raw_input.events.push(egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: Some(egui::Key::Enter),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            });
        }
        self.order_input(ctx, raw_input);
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        let c = self.tokens().ribbon;
        egui::Rgba::from(c).to_array()
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if self.screenshot.is_none()
            && (self.settings_dirty || !self.paths.settings_file().exists())
        {
            self.save_settings_now();
        }
        self.dialogs.close_all();
    }
}

/// The status line after a save to `path`: "Saved to ...", after the save's `notes` (what
/// it could not keep) when there are any, so they are read first. Returns whether it is a
/// warning ([`WordApp::warn`]).
/// The ribbon's KeyTips over one frame's input (before egui sees it): the keys they use
/// are taken out, and what they run goes to `commands`.
#[allow(clippy::too_many_arguments)]
fn ribbon_key_tips(
    filter: &mut crate::keymap::KeyTips,
    ribbon: &mut RibbonUi,
    keymap: &Keymap,
    events: &mut Vec<egui::Event>,
    allowed: bool,
    state: &crate::host::RibbonState,
    supports: &dyn Fn(&AppCommand) -> bool,
    commands: &mut Vec<AppCommand>,
) {
    // The ribbon can bring its KeyTips back by itself (Esc in a drop-down a collapsed
    // group's KeyTip opened goes back to the group's KeyTips): the keys are KeyTips again.
    if ribbon.key_tips_showing() {
        filter.showing = true;
    }
    filter.filter(events, allowed, &mut |k| {
        // Alt+Q (Search) and Alt+X (Unicode) are shortcuts of their own.
        if let crate::keymap::KeyTipKey::Chord(c) = k
            && let Some(key) = egui::Key::from_name(&c.to_string())
            && keymap
                .lookup(key, Some(key), crate::keymap::Mods::ALT, false)
                .is_some()
        {
            return None;
        }
        ribbon.key_tip(k, state, supports, commands)
    });
}

/// A scripted key press (`--run-commands key:...`) as the window's (patched) egui-winit
/// delivers it: Ctrl+X and Ctrl+C come as Cut and Copy followed by their key event, so
/// `key:ctrl+x` cuts as the keyboard does (Ctrl+V needs no event of its own: the paste
/// shortcut alone reads the clipboard).
fn qa_key_events(key: egui::Key, modifiers: egui::Modifiers) -> Vec<egui::Event> {
    let mut events = vec![egui::Event::ModifiersChanged(modifiers)];
    if modifiers.command {
        match key {
            egui::Key::X => events.push(egui::Event::Cut),
            egui::Key::C => events.push(egui::Event::Copy),
            _ => {}
        }
    }
    for pressed in [true, false] {
        events.push(egui::Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers,
        });
    }
    events.push(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
    events
}

pub fn saved_message(path: &Path, notes: &[String]) -> (String, bool) {
    let saved = format!("Saved to {}", path.display());
    if notes.is_empty() {
        return (saved, false);
    }
    (format!("{} {saved}.", notes.join(" ")), true)
}

/// Whether a status message shown until `until` is gone at `now`: a warning (`sticky`)
/// stays up after that until the next key or click (`last_input`).
pub fn message_expired(until: f64, sticky: bool, last_input: f64, now: f64) -> bool {
    now > until && (!sticky || last_input > until)
}

/// egui's text box has Emacs keys Word doesn't: Ctrl+H deletes a character, Ctrl+K and
/// Ctrl+U the rest of the line or all before the caret, Ctrl+W a word. They are taken out
/// while a box has the keyboard, in every box, dialogs' too (Ctrl+W, Close, has already
/// run as a shortcut; in the Navigation pane's box Ctrl+H is Replace). Find and
/// Replace's own boxes take Ctrl+H themselves, to pick the Replace tab.
pub(crate) fn strip_text_box_emacs_keys(ctx: &egui::Context) {
    let Some(id) = ctx.memory(|m| m.focused()) else {
        return;
    };
    if egui::TextEdit::load_state(ctx, id).is_none() {
        return;
    }
    let find_box = crate::dialogs::is_find_field(id);
    ctx.input_mut(|i| {
        i.events.retain(|e| {
            !matches!(e, egui::Event::Key { key, pressed: true, modifiers, .. }
            if modifiers.ctrl
                && match key {
                    egui::Key::K | egui::Key::U | egui::Key::W => true,
                    // Find and Replace takes exactly Ctrl+H (the Replace tab).
                    egui::Key::H => !(find_box && !modifiers.shift && !modifiers.alt),
                    _ => false,
                })
        })
    });
}

/// The status-bar note for a command this build hides (reached through a shortcut).
pub fn unavailable_note(cmd: &AppCommand) -> String {
    format!("{} isn't available in this version.", cmd.title())
}

/// Light or dark for a theme choice ("Use system setting" asks the desktop).
pub fn resolve_dark(mode: ThemeMode) -> bool {
    match mode {
        ThemeMode::Light => false,
        ThemeMode::Dark => true,
        ThemeMode::System => desktop::system_scheme().0.unwrap_or(false),
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// Why AutoSave is off for a write-protected file.
pub const READ_ONLY_AUTOSAVE: &str = "AutoSave is off: this file is read-only. Save it with a new name or in a different location to turn AutoSave on.";

/// The document name as the title bars show it: Word adds "(Read-Only)" when the file
/// can't be written ("Report (Read-Only) - Word").
pub fn document_title(name: &str, read_only: bool) -> String {
    if read_only {
        format!("{name} (Read-Only)")
    } else {
        name.to_owned()
    }
}

/// The folder a file chooser of `kind` starts in. Save As and Export to PDF start in the
/// document's own folder, as in Word (for a read-only file too, so the copy lands beside
/// it, and with zenity the existing file's name then shows in the Name box); an unsaved
/// document recovered from a file starts in `recovered_from`, that file's folder (see
/// [`DocumentHost::save_as_folder`]); a new document, Open and Insert Picture start in
/// `default_folder`.
pub fn chooser_folder(
    kind: &str,
    doc_path: Option<&Path>,
    recovered_from: Option<&Path>,
    default_folder: &Path,
) -> PathBuf {
    let own = doc_path
        .and_then(Path::parent)
        .or(recovered_from)
        .filter(|d| !d.as_os_str().is_empty() && d.is_dir());
    match (kind, own) {
        ("save" | "pdf", Some(dir)) => dir.to_path_buf(),
        _ => default_folder.to_path_buf(),
    }
}

/// Why AutoSave cannot save a document in `format` (`check`: what a save in that format
/// would ask first), or `None` when it can. Word offers AutoSave for Word documents only,
/// and never saves silently what a format would drop.
pub fn autosave_unavailable(
    format: SaveFormat,
    check: Option<crate::host::SaveCheck>,
) -> Option<&'static str> {
    match (format, check) {
        (SaveFormat::Txt | SaveFormat::Pdf, _) => Some(
            "AutoSave is off: it works with Word documents only. Save this file as a Word Document (.docx) to turn it on.",
        ),
        (_, Some(crate::host::SaveCheck::MacrosNotSaved)) => Some(
            "AutoSave is off: this file type can't keep the document's macros. Save it as a Word Macro-Enabled Document (.docm) to turn AutoSave on.",
        ),
        (_, Some(crate::host::SaveCheck::PlainTextLosesContent)) => {
            Some("AutoSave is off: this file type can't keep all of the document's content.")
        }
        (_, Some(crate::host::SaveCheck::TextEncoding)) => {
            Some("AutoSave is off: this file's encoding can't hold all of its characters.")
        }
        (_, None) => None,
    }
}

/// Title, text and token of the question Word asks before a save loses content.
pub fn save_question(
    check: crate::host::SaveCheck,
    path: &Path,
    format: SaveFormat,
) -> (String, String, ConfirmToken) {
    match check {
        crate::host::SaveCheck::PlainTextLosesContent => (
            "Keep Text Only?".into(),
            format!(
                "{} may contain features that are not compatible with Plain Text. Do you want to keep using that format?\n\n\
                 Yes: save as plain text. Formatting, pictures, tables and other objects are lost.\n\
                 No: save it as a Word Document (.docx) instead.",
                file_name(path)
            ),
            ConfirmToken::KeepPlainText {
                path: path.to_path_buf(),
            },
        ),
        crate::host::SaveCheck::MacrosNotSaved => (
            "Save as Macro-Free Document?".into(),
            format!(
                "The following cannot be saved in a macro-free document: VBA project.\n\n\
                 Yes: save {} without the macros.\n\
                 No: go back to Save As and choose a macro-enabled type (.docm).",
                file_name(path)
            ),
            ConfirmToken::SaveWithoutMacros {
                path: path.to_path_buf(),
                format,
            },
        ),
        crate::host::SaveCheck::TextEncoding => {
            let (title, text) = crate::engine::files::encoding_question(&file_name(path), &[]);
            (
                title,
                text,
                ConfirmToken::TextEncoding {
                    path: path.to_path_buf(),
                },
            )
        }
    }
}

/// The path a Save As or Export chooser returned, completed the way Word completes a typed
/// name: when it has no extension of a format we write, `.docx` (or the chosen format's
/// extension) is appended. Returns the path, the format it implies, and whether the name
/// was changed.
pub fn with_format_extension(path: PathBuf, format: SaveFormat) -> (PathBuf, SaveFormat, bool) {
    match SaveFormat::from_path(&path) {
        Some(found) if format != SaveFormat::Pdf || found == SaveFormat::Pdf => {
            (path, found, false)
        }
        _ => {
            let mut name = path
                .file_name()
                .map(std::ffi::OsStr::to_os_string)
                .unwrap_or_default();
            if name.is_empty() {
                name.push(format!("{}1", identity::UNTITLED_PREFIX));
            }
            name.push(".");
            name.push(format.extension());
            (path.with_file_name(name), format, true)
        }
    }
}

/// Make a document title safe as a file name (no slashes or control characters).
pub fn sanitize_file_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c == '/' || c == '\0' || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.trim().trim_matches('.').to_owned();
    if cleaned.is_empty() {
        format!("{}1", identity::UNTITLED_PREFIX)
    } else {
        cleaned.chars().take(200).collect()
    }
}

fn save_png(image: &egui::ColorImage, path: &Path) -> Result<(), String> {
    let [w, h] = image.size;
    let raw: Vec<u8> = image
        .pixels
        .iter()
        .flat_map(|c| c.to_srgba_unmultiplied())
        .collect();
    let buf = image::RgbaImage::from_raw(w as u32, h as u32, raw).ok_or("bad image size")?;
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    buf.save(path).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The window's chrome without a document: title bar, ribbon (tabs and body) and
    /// status bar, or Backstage, with the shell's Tab handling before each frame.
    struct MiniShell {
        ctx: egui::Context,
        titlebar: TitleBar,
        ribbon: RibbonUi,
        backstage: Backstage,
        backstage_open: bool,
        icons: IconCache,
        settings: Settings,
        keymap: Keymap,
        state: crate::host::RibbonState,
        view: ViewState,
        recent: RecentList,
        out: Vec<AppCommand>,
        width: f32,
        /// The kind of the widget that last gained the keyboard (egui reports it).
        gained: Option<egui::WidgetType>,
        /// The shell's KeyTips filter ([`MiniShell::keys`]).
        filter: crate::keymap::KeyTips,
    }

    impl MiniShell {
        fn new() -> Self {
            let ctx = egui::Context::default();
            fonts::install(&ctx);
            Self {
                ctx,
                titlebar: TitleBar::new(None),
                ribbon: RibbonUi::new(),
                backstage: Backstage::default(),
                backstage_open: false,
                icons: IconCache::default(),
                settings: Settings::default(),
                keymap: Keymap::word(),
                state: crate::host::RibbonState::default(),
                view: ViewState::default(),
                recent: RecentList::default(),
                out: Vec::new(),
                width: 1400.0,
                gained: None,
                filter: crate::keymap::KeyTips::default(),
            }
        }

        /// Keys as the shell takes them: the KeyTips filter first (as `order_input`
        /// does, with nothing but the page or an open collapsed group's KeyTips behind
        /// them), then a frame with what is left, and one more.
        fn keys(&mut self, mut events: Vec<egui::Event>) {
            let popup_ok = !egui::Popup::is_any_open(&self.ctx) || self.ribbon.key_tips_in_group();
            let text_field = self
                .focused()
                .is_some_and(|f| egui::TextEdit::load_state(&self.ctx, f).is_some());
            let mut out = std::mem::take(&mut self.out);
            ribbon_key_tips(
                &mut self.filter,
                &mut self.ribbon,
                &self.keymap,
                &mut events,
                popup_ok && !text_field,
                &self.state,
                &|_| true,
                &mut out,
            );
            self.out = out;
            self.frame(events);
            self.frame(vec![]);
        }

        /// A key press and its release, through [`Self::keys`].
        fn key(&mut self, key: egui::Key) {
            let ev = |pressed| egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            };
            self.keys(vec![ev(true), ev(false)]);
        }

        /// A lone Alt, through [`Self::keys`].
        fn alt(&mut self) {
            let alt = egui::Modifiers {
                alt: true,
                ..Default::default()
            };
            let k = |pressed, modifiers| egui::Event::Key {
                key: egui::Key::AltLeft,
                physical_key: Some(egui::Key::AltLeft),
                pressed,
                repeat: false,
                modifiers,
            };
            self.keys(vec![
                k(true, egui::Modifiers::NONE),
                egui::Event::ModifiersChanged(alt),
                k(true, alt),
                k(false, alt),
                egui::Event::ModifiersChanged(egui::Modifiers::NONE),
            ]);
        }

        /// One KeyTip key, as the shell's filter hands it on.
        fn key_tip(&mut self, k: crate::keymap::KeyTipKey) -> Option<bool> {
            let mut out = std::mem::take(&mut self.out);
            let r = self.ribbon.key_tip(k, &self.state, &|_| true, &mut out);
            self.out = out;
            r
        }

        /// A mouse click at `at`: press and release in one frame (as a quick click
        /// arrives), or in two frames.
        fn click(&mut self, at: egui::Pos2, one_frame: bool) {
            let button = |pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            self.frame(vec![egui::Event::PointerMoved(at)]);
            if one_frame {
                self.frame(vec![button(true), button(false)]);
            } else {
                self.frame(vec![button(true)]);
                self.frame(vec![button(false)]);
            }
            self.frame(vec![]);
            self.frame(vec![]);
        }

        fn rect_of(&self, id: Id) -> Rect {
            self.ctx
                .read_response(id)
                .unwrap_or_else(|| panic!("{id:?} is painted"))
                .rect
        }

        fn press(&mut self, key: egui::Key) {
            self.frame(vec![egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }]);
            self.frame(vec![]);
        }

        fn frame(&mut self, mut events: Vec<egui::Event>) {
            if ui_kit::take_menu_enter(&self.ctx) {
                events.push(egui::Event::Key {
                    key: egui::Key::Enter,
                    physical_key: Some(egui::Key::Enter),
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                });
            }
            if !ui_kit::keep_tab_in_popup(&self.ctx, &mut events) && self.backstage_open {
                ui_kit::keep_tab_in_ring(&self.ctx, &mut events, self.backstage.tab_ring());
            }
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(self.width, 900.0))),
                events,
                ..Default::default()
            };
            let t = Tokens::for_dark(false);
            let status = crate::host::DocStatus::default();
            let supports = |_: &AppCommand| true;
            let mut out = std::mem::take(&mut self.out);
            let ctx = self.ctx.clone();
            let mut full = ctx.run_ui(raw, |ui| {
                egui::Panel::top("titlebar")
                    .exact_size(chrome::TITLE_HEIGHT)
                    .frame(Frame::NONE)
                    .show(ui, |ui| {
                        let mut changed = false;
                        let mut qat = self.settings.ribbon.clone();
                        let mut cx = TitleCx {
                            tokens: t,
                            icons: &mut self.icons,
                            keymap: &self.keymap,
                            model: &self.ribbon.model,
                            state: &self.state,
                            title: "Document1",
                            read_only: false,
                            path: None,
                            dirty: false,
                            autosave: false,
                            user_name: "User",
                            user_initials: "U",
                            qat: &mut qat,
                            settings_changed: &mut changed,
                            supports: &supports,
                            quick_color: &|_| AppCommand::Bold,
                            search_key_tip: None,
                            qat_key_tips: false,
                            modal: false,
                            out: &mut out,
                        };
                        self.titlebar.show(ui, &mut cx);
                    });
                if self.backstage_open {
                    egui::CentralPanel::default()
                        .frame(Frame::NONE)
                        .show(ui, |ui| {
                            let mut actions = Vec::new();
                            let mut cx = BackstageCx {
                                tokens: t,
                                icons: &mut self.icons,
                                title: "Document1",
                                path: None,
                                dirty: false,
                                state: &self.state,
                                status: &status,
                                properties: crate::host::DocProperties::default(),
                                recent: &self.recent,
                                settings: &self.settings,
                                home_dir: Path::new("/nonexistent-home"),
                                documents_dir: PathBuf::from("/nonexistent-home/Documents"),
                                templates: &[],
                                templates_dir: PathBuf::from("/nonexistent-home/Templates"),
                                printers: &PrinterList::NotLoaded,
                                suggested_name: "Document1".into(),
                                page_sizes: vec![(612.0, 792.0)],
                                supports: &supports,
                                out: &mut actions,
                            };
                            self.backstage.show(ui, &mut cx);
                            self.backstage.take_preview();
                        });
                    return;
                }
                for body in [false, true] {
                    egui::Panel::top(if body { "ribbon.body" } else { "ribbon.tabs" })
                        .exact_size(if body {
                            ribbon::BODY_HEIGHT
                        } else {
                            ribbon::TAB_ROW_HEIGHT
                        })
                        .frame(Frame::NONE)
                        .show(ui, |ui| {
                            let mut cx = RibbonCx {
                                tokens: t,
                                icons: &mut self.icons,
                                keymap: &self.keymap,
                                state: &self.state,
                                view: &self.view,
                                supports: &supports,
                                settings: &self.settings,
                                font_families: &[],
                                fonts_loading: false,
                                editing_mode: crate::command::EditingMode::Editing,
                                out: &mut out,
                            };
                            if body {
                                self.ribbon.show_body(ui, &mut cx);
                            } else {
                                self.ribbon.show_tab_row(ui, &mut cx);
                            }
                        });
                }
                egui::Panel::bottom("statusbar")
                    .exact_size(statusbar::STATUS_HEIGHT)
                    .frame(Frame::NONE)
                    .show(ui, |ui| {
                        let mut items = self.settings.status_bar.clone();
                        let mut changed = false;
                        let mut cx = StatusCx {
                            tokens: t,
                            icons: &mut self.icons,
                            status: &status,
                            view: &self.view,
                            items: &mut items,
                            settings_changed: &mut changed,
                            message: None,
                            track_changes: false,
                            supports: &supports,
                            out: &mut out,
                        };
                        statusbar::show(ui, &mut cx);
                    });
            });
            full.textures_delta.clear();
            for e in &full.platform_output.events {
                if let egui::output::OutputEvent::FocusGained(info) = e {
                    self.gained = Some(info.typ);
                }
            }
            self.out = out;
        }

        fn focused(&self) -> Option<Id> {
            self.ctx.memory(|m| m.focused())
        }

        /// Press Tab (or Shift+Tab) and let the focus settle; returns where it is.
        fn tab(&mut self, shift: bool) -> Option<Id> {
            let modifiers = if shift {
                egui::Modifiers::SHIFT
            } else {
                egui::Modifiers::NONE
            };
            self.frame(vec![egui::Event::Key {
                key: egui::Key::Tab,
                physical_key: Some(egui::Key::Tab),
                pressed: true,
                repeat: false,
                modifiers,
            }]);
            self.frame(vec![]);
            self.focused()
        }

        /// The focused control shows the keyboard (a ring or highlight), or is a text
        /// box (its caret and frame) or one of egui's drop-down lists (drawn pressed
        /// while it has the keyboard).
        fn focus_visible(&self, f: Id) -> bool {
            ui_kit::focus_shown(&self.ctx) == Some(f)
                || egui::TextEdit::load_state(&self.ctx, f).is_some()
                || self.gained == Some(egui::WidgetType::ComboBox)
        }
    }

    fn caption_ids() -> Vec<Id> {
        ["Close", "Maximize", "Restore", "Minimize"]
            .into_iter()
            .map(window_chrome::caption_id)
            .collect()
    }

    #[test]
    fn tab_never_reaches_the_caption_buttons_or_rests_where_nothing_shows() {
        let mut s = MiniShell::new();
        s.frame(vec![]);
        s.frame(vec![]);
        let captions = caption_ids();
        // From nothing focused, all the way round the window both ways.
        for shift in [false, true] {
            s.ctx.memory_mut(|m| {
                if let Some(f) = m.focused() {
                    m.surrender_focus(f);
                }
            });
            s.frame(vec![]);
            let mut seen = HashSet::new();
            for i in 0..260 {
                let Some(f) = s.tab(shift) else {
                    continue;
                };
                assert!(!captions.contains(&f), "Tab {i} reached a caption button");
                assert!(
                    s.focus_visible(f),
                    "Tab {i} ({shift}) rests on {f:?}, which shows nothing"
                );
                seen.insert(f);
            }
            assert!(
                seen.len() > 20,
                "Tab went round the ribbon ({} stops)",
                seen.len()
            );
        }
    }

    #[test]
    fn tab_in_an_open_menu_goes_round_its_items_and_never_leaves_it() {
        for control in [
            "home.paragraph.borders",
            "home.styles.more",
            "insert.tables.table",
        ] {
            let mut s = MiniShell::new();
            if control.starts_with("insert") {
                s.ribbon.select_tab(ribbon::TabId::Insert);
            }
            s.frame(vec![]);
            s.ribbon.open_popup(control);
            s.frame(vec![]);
            s.frame(vec![]);
            assert!(egui::Popup::is_any_open(&s.ctx), "{control} open");
            let captions = caption_ids();
            let mut seen = HashSet::new();
            for (i, shift) in (0..60).map(|i| (i, i % 7 == 6)) {
                let f = s
                    .tab(shift)
                    .unwrap_or_else(|| panic!("{control}: Tab {i} lost the keyboard"));
                assert!(!captions.contains(&f));
                let layer = s.ctx.read_response(f).map(|r| r.layer_id.order);
                assert_eq!(
                    layer,
                    Some(egui::Order::Foreground),
                    "{control}: Tab {i} left the menu"
                );
                assert!(s.focus_visible(f), "{control}: Tab {i} shows nothing");
                seen.insert(f);
                // Enter or Space would run what is highlighted, in the menu.
            }
            assert!(seen.len() > 1, "{control}: Tab moves between the items");
            assert!(egui::Popup::is_any_open(&s.ctx), "{control} still open");
        }
    }

    #[test]
    fn galleries_and_the_table_grid_opened_by_key_tips_work_with_the_arrows_and_enter() {
        use crate::keymap::KeyTipKey as K;
        // Alt, N, T: the grid starts at 1x1; Right, Right, Down makes it 3x2; Enter
        // inserts that table (not the Insert Table dialog).
        let mut s = MiniShell::new();
        s.frame(vec![]);
        s.key_tip(K::Alt);
        s.key_tip(K::Tip('N'));
        s.key_tip(K::Tip('T'));
        s.frame(vec![]);
        s.frame(vec![]);
        for k in [
            egui::Key::ArrowRight,
            egui::Key::ArrowRight,
            egui::Key::ArrowDown,
        ] {
            s.press(k);
        }
        s.press(egui::Key::Enter);
        assert_eq!(
            s.out,
            [AppCommand::InsertTable { rows: 2, cols: 3 }],
            "Enter inserts a 3x2 table"
        );
        assert!(!egui::Popup::is_any_open(&s.ctx), "the menu closed");
        // Alt, H, L: the Styles gallery opens on the current style; Right moves to the
        // next one and Enter applies it.
        let mut s = MiniShell::new();
        let styles = crate::host::default_style_gallery();
        s.state.styles = styles.clone();
        s.state.style_id = Some(styles[0].id.clone());
        s.frame(vec![]);
        s.key_tip(K::Alt);
        s.key_tip(K::Tip('H'));
        s.key_tip(K::Tip('L'));
        s.frame(vec![]);
        s.frame(vec![]);
        s.press(egui::Key::ArrowRight);
        s.press(egui::Key::Enter);
        assert_eq!(s.out, [AppCommand::ApplyStyle(styles[1].id.clone())]);
        // Alt, H, B: Borders opens with its first item highlighted; Down, Enter runs the
        // second.
        let mut s = MiniShell::new();
        s.frame(vec![]);
        s.key_tip(K::Alt);
        s.key_tip(K::Tip('H'));
        s.key_tip(K::Tip('B'));
        s.frame(vec![]);
        s.frame(vec![]);
        assert!(s.focused().is_some(), "the first item is highlighted");
        s.press(egui::Key::ArrowDown);
        s.press(egui::Key::ArrowDown);
        s.press(egui::Key::Enter);
        assert_eq!(s.out.len(), 1, "{:?}", s.out);
        let left_border = s.out[0].clone();
        // The rows have KeyTips of their own: Alt, H, B, L is Left Border.
        let mut s = MiniShell::new();
        s.frame(vec![]);
        s.key_tip(K::Alt);
        s.key_tip(K::Tip('H'));
        s.key_tip(K::Tip('B'));
        s.frame(vec![]);
        s.frame(vec![]);
        s.press(egui::Key::L);
        s.frame(vec![]);
        assert_eq!(s.out, [left_border], "L ran Left Border");
        assert!(!egui::Popup::is_any_open(&s.ctx), "and the menu closed");
    }

    #[test]
    fn narrow_ribbons_give_collapsed_groups_key_tips_and_hidden_controls_none() {
        use crate::keymap::KeyTipKey as K;
        let mut s = MiniShell::new();
        s.width = 760.0;
        s.frame(vec![]);
        s.frame(vec![]);
        assert!(
            s.ribbon
                .group_collapsed(ribbon::TabId::Home, "home.paragraph"),
            "Paragraph collapses at 760 px"
        );
        s.key_tip(K::Alt);
        s.key_tip(K::Tip('H'));
        s.frame(vec![]);
        // U (Bullets) is hidden in the collapsed Paragraph group: no KeyTip, nothing opens.
        assert_eq!(s.key_tip(K::Tip('U')), Some(true), "U is no KeyTip here");
        s.frame(vec![]);
        assert!(!egui::Popup::is_any_open(&s.ctx));
        // Z, P drops Paragraph down; then U opens Bullets inside it, which shows.
        s.key_tip(K::Tip('Z'));
        assert_eq!(
            s.key_tip(K::Tip('P')),
            Some(true),
            "KeyTips go on inside the group"
        );
        s.frame(vec![]);
        s.frame(vec![]);
        assert!(egui::Popup::is_any_open(&s.ctx), "Paragraph dropped down");
        assert_eq!(s.key_tip(K::Tip('U')), Some(false));
        s.frame(vec![]);
        s.frame(vec![]);
        assert!(egui::Popup::is_any_open(&s.ctx), "Bullets is open");
        assert!(s.focused().is_some(), "with an item highlighted");
        // Esc goes back one level, to the group's drop-down and its KeyTips (Word).
        s.press(egui::Key::Escape);
        let group_popup = Id::new(("home.paragraph", "collapsed")).with("popup");
        assert!(
            egui::Popup::is_id_open(&s.ctx, group_popup),
            "Paragraph is down"
        );
        assert!(s.ribbon.key_tips_in_group(), "with its KeyTips");
        assert_eq!(s.key_tip(K::Tip('U')), Some(false), "U opens Bullets again");
        s.frame(vec![]);
        s.frame(vec![]);
        assert!(!egui::Popup::is_id_open(&s.ctx, group_popup));
        s.press(egui::Key::Escape);
        assert!(egui::Popup::is_id_open(&s.ctx, group_popup));
        // Esc at the group's KeyTips closes its drop-down.
        s.key_tip(K::Back);
        s.frame(vec![]);
        s.frame(vec![]);
        assert!(!egui::Popup::is_any_open(&s.ctx), "Paragraph closed");
        // The same with real keys through the shell's KeyTips filter: Alt, H, Z, P, U,
        // then Esc is back at the group's KeyTips, where U works again; Esc, Esc goes
        // back to the group, then to Home's KeyTips with the group closed.
        s.key_tip(K::Dismiss);
        s.frame(vec![]);
        s.frame(vec![]);
        assert!(!egui::Popup::is_any_open(&s.ctx));
        s.alt();
        for k in [egui::Key::H, egui::Key::Z, egui::Key::P, egui::Key::U] {
            s.key(k);
        }
        assert!(egui::Popup::is_any_open(&s.ctx), "Bullets is open");
        assert!(!s.ribbon.key_tips_showing());
        s.key(egui::Key::Escape);
        assert!(
            egui::Popup::is_id_open(&s.ctx, group_popup),
            "back at Paragraph"
        );
        assert!(s.ribbon.key_tips_in_group());
        s.key(egui::Key::U);
        assert!(
            !egui::Popup::is_id_open(&s.ctx, group_popup),
            "U is a KeyTip again: Bullets took the open drop-down"
        );
        assert!(egui::Popup::is_any_open(&s.ctx));
        s.key(egui::Key::Escape);
        assert!(egui::Popup::is_id_open(&s.ctx, group_popup));
        s.key(egui::Key::Escape);
        assert!(!egui::Popup::is_any_open(&s.ctx), "Paragraph closed");
        assert!(s.ribbon.key_tips_showing(), "Home's KeyTips show");
        assert!(!s.ribbon.key_tips_in_group());
        assert!(s.out.is_empty(), "{:?}", s.out);
        s.key_tip(K::Dismiss);
        // Wider again: nothing pops up out of nowhere.
        s.press(egui::Key::Escape);
        s.width = 1400.0;
        s.frame(vec![]);
        s.frame(vec![]);
        assert!(!egui::Popup::is_any_open(&s.ctx));
    }

    /// A narrow window: a drop-down opened with the mouse inside a collapsed group's
    /// drop-down (Bullets, Borders) is drawn over the group and takes the clicks, however
    /// often it is opened; one Esc goes back to the group's drop-down, a second closes it.
    #[test]
    fn a_drop_down_inside_a_collapsed_group_is_on_top_and_esc_goes_back_one_level() {
        let mut s = MiniShell::new();
        s.width = 760.0;
        s.frame(vec![]);
        s.frame(vec![]);
        let group = Id::new(("home.paragraph", "collapsed"));
        let group_popup = group.with("popup");
        for (control, round, one_frame) in [
            ("home.paragraph.bullets", 0, true),
            ("home.paragraph.bullets", 1, true),
            ("home.paragraph.borders", 2, true),
            ("home.paragraph.bullets", 3, false),
            ("home.paragraph.borders", 4, true),
        ] {
            s.click(s.rect_of(group).center(), one_frame);
            assert!(
                egui::Popup::is_id_open(&s.ctx, group_popup),
                "{round}: Paragraph dropped down"
            );
            let arrow = Id::new(control).with("arrow");
            let a = s.rect_of(arrow);
            s.click(a.center(), one_frame);
            let child = arrow.with("popup");
            assert!(
                egui::Popup::is_id_open(&s.ctx, child),
                "{round}: {control} opened"
            );
            // Just under the arrow: inside both drop-downs, where the child's first
            // items are.
            let p = pos2(a.center().x, a.bottom() + 14.0);
            assert_eq!(
                s.ctx.layer_id_at(p).map(|l| l.id),
                Some(child),
                "{round}: {control}'s drop-down is drawn over the group's"
            );
            if round == 2 || round == 3 {
                // A click on the group's caption closes only the drop-down inside it.
                // A spot of the group's drop-down that is no control and not under the
                // drop-down inside it.
                let (g, c) = s.ctx.memory(|m| {
                    (
                        m.area_rect(group_popup).expect("the group's drop-down"),
                        m.area_rect(child).expect("the drop-down inside"),
                    )
                });
                let layer = egui::LayerId::new(egui::Order::Foreground, group_popup);
                let on_control = |p: egui::Pos2| {
                    s.ctx.viewport(|v| {
                        v.prev_pass.widgets.get_layer(layer).any(|w| {
                            w.sense.senses_click()
                                && w.id != group_popup.with("move")
                                && w.rect.contains(p)
                        })
                    })
                };
                let at = (0..400)
                    .map(|i| {
                        pos2(
                            g.left() + 6.0 + (i % 40) as f32 * 6.0,
                            g.top() + 6.0 + (i / 40) as f32 * 10.0,
                        )
                    })
                    .find(|p| g.contains(*p) && !c.contains(*p) && !on_control(*p))
                    .unwrap_or_else(|| panic!("no free spot: {g:?} {c:?}"));
                s.click(at, one_frame);
                assert!(!egui::Popup::is_id_open(&s.ctx, child), "{round}");
                assert!(
                    egui::Popup::is_id_open(&s.ctx, group_popup),
                    "{round}: the group stays down"
                );
                assert!(s.out.is_empty(), "{:?}", s.out);
                s.click(a.center(), one_frame);
                assert!(egui::Popup::is_id_open(&s.ctx, child), "{round}: reopened");
            }
            if round == 4 {
                // A drop-down outside the group (Font Color on the ribbon) closes it.
                s.click(
                    s.rect_of(Id::new("home.font.color").with("arrow")).center(),
                    true,
                );
                let color = Id::new("home.font.color").with("arrow").with("popup");
                assert!(egui::Popup::is_id_open(&s.ctx, color), "Font Color is open");
                s.frame(vec![]);
                s.frame(vec![]);
                let group_layer = egui::LayerId::new(egui::Order::Foreground, group_popup);
                assert!(
                    !s.ctx.memory(|m| m.areas().visible_last_frame(&group_layer)),
                    "the group's drop-down closed"
                );
                s.press(egui::Key::Escape);
                assert!(!egui::Popup::is_any_open(&s.ctx));
                continue;
            }
            s.press(egui::Key::Escape);
            assert!(
                egui::Popup::is_id_open(&s.ctx, group_popup),
                "{round}: one Esc goes back to the group's drop-down"
            );
            s.press(egui::Key::Escape);
            assert!(
                !egui::Popup::is_any_open(&s.ctx),
                "{round}: a second Esc closes it"
            );
        }
    }

    /// Tab out of the Font box with its list open applies the typed name and moves on to
    /// Font Size (Word); out of Search with its results open, the list closes and the
    /// keyboard rests where it shows.
    #[test]
    fn tab_out_of_a_box_with_its_list_open_applies_it_and_moves_on() {
        let mut s = MiniShell::new();
        s.frame(vec![]);
        s.ribbon.request_focus(ribbon::FocusTarget::FontName);
        s.frame(vec![]);
        s.frame(vec![]);
        assert_eq!(s.focused(), Some(Id::new("ribbon.font.name.edit")));
        s.frame(vec![egui::Event::Text("Arimo".into())]);
        s.frame(vec![]);
        assert!(egui::Popup::is_id_open(
            &s.ctx,
            Id::new("ribbon.font.name.popup")
        ));
        let f = s.tab(false);
        assert_eq!(
            s.out,
            [AppCommand::SetFont("Arimo".into())],
            "Arimo applied"
        );
        assert_eq!(f, Some(Id::new("ribbon.font.size.edit")), "on to Font Size");
        assert!(!egui::Popup::is_any_open(&s.ctx), "the list closed");
        // Font Size: a typed size is applied by Tab as well; an untouched box applies
        // nothing.
        s.out.clear();
        s.frame(vec![egui::Event::Text("18".into())]);
        s.tab(false);
        assert_eq!(s.out, [AppCommand::SetFontSize(18.0)]);
        s.out.clear();
        s.ribbon.request_focus(ribbon::FocusTarget::FontName);
        s.frame(vec![]);
        s.frame(vec![]);
        s.tab(false);
        assert!(
            s.out.is_empty(),
            "nothing typed, nothing applied: {:?}",
            s.out
        );
        // Search: type, Tab.
        s.titlebar.focus_search();
        s.frame(vec![]);
        s.frame(vec![]);
        assert_eq!(s.focused(), Some(Id::new(chrome::SEARCH_ID)));
        s.frame(vec![egui::Event::Text("bold".into())]);
        s.frame(vec![]);
        assert!(egui::Popup::is_any_open(&s.ctx), "results are showing");
        let f = s.tab(false).expect("the keyboard moved on");
        assert!(!egui::Popup::is_any_open(&s.ctx), "the results closed");
        assert!(s.focus_visible(f), "and {f:?} shows it");
        assert!(!caption_ids().contains(&f));
        assert!(s.out.is_empty(), "Tab ran nothing: {:?}", s.out);
    }

    #[test]
    fn show_tabs_only_folds_away_after_a_key_tip_command_or_a_second_alt() {
        use crate::keymap::KeyTipKey as K;
        let mut s = MiniShell::new();
        s.ribbon.set_collapsed(true);
        s.key_tip(K::Alt);
        s.key_tip(K::Tip('H'));
        assert!(s.ribbon.overlay_open(), "Home drops down");
        s.key_tip(K::Tip('1'));
        assert_eq!(s.out, [AppCommand::Bold]);
        assert!(!s.ribbon.overlay_open(), "Bold ran: the ribbon folds away");
        s.key_tip(K::Alt);
        s.key_tip(K::Tip('W'));
        assert!(s.ribbon.overlay_open());
        s.key_tip(K::Alt);
        assert!(!s.ribbon.overlay_open(), "a second Alt folds it away too");
        assert!(!s.ribbon.key_tips_showing());
    }

    #[test]
    fn save_notes_stay_in_view_with_saved_to() {
        let path = Path::new("/tmp/claude-1000/notes.txt");
        assert_eq!(
            saved_message(path, &[]),
            ("Saved to /tmp/claude-1000/notes.txt".to_owned(), false)
        );
        let note = "1 byte that wasn't valid UTF-8 text is no longer in the file.".to_owned();
        let (text, warn) = saved_message(path, std::slice::from_ref(&note));
        assert!(warn);
        assert!(text.starts_with(&note), "the warning is read first: {text}");
        assert!(text.ends_with("Saved to /tmp/claude-1000/notes.txt."));
        // A plain note goes after its time; a warning stays until the next action.
        assert!(!message_expired(6.0, false, 0.0, 5.0));
        assert!(message_expired(6.0, false, 0.0, 7.0));
        assert!(
            !message_expired(6.0, true, 3.0, 60.0),
            "no key or click since"
        );
        assert!(
            message_expired(6.0, true, 61.0, 61.5),
            "the next action clears it"
        );
    }

    #[test]
    fn backstage_tab_goes_round_its_own_items() {
        let mut s = MiniShell::new();
        s.backstage_open = true;
        s.backstage
            .open(crate::command::BackstagePage::Home, "Document1");
        s.frame(vec![]);
        s.frame(vec![]);
        let ring: Vec<Id> = s.backstage.tab_ring().to_vec();
        assert!(
            ring.len() > 8,
            "Backstage has its Tab stops: {}",
            ring.len()
        );
        let captions = caption_ids();
        let close = Id::new(("backstage.rail", "Close"));
        let mut seen = HashSet::new();
        for (i, shift) in (0..80).map(|i| (i, i >= 50)) {
            let f = s.tab(shift).expect("Backstage keeps the keyboard");
            assert!(!captions.contains(&f));
            assert!(
                s.backstage.tab_ring().contains(&f),
                "Tab {i} left Backstage for {f:?}"
            );
            assert!(
                s.focus_visible(f),
                "Tab {i} rests on {f:?}, which shows nothing"
            );
            seen.insert(f);
        }
        assert!(
            seen.contains(&close),
            "Close is reached, with its focus ring"
        );
        assert!(seen.len() >= ring.len().min(12));
        // Every page: Tab stays in Backstage and always shows where it is.
        for page in [
            crate::command::BackstagePage::New,
            crate::command::BackstagePage::Open,
            crate::command::BackstagePage::Info,
            crate::command::BackstagePage::SaveAs,
            crate::command::BackstagePage::Print,
            crate::command::BackstagePage::Export,
            crate::command::BackstagePage::Account,
        ] {
            s.backstage.open(page, "Document1");
            s.frame(vec![]);
            s.frame(vec![]);
            for i in 0..60 {
                let f = s.tab(i % 9 == 8).expect("Backstage keeps the keyboard");
                assert!(!captions.contains(&f));
                assert!(
                    s.backstage.tab_ring().contains(&f),
                    "{page:?}: Tab {i} left Backstage"
                );
                assert!(
                    s.focus_visible(f),
                    "{page:?}: Tab {i} rests on {f:?}, which shows nothing"
                );
            }
        }
    }

    #[test]
    fn scripted_clipboard_keys_cut_copy_and_paste() {
        let km = Keymap::word();
        let ctrl = egui::Modifiers {
            ctrl: true,
            command: true,
            ..Default::default()
        };
        let run = |key, mods| -> Vec<AppCommand> {
            km.translate(&qa_key_events(key, mods), mods, false)
                .into_iter()
                .map(|t| t.command)
                .collect()
        };
        assert_eq!(run(egui::Key::X, ctrl), [AppCommand::Cut]);
        assert_eq!(run(egui::Key::C, ctrl), [AppCommand::Copy]);
        assert!(
            matches!(
                run(egui::Key::V, ctrl).as_slice(),
                [AppCommand::Paste { text: None, .. }]
            ),
            "Ctrl+V pastes"
        );
        let ctrl_alt = egui::Modifiers { alt: true, ..ctrl };
        assert_eq!(run(egui::Key::C, ctrl_alt), [AppCommand::CopyFormat]);
        assert_eq!(run(egui::Key::B, ctrl), [AppCommand::Bold]);
    }

    #[test]
    fn a_read_only_file_says_so_in_the_title() {
        assert_eq!(document_title("ro", true), "ro (Read-Only)");
        assert_eq!(
            identity::window_title(&document_title("ro", true)),
            "ro (Read-Only) - Axentra Word"
        );
        assert_eq!(document_title("Document1", false), "Document1");
    }

    #[test]
    fn save_as_starts_in_the_documents_own_folder() {
        let dir = crate::test_support::temp_dir("chooser-folder");
        let docs = dir.join("Documents");
        let own = dir.join("work");
        std::fs::create_dir_all(&own).unwrap();
        let file = own.join("ro.docx");
        // Save As (also a read-only file's Save) and Export to PDF: the file's folder.
        assert_eq!(chooser_folder("save", Some(&file), None, &docs), own);
        assert_eq!(chooser_folder("pdf", Some(&file), None, &docs), own);
        // A new document, Open and Insert Picture: the default folder.
        assert_eq!(chooser_folder("save", None, None, &docs), docs);
        assert_eq!(chooser_folder("open", Some(&file), None, &docs), docs);
        assert_eq!(chooser_folder("picture", Some(&file), None, &docs), docs);
        // A folder that is gone (moved away): the default folder, not a dead path.
        let gone = dir.join("moved").join("x.docx");
        assert_eq!(chooser_folder("save", Some(&gone), None, &docs), docs);
        assert_eq!(
            chooser_folder("save", Some(Path::new("x.docx")), None, &docs),
            docs
        );
        // An unsaved document recovered from a file (Document Recovery, or an
        // interrupted save opened as "name (Recovered)"): Save As starts beside that
        // file, so saving over it as the info bar advises never replaces a same-named
        // file in Documents. Open still starts in the default folder.
        assert_eq!(chooser_folder("save", None, Some(&own), &docs), own);
        assert_eq!(chooser_folder("pdf", None, Some(&own), &docs), own);
        assert_eq!(chooser_folder("open", None, Some(&own), &docs), docs);
        let gone = dir.join("moved");
        assert_eq!(chooser_folder("save", None, Some(&gone), &docs), docs);
    }

    #[test]
    fn save_questions_name_the_file_and_carry_the_answer() {
        let p = Path::new("/d/notes.txt");
        let (title, text, token) = save_question(
            crate::host::SaveCheck::PlainTextLosesContent,
            p,
            SaveFormat::Txt,
        );
        assert_eq!(title, "Keep Text Only?");
        assert!(
            text.contains("notes.txt") && text.contains("Word Document"),
            "{text}"
        );
        assert_eq!(token, ConfirmToken::KeepPlainText { path: p.into() });
        let p = Path::new("/d/macro.docx");
        let (_, text, token) =
            save_question(crate::host::SaveCheck::MacrosNotSaved, p, SaveFormat::Docx);
        assert!(text.contains("VBA project"), "{text}");
        assert_eq!(
            token,
            ConfirmToken::SaveWithoutMacros {
                path: p.into(),
                format: SaveFormat::Docx
            }
        );
    }

    #[test]
    fn the_file_conversion_question_names_both_choices() {
        let p = Path::new("/d/latin1.txt");
        let (title, text, token) =
            save_question(crate::host::SaveCheck::TextEncoding, p, SaveFormat::Txt);
        assert_eq!(title, "File Conversion");
        assert!(
            text.contains("latin1.txt")
                && text.contains("Yes: save it as Unicode (UTF-8)")
                && text.contains("No: keep Western European (Windows)"),
            "{text}"
        );
        assert_eq!(token, ConfirmToken::TextEncoding { path: p.into() });
    }

    #[test]
    fn autosave_never_saves_what_the_format_drops() {
        use crate::host::SaveCheck;
        assert_eq!(autosave_unavailable(SaveFormat::Docx, None), None);
        assert_eq!(autosave_unavailable(SaveFormat::Dotx, None), None);
        // A .txt is never AutoSaved, with or without formatting to lose.
        assert!(autosave_unavailable(SaveFormat::Txt, None).is_some());
        assert!(
            autosave_unavailable(SaveFormat::Txt, Some(SaveCheck::PlainTextLosesContent))
                .is_some_and(|m| m.contains(".docx"))
        );
        assert!(
            autosave_unavailable(SaveFormat::Docx, Some(SaveCheck::MacrosNotSaved))
                .is_some_and(|m| m.contains(".docm"))
        );
    }

    #[test]
    fn file_names_are_sanitized() {
        assert_eq!(sanitize_file_name("Report"), "Report");
        assert_eq!(sanitize_file_name("a/b"), "a_b");
        assert_eq!(sanitize_file_name("  "), "Document1");
        assert_eq!(sanitize_file_name("..."), "Document1");
        assert_eq!(sanitize_file_name("x\u{7}y"), "x_y");
    }

    #[test]
    fn chooser_names_get_the_format_extension() {
        let p = |s: &str| PathBuf::from(s);
        // A typed macro-enabled name is kept (not "x.docm.docx").
        assert_eq!(
            with_format_extension(p("/d/x.docm"), SaveFormat::Docx),
            (p("/d/x.docm"), SaveFormat::Docx, false)
        );
        assert_eq!(
            with_format_extension(p("/d/x.DOTM"), SaveFormat::Docx),
            (p("/d/x.DOTM"), SaveFormat::Dotx, false)
        );
        // Save As on a .docm proposes .docm; on anything else the format's own type.
        let docm = Path::new("/d/m.docm");
        assert_eq!(SaveFormat::Docx.save_as_extension(Some(docm)), "docm");
        assert_eq!(SaveFormat::Dotx.save_as_extension(Some(docm)), "dotm");
        assert_eq!(SaveFormat::Txt.save_as_extension(Some(docm)), "txt");
        assert_eq!(SaveFormat::Pdf.save_as_extension(Some(docm)), "pdf");
        assert_eq!(
            SaveFormat::Docx.save_as_extension(Some(Path::new("/d/a.docx"))),
            "docx"
        );
        assert_eq!(SaveFormat::Docx.save_as_extension(None), "docx");
        assert_eq!(
            with_format_extension(p("/d/Report"), SaveFormat::Docx),
            (p("/d/Report.docx"), SaveFormat::Docx, true)
        );
        assert_eq!(
            with_format_extension(p("/d/Report.v2"), SaveFormat::Dotx),
            (p("/d/Report.v2.dotx"), SaveFormat::Dotx, true)
        );
        // A typed known extension wins over the selected filter, unchanged.
        assert_eq!(
            with_format_extension(p("/d/notes.TXT"), SaveFormat::Docx),
            (p("/d/notes.TXT"), SaveFormat::Txt, false)
        );
        assert_eq!(
            with_format_extension(p("/d/a.docx"), SaveFormat::Docx),
            (p("/d/a.docx"), SaveFormat::Docx, false)
        );
        // Export as PDF always produces a .pdf.
        assert_eq!(
            with_format_extension(p("/d/a.pdf"), SaveFormat::Pdf),
            (p("/d/a.pdf"), SaveFormat::Pdf, false)
        );
        assert_eq!(
            with_format_extension(p("/d/a.docx"), SaveFormat::Pdf),
            (p("/d/a.docx.pdf"), SaveFormat::Pdf, true)
        );
        assert_eq!(
            with_format_extension(p("/d/a"), SaveFormat::Pdf),
            (p("/d/a.pdf"), SaveFormat::Pdf, true)
        );
    }

    #[test]
    fn hidden_commands_reached_by_a_shortcut_say_so() {
        assert_eq!(
            unavailable_note(&AppCommand::NewComment),
            "New Comment isn't available in this version."
        );
        assert_eq!(
            unavailable_note(&AppCommand::Thesaurus),
            "Thesaurus isn't available in this version."
        );
    }

    #[test]
    fn explicit_themes_do_not_ask_the_desktop() {
        assert!(resolve_dark(ThemeMode::Dark));
        assert!(!resolve_dark(ThemeMode::Light));
    }

    /// egui's Emacs keys (Ctrl+U, Ctrl+K, Ctrl+W, Ctrl+H) change no text box: the
    /// Insert Hyperlink Address box, the Navigation pane's box, any other.
    #[test]
    fn emacs_keys_delete_nothing_in_text_boxes() {
        let ctx = egui::Context::default();
        let id = Id::new("test.box");
        let run = |text: &mut String, events: Vec<egui::Event>| {
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), vec2(800.0, 600.0))),
                events,
                ..Default::default()
            };
            let mut full = ctx.run_ui(raw, |ui| {
                strip_text_box_emacs_keys(ui.ctx());
                let r = ui.add(egui::TextEdit::singleline(text).id(id));
                if !r.has_focus() {
                    r.request_focus();
                }
            });
            full.textures_delta.clear();
        };
        let mut text = String::from("example.com/path");
        run(&mut text, vec![]);
        run(&mut text, vec![]);
        let ctrl = |k: egui::Key, shift: bool| egui::Event::Key {
            key: k,
            physical_key: Some(k),
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers {
                ctrl: true,
                command: true,
                shift,
                ..Default::default()
            },
        };
        for k in [egui::Key::U, egui::Key::K, egui::Key::W, egui::Key::H] {
            run(&mut text, vec![ctrl(k, false)]);
            run(&mut text, vec![ctrl(k, true)]);
            assert_eq!(text, "example.com/path", "Ctrl+{k:?}");
        }
        // Typing still works.
        run(&mut text, vec![egui::Event::Text("x".into())]);
        assert_eq!(text, "example.com/pathx");
    }
}
