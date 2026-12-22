//! Session end: what a window does when the desktop session ends around it.
//!
//! * While the document has unsaved changes the window holds a logout inhibitor
//!   (`org.gnome.SessionManager.Inhibit` with flags 1 "logout", or the
//!   `org.freedesktop.portal.Inhibit` portal where GNOME's session manager is not running).
//!   Logging out, restarting or shutting down then lists Axentra Word in the session's
//!   "unsaved work" dialog, as GNOME apps do (Word blocks shutdown with its save prompt).
//!   The inhibitor is released as soon as everything is saved, and with the window.
//! * When the window is ended from outside, by SIGTERM, SIGHUP or SIGINT (systemd stopping
//!   the app at logout or shutdown, a closed terminal) or by losing the display
//!   connection, a last AutoRecover snapshot of the unsaved document is written
//!   synchronously before the process ends, so Document Recovery offers it at the next
//!   start. The window's socket is removed on the way out, and a fallback file chooser
//!   (zenity) it has open goes with it. A signal the window was started with ignored
//!   (`nohup`, a background job) stays ignored.
//!
//! The close button still asks to save, as before: none of this runs on a normal close.
//!
//! [`GuardedHost`] wraps the window's [`EditorHost`] and publishes a copy of the document
//! whenever it changes while unsaved (cheap: the model is copy-on-write, as undo
//! snapshots are). The last snapshot is then written from that copy, by the
//! session-end thread for a signal and by an `atexit` hook or `main` for a lost display,
//! without the UI thread: on X11 Xlib calls `exit(1)` from inside the event loop when the
//! connection breaks, and on Wayland winit leaves its event loop with an error after the
//! window, and with it the document, has been dropped.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI32, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, Once, OnceLock, PoisonError, mpsc};
use std::time::Duration;

use eframe::egui;

use crate::command::{
    AppCommand, LinkDialogInit, PdfOptions, PrintSettings, SaveFormat, TemplateKind,
};
use crate::engine::EditorHost;
use crate::engine::files::{self, RecoverMeta};
use crate::host::{
    CommandOutcome, DocProperties, DocStatus, DocumentHost, HostError, OutlineEntry, RibbonState,
    SaveCheck, SearchResultEntry, ViewState, WordCountStats,
};
use crate::identity;
use crate::settings::Settings;

/// The reason shown in the session's logout dialog.
pub const INHIBIT_REASON: &str = "Unsaved documents";
/// `org.gnome.SessionManager` / portal inhibit flag: logging out (which covers restart
/// and power off in GNOME's end-session dialog).
pub const INHIBIT_LOGOUT: u32 = 1;

const GNOME_SM: &str = "org.gnome.SessionManager";
const GNOME_SM_PATH: &str = "/org/gnome/SessionManager";
const PORTAL: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const PORTAL_INHIBIT: &str = "org.freedesktop.portal.Inhibit";
const PORTAL_REQUEST: &str = "org.freedesktop.portal.Request";

/// The signals that end a window from outside: systemd's stop signal at logout and
/// shutdown, the hang-up of a closed terminal, and Ctrl+C in one.
pub const END_SIGNALS: [libc::c_int; 3] = [libc::SIGTERM, libc::SIGHUP, libc::SIGINT];

// ---------------------------------------------------------------------------------------
// The last AutoRecover snapshot
// ---------------------------------------------------------------------------------------

/// The unsaved document as of its last change.
struct Snapshot {
    doc: aw_model::Document,
    /// The window's AutoRecover id, so the last snapshot replaces its periodic one.
    id: String,
    original_path: Option<PathBuf>,
    title: String,
}

struct RecoveryState {
    /// File > Options > Save "Save AutoRecover information".
    enabled: bool,
    /// Cleared by a normal close (and after the last snapshot is written).
    armed: bool,
    snapshot: Option<Snapshot>,
}

/// Where the last snapshot goes, whether one is wanted, and the document to write.
pub struct Recovery {
    dir: PathBuf,
    state: Mutex<RecoveryState>,
}

impl Recovery {
    /// Snapshots go to `dir` (the AutoRecover folder) while `enabled`.
    pub fn new(dir: PathBuf, enabled: bool) -> Arc<Self> {
        Arc::new(Self {
            dir,
            state: Mutex::new(RecoveryState {
                enabled,
                armed: true,
                snapshot: None,
            }),
        })
    }

    fn lock(&self) -> MutexGuard<'_, RecoveryState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn publish(&self, snapshot: Option<Snapshot>) {
        let mut st = self.lock();
        if st.armed {
            st.snapshot = snapshot;
        }
    }

    /// Follow the AutoRecover setting.
    pub fn set_enabled(&self, enabled: bool) {
        self.lock().enabled = enabled;
    }

    /// Whether an unsaved document would be written by [`Self::write_now`].
    pub fn has_unsaved(&self) -> bool {
        let st = self.lock();
        st.armed && st.enabled && st.snapshot.is_some()
    }

    /// The window closed normally (the user answered the save prompt): nothing is
    /// written any more.
    pub fn disarm(&self) {
        let mut st = self.lock();
        st.armed = false;
        st.snapshot = None;
    }

    /// The window is being ended from outside: write the unsaved document as an
    /// AutoRecover snapshot now (once), through the AutoRecover writer the periodic
    /// snapshots use. The lock is held while writing, so another exit path that runs at
    /// the same time (a signal while Xlib exits) waits for the file instead of ending the
    /// process half way through it. Returns the snapshot's path when one was written.
    pub fn write_now(&self) -> Result<Option<PathBuf>, HostError> {
        let mut st = self.lock();
        if !st.armed {
            return Ok(None);
        }
        st.armed = false;
        let Some(snap) = st.snapshot.take().filter(|_| st.enabled) else {
            return Ok(None);
        };
        #[cfg(test)]
        if tests::PANIC_WHILE_WRITING.load(Ordering::SeqCst) {
            panic!("the writer panicked (test)");
        }
        let bytes = files::encode(&snap.doc, SaveFormat::Docx)?;
        let meta = RecoverMeta {
            original_path: snap.original_path,
            saved_at: files::w3cdtf_now(),
            pid: std::process::id(),
            title: snap.title,
        };
        let (docx, _) = files::write_autorecover(&self.dir, &snap.id, &bytes, &meta)?;
        Ok(Some(docx))
    }
}

// ---------------------------------------------------------------------------------------
// The window's host
// ---------------------------------------------------------------------------------------

/// The window's [`EditorHost`], publishing its unsaved document to a [`Recovery`] and
/// holding an [`Inhibitor`] while it has unsaved changes. Every [`DocumentHost`] call is
/// passed straight through.
pub struct GuardedHost {
    inner: EditorHost,
    recovery: Arc<Recovery>,
    inhibitor: Option<Inhibitor>,
    /// (revision, dirty, AutoRecover id) as last published.
    published: RefCell<Option<(u64, bool, String)>>,
    /// The file a recovered document came from, read once from the sidecar of the
    /// snapshot it was recovered from: (that snapshot's id, the path it records).
    recovered_from: RefCell<Option<(String, Option<PathBuf>)>>,
}

impl GuardedHost {
    pub fn new(inner: EditorHost, recovery: Arc<Recovery>, inhibitor: Option<Inhibitor>) -> Self {
        let host = Self {
            inner,
            recovery,
            inhibitor,
            published: RefCell::new(None),
            recovered_from: RefCell::new(None),
        };
        host.publish();
        host
    }

    pub fn inner(&self) -> &EditorHost {
        &self.inner
    }

    pub fn inner_mut(&mut self) -> &mut EditorHost {
        &mut self.inner
    }

    /// Hand the current state on when it changed: a copy of the unsaved document (or
    /// none once it is saved) and whether the inhibitor is wanted.
    fn publish(&self) {
        self.publish_if(false);
    }

    /// [`Self::publish`]; `changed`: the document changed without a new editor revision
    /// (its properties), so it is published even when the revision is the same.
    fn publish_if(&self, changed: bool) {
        let dirty = self.inner.is_dirty();
        let rev = self.inner.editor.revision();
        let id = &self.inner.autorec.id;
        let was_dirty = {
            let last = self.published.borrow();
            if let Some((r, d, i)) = last.as_ref()
                && !changed
                && *r == rev
                && *d == dirty
                && i == id
            {
                return;
            }
            last.as_ref().map(|(_, d, _)| *d)
        };
        let snapshot = dirty.then(|| Snapshot {
            doc: self.inner.editor.doc.clone(),
            id: id.clone(),
            original_path: self.original_path(),
            title: snapshot_title(&self.inner.title),
        });
        self.recovery.publish(snapshot);
        if was_dirty != Some(dirty)
            && let Some(inhibitor) = &self.inhibitor
        {
            inhibitor.set(dirty);
        }
        *self.published.borrow_mut() = Some((rev, dirty, id.clone()));
    }

    fn after<T>(&mut self, value: T) -> T {
        self.publish();
        value
    }

    /// The file the document belongs to, for a snapshot's sidecar. A recovered document
    /// is shown unsaved, without a path of its own ("Report (Recovered)"), but it still
    /// came from Report.docx: its snapshots keep saying so, as the one it was recovered
    /// from did, so Document Recovery shows where it came from however often the window
    /// is ended again.
    fn original_path(&self) -> Option<PathBuf> {
        if let Some(path) = &self.inner.path {
            return Some(path.clone());
        }
        if !self.inner.title.ends_with(" (Recovered)") {
            return None;
        }
        let id = &self.inner.autorec.id;
        let mut from = self.recovered_from.borrow_mut();
        if from.as_ref().is_none_or(|(i, _)| i != id) {
            // Read before this window's first snapshot of it replaces the sidecar.
            let path = self
                .inner
                .autorec
                .files
                .as_ref()
                .and_then(|(_, json)| read_meta(json))
                .and_then(|m| m.original_path);
            *from = Some((id.clone(), path));
        }
        from.as_ref().and_then(|(_, p)| p.clone())
    }
}

/// A snapshot's sidecar.
fn read_meta(json: &Path) -> Option<RecoverMeta> {
    std::fs::read(json)
        .ok()
        .filter(|b| b.len() <= 64 * 1024)
        .and_then(|b| serde_json::from_slice(&b).ok())
}

impl Drop for GuardedHost {
    fn drop(&mut self) {
        // The window is going: release the inhibitor now rather than with the process.
        // The published document stays, for a display that went away (see `main`).
        if let Some(inhibitor) = &self.inhibitor {
            inhibitor.set(false);
        }
    }
}

/// The title a snapshot records: the document's, without the "(Recovered)" or
/// "(Unsaved ...)" a recovered window shows (as `EditorHost::autorecover` records it).
fn snapshot_title(title: &str) -> String {
    let t = title.trim_end_matches(" (Recovered)");
    t.split(" (Unsaved ").next().unwrap_or(t).to_owned()
}

impl DocumentHost for GuardedHost {
    fn title(&self) -> String {
        self.inner.title()
    }
    fn path(&self) -> Option<&Path> {
        self.inner.path()
    }
    fn is_dirty(&self) -> bool {
        // Asked every frame: the cheap place to notice an edit made since the last call.
        self.publish();
        self.inner.is_dirty()
    }
    fn is_pristine(&self) -> bool {
        self.inner.is_pristine()
    }
    fn ribbon_state(&self) -> &RibbonState {
        self.inner.ribbon_state()
    }
    fn status(&self) -> DocStatus {
        self.inner.status()
    }
    fn supports(&self, cmd: &AppCommand) -> bool {
        self.inner.supports(cmd)
    }
    fn apply(&mut self, cmd: &AppCommand) -> CommandOutcome {
        let r = self.inner.apply(cmd);
        self.after(r)
    }
    fn ui_canvas(&mut self, ui: &mut egui::Ui, view: &ViewState) {
        self.inner.ui_canvas(ui, view);
        self.publish();
    }
    fn focus_id(&self) -> Option<egui::Id> {
        self.inner.focus_id()
    }
    fn set_untitled_number(&mut self, n: u32) {
        self.inner.set_untitled_number(n);
        self.publish();
    }
    fn open(&mut self, path: &Path) -> Result<(), HostError> {
        let r = self.inner.open(path);
        self.after(r)
    }
    fn save(&mut self, path: &Path, format: SaveFormat) -> Result<(), HostError> {
        let r = self.inner.save(path, format);
        self.after(r)
    }
    fn take_save_notes(&mut self) -> Vec<String> {
        self.inner.take_save_notes()
    }
    fn file_format(&self) -> SaveFormat {
        self.inner.file_format()
    }
    fn save_check(&self, path: &Path, format: SaveFormat) -> Option<SaveCheck> {
        self.inner.save_check(path, format)
    }
    fn export_pdf(&mut self, path: &Path, options: &PdfOptions) -> Result<(), HostError> {
        let r = self.inner.export_pdf(path, options);
        self.after(r)
    }
    fn print(&mut self, settings: &PrintSettings) -> Result<(), HostError> {
        let r = self.inner.print(settings);
        self.after(r)
    }
    fn new_document(&mut self, template: TemplateKind) {
        self.inner.new_document(template);
        self.publish();
    }
    fn new_from_template_file(&mut self, path: &Path) -> Result<(), HostError> {
        let r = self.inner.new_from_template_file(path);
        self.after(r)
    }
    fn suggested_file_name(&self) -> String {
        self.inner.suggested_file_name()
    }
    fn save_as_folder(&self) -> Option<&Path> {
        self.inner.save_as_folder()
    }
    fn properties(&self) -> DocProperties {
        self.inner.properties()
    }
    fn set_properties(&mut self, props: DocProperties) {
        let before = self.inner.editor.doc.core.clone();
        self.inner.set_properties(props);
        let changed = *self.inner.editor.doc.core != *before;
        if changed {
            // Properties are no edit (Word does not undo them), so the editor revision
            // stays: the next periodic snapshot and the published copy must still take
            // them, also when the document was already unsaved.
            self.inner.autorec.last_rev = None;
        }
        self.publish_if(changed);
    }
    fn selection_screen_rect(&self) -> Option<egui::Rect> {
        self.inner.selection_screen_rect()
    }
    fn link_dialog_init(&self) -> LinkDialogInit {
        self.inner.link_dialog_init()
    }
    fn word_count(&self, include_textboxes: bool) -> WordCountStats {
        self.inner.word_count(include_textboxes)
    }
    fn outline(&self) -> Vec<OutlineEntry> {
        self.inner.outline()
    }
    fn autorecover(&mut self, dir: &Path) -> Result<Option<PathBuf>, HostError> {
        let r = self.inner.autorecover(dir);
        if matches!(r, Ok(Some(_)))
            && self.inner.path.is_none()
            && let Some(original) = self.original_path()
            && let Some((_, json)) = &self.inner.autorec.files
            && let Some(meta) = read_meta(json)
            && meta.original_path.is_none()
        {
            // A recovered document: the periodic snapshot records the file it came from
            // too (see `original_path`).
            let meta = RecoverMeta {
                original_path: Some(original),
                ..meta
            };
            if let Err(e) = files::adopt_autorecover(json, &meta) {
                log::warn!("could not update {}: {e}", json.display());
            }
        }
        self.after(r)
    }
    fn search_results(&self, max: usize) -> Vec<SearchResultEntry> {
        self.inner.search_results(max)
    }
    fn page_sizes(&self) -> Vec<(f32, f32)> {
        self.inner.page_sizes()
    }
    fn paint_page_thumbnail(&mut self, painter: &egui::Painter, index: usize, rect: egui::Rect) {
        self.inner.paint_page_thumbnail(painter, index, rect);
    }
    fn settings_changed(&mut self, settings: &Settings) {
        self.inner.settings_changed(settings);
        self.recovery.set_enabled(settings.save.autorecover_enabled);
        self.publish();
    }
}

// ---------------------------------------------------------------------------------------
// The logout inhibitor
// ---------------------------------------------------------------------------------------

/// Which bus the inhibitor talks to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Bus {
    /// The desktop session's bus (`DBUS_SESSION_BUS_ADDRESS`).
    Session,
    /// A bus at this address (tests run a private one).
    Address(String),
}

/// The X11 window id given to the session manager (0 on Wayland or before the window
/// exists), so its dialog can point at the window.
static TOPLEVEL_XID: AtomicU32 = AtomicU32::new(0);

/// Record the window's X11 id for the inhibitor.
pub fn set_toplevel_xid(xid: u32) {
    TOPLEVEL_XID.store(xid, Ordering::Relaxed);
}

/// The X11 window id behind a window handle (None on Wayland).
pub fn x11_window_id(handle: raw_window_handle::RawWindowHandle) -> Option<u32> {
    match handle {
        raw_window_handle::RawWindowHandle::Xlib(h) => u32::try_from(h.window).ok(),
        raw_window_handle::RawWindowHandle::Xcb(h) => Some(h.window.get()),
        _ => None,
    }
}

/// An inhibitor that is held.
enum Held {
    /// `org.gnome.SessionManager` cookie.
    Gnome(u32),
    /// Portal request handle (closed to release).
    Portal(zbus::zvariant::OwnedObjectPath),
}

/// Holds a logout inhibitor while asked to, from a thread of its own (D-Bus calls never
/// wait on the UI thread). The bus connection is opened the first time it is needed, so a
/// window that is never edited does not connect at all.
pub struct Inhibitor {
    tx: mpsc::Sender<bool>,
}

impl Inhibitor {
    pub fn spawn(bus: Bus) -> Option<Self> {
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("logout-inhibitor".into())
            .spawn(move || run_inhibitor(&rx, &bus))
            .map_err(|e| log::warn!("logout inhibitor unavailable: {e}"))
            .ok()?;
        Some(Self { tx })
    }

    /// Hold (`true`) or release (`false`) the inhibitor.
    pub fn set(&self, held: bool) {
        let _ = self.tx.send(held);
    }
}

fn run_inhibitor(rx: &mpsc::Receiver<bool>, bus: &Bus) {
    let mut conn: Option<zbus::blocking::Connection> = None;
    let mut no_bus = false;
    let mut held: Option<Held> = None;
    while let Ok(mut want) = rx.recv() {
        // Only the latest request matters (AutoSave can flip the state quickly).
        while let Ok(w) = rx.try_recv() {
            want = w;
        }
        if want == held.is_some() {
            continue;
        }
        if want {
            if conn.is_none() && !no_bus {
                match connect(bus) {
                    Ok(c) => conn = Some(c),
                    Err(e) => {
                        log::info!("no session bus, logout is not inhibited: {e}");
                        no_bus = true;
                    }
                }
            }
            if let Some(c) = &conn {
                match inhibit(c) {
                    Ok(Some(h)) => held = Some(h),
                    Ok(None) => log::info!("no session manager to inhibit logout"),
                    Err(e) => log::info!("could not inhibit logout: {e}"),
                }
            }
        } else if let (Some(h), Some(c)) = (held.take(), &conn) {
            release(c, h);
        }
    }
    if let (Some(h), Some(c)) = (held.take(), &conn) {
        release(c, h);
    }
}

fn connect(bus: &Bus) -> zbus::Result<zbus::blocking::Connection> {
    let builder = match bus {
        Bus::Session => zbus::blocking::connection::Builder::session()?,
        Bus::Address(a) => zbus::blocking::connection::Builder::address(a.as_str())?,
    };
    builder.method_timeout(Duration::from_secs(5)).build()
}

fn has_owner(c: &zbus::blocking::Connection, name: &str) -> zbus::Result<bool> {
    c.call_method(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        Some("org.freedesktop.DBus"),
        "NameHasOwner",
        &name,
    )?
    .body()
    .deserialize::<bool>()
}

/// Inhibit logout through GNOME's session manager, else the portal (GTK's order for an
/// unsandboxed app). Names without an owner are not called, so nothing is activated.
fn inhibit(c: &zbus::blocking::Connection) -> zbus::Result<Option<Held>> {
    let xid = TOPLEVEL_XID.load(Ordering::Relaxed);
    if has_owner(c, GNOME_SM)? {
        let cookie = c
            .call_method(
                Some(GNOME_SM),
                GNOME_SM_PATH,
                Some(GNOME_SM),
                "Inhibit",
                &(identity::APP_ID, xid, INHIBIT_REASON, INHIBIT_LOGOUT),
            )?
            .body()
            .deserialize::<u32>()?;
        log::debug!("logout inhibited (cookie {cookie})");
        return Ok(Some(Held::Gnome(cookie)));
    }
    if has_owner(c, PORTAL)? {
        let window = if xid == 0 {
            String::new()
        } else {
            format!("x11:{xid:x}")
        };
        let mut options: HashMap<&str, zbus::zvariant::Value<'_>> = HashMap::new();
        options.insert("reason", INHIBIT_REASON.into());
        let handle = c
            .call_method(
                Some(PORTAL),
                PORTAL_PATH,
                Some(PORTAL_INHIBIT),
                "Inhibit",
                &(window.as_str(), INHIBIT_LOGOUT, options),
            )?
            .body()
            .deserialize::<zbus::zvariant::OwnedObjectPath>()?;
        log::debug!("logout inhibited through the portal ({})", handle.as_str());
        return Ok(Some(Held::Portal(handle)));
    }
    Ok(None)
}

fn release(c: &zbus::blocking::Connection, held: Held) {
    let r = match &held {
        Held::Gnome(cookie) => c.call_method(
            Some(GNOME_SM),
            GNOME_SM_PATH,
            Some(GNOME_SM),
            "Uninhibit",
            cookie,
        ),
        Held::Portal(handle) => c.call_method(
            Some(PORTAL),
            handle.as_str(),
            Some(PORTAL_REQUEST),
            "Close",
            &(),
        ),
    };
    match r {
        Ok(_) => log::debug!("logout no longer inhibited"),
        Err(e) => log::info!("could not release the logout inhibitor: {e}"),
    }
}

// ---------------------------------------------------------------------------------------
// Signals, a lost display and the end of the process
// ---------------------------------------------------------------------------------------

struct Global {
    recovery: Option<Arc<Recovery>>,
    /// The folder holding this window's `<pid>.sock`.
    runtime_dir: Option<PathBuf>,
}

static GLOBAL: OnceLock<Global> = OnceLock::new();
/// Write end of the pipe the signal handler hands signal numbers to.
static SIGNAL_PIPE: AtomicI32 = AtomicI32::new(-1);

/// Catch [`END_SIGNALS`] for this process: the unsaved document (from `recovery`) is
/// written as an AutoRecover snapshot and the window's socket in `runtime_dir` removed,
/// then the process ends by the same signal. Once per process; later calls return false.
pub fn install(recovery: Option<Arc<Recovery>>, runtime_dir: Option<PathBuf>) -> bool {
    if GLOBAL
        .set(Global {
            recovery,
            runtime_dir,
        })
        .is_err()
    {
        return false;
    }
    let mut fds = [-1; 2];
    // SAFETY: pipe2 fills `fds` with two new descriptors on success.
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        log::warn!(
            "signal handling unavailable: {}",
            std::io::Error::last_os_error()
        );
        return false;
    }
    let [read_fd, write_fd] = fds;
    // SAFETY: `write_fd` is ours; a full pipe must never block the handler.
    unsafe {
        let flags = libc::fcntl(write_fd, libc::F_GETFL);
        libc::fcntl(write_fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
    }
    if std::thread::Builder::new()
        .name("session-end".into())
        .spawn(move || signal_thread(read_fd))
        .is_err()
    {
        return false;
    }
    SIGNAL_PIPE.store(write_fd, Ordering::SeqCst);
    for sig in END_SIGNALS {
        if ignored_on_entry(sig) {
            // Started with it ignored (`nohup AxentraWord &`, a background job): it stays
            // ignored, as the program that started the window asked.
            log::debug!("{} is ignored, as inherited", signal_name(sig));
            continue;
        }
        // SAFETY: a zeroed sigaction with a plain handler and an empty mask is valid; the
        // handler only calls async-signal-safe functions.
        unsafe {
            let mut sa: libc::sigaction = std::mem::zeroed();
            sa.sa_sigaction = on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
            sa.sa_flags = libc::SA_RESTART;
            libc::sigemptyset(&mut sa.sa_mask);
            libc::sigaction(sig, &sa, std::ptr::null_mut());
        }
    }
    true
}

/// Whether `sig` was set to be ignored when the process started (dispositions set to
/// ignore are inherited across exec).
fn ignored_on_entry(sig: libc::c_int) -> bool {
    // SAFETY: only reads the current action into a zeroed struct.
    unsafe {
        let mut old: libc::sigaction = std::mem::zeroed();
        libc::sigaction(sig, std::ptr::null(), &mut old) == 0 && old.sa_sigaction == libc::SIG_IGN
    }
}

/// Also write the last snapshot when the process exits without returning from `main`:
/// Xlib's `exit(1)` on a broken X connection, or a panic on the UI thread. Called once
/// the window and its GL context exist, so this hook runs before the ones the graphics
/// libraries registered on the way (atexit hooks run last-registered first).
pub fn arm_exit_hook() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // SAFETY: registering a plain extern "C" function.
        if unsafe { libc::atexit(at_exit) } != 0 {
            log::warn!("could not register the exit hook");
        }
    });
}

/// `main`: the window closed normally (its own save prompt ran), so nothing is written.
pub fn closed_normally() {
    if let Some(r) = GLOBAL.get().and_then(|g| g.recovery.as_ref()) {
        r.disarm();
    }
}

/// `main`: the event loop ended with an error (the display connection went away): keep
/// the unsaved document for Document Recovery.
pub fn window_lost() {
    finish("the display connection was lost");
}

extern "C" fn on_signal(sig: libc::c_int) {
    // Async-signal-safe only: hand the number to the session-end thread.
    let fd = SIGNAL_PIPE.load(Ordering::Relaxed);
    if fd >= 0 {
        let byte = sig as u8;
        // SAFETY: write(2) and errno access are async-signal-safe; errno is restored so the
        // interrupted code does not see ours.
        unsafe {
            let errno = libc::__errno_location();
            let saved = *errno;
            libc::write(fd, (&raw const byte).cast(), 1);
            *errno = saved;
        }
    }
}

fn signal_thread(read_fd: libc::c_int) {
    loop {
        let mut byte = 0u8;
        // SAFETY: reading one byte into a local.
        let n = unsafe { libc::read(read_fd, (&raw mut byte).cast(), 1) };
        if n == 1 {
            terminate(libc::c_int::from(byte));
        }
        if n < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
            continue;
        }
        return;
    }
}

/// Write the snapshot and remove the socket, then end the process by `sig` (so the exit
/// status still says which signal ended it). Nothing on the way may stop that: a panic
/// here would end this thread with the handler still installed, and the window could then
/// no longer be ended by any of these signals.
fn terminate(sig: libc::c_int) -> ! {
    let why = signal_name(sig);
    if std::panic::catch_unwind(|| finish(why)).is_err() {
        log::error!("{why}: the window's last snapshot could not be finished");
    }
    let _ = std::panic::catch_unwind(end_file_choosers);
    // SAFETY: restoring the default action and sending the signal to this process.
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = libc::SIG_DFL;
        libc::sigemptyset(&mut sa.sa_mask);
        libc::sigaction(sig, &sa, std::ptr::null_mut());
        libc::kill(libc::getpid(), sig);
    }
    std::thread::sleep(Duration::from_secs(5));
    // SAFETY: the signal did not end the process (it is blocked everywhere): leave anyway.
    unsafe { libc::_exit(128 + sig) }
}

fn signal_name(sig: libc::c_int) -> &'static str {
    match sig {
        libc::SIGTERM => "SIGTERM",
        libc::SIGHUP => "SIGHUP",
        libc::SIGINT => "SIGINT",
        _ => "signal",
    }
}

extern "C" fn at_exit() {
    // Nothing may unwind out of an atexit hook.
    let _ = std::panic::catch_unwind(|| finish("the window ended without closing"));
}

/// The end of the process from outside: last snapshot, then the socket.
fn finish(why: &str) {
    let Some(g) = GLOBAL.get() else {
        return;
    };
    if let Some(r) = &g.recovery {
        // A writer that panics on an unusual document must not keep the socket around.
        match std::panic::catch_unwind(|| r.write_now()) {
            Ok(Ok(Some(p))) => log::warn!(
                "{why}: unsaved changes kept for Document Recovery in {}",
                p.display()
            ),
            Ok(Ok(None)) => {}
            Ok(Err(e)) => log::error!("{why}: could not write the AutoRecover snapshot: {e}"),
            Err(_) => log::error!("{why}: writing the AutoRecover snapshot failed (panic)"),
        }
    }
    if let Some(dir) = &g.runtime_dir {
        remove_window_socket(dir);
    }
}

/// The program rfd shows its file chooser with when there is no file-chooser portal
/// (listed in [`crate::programs::RUNTIME_PROGRAMS`]).
pub(crate) const FILE_CHOOSER: &str = "zenity";

/// A Save As or Open chooser open when the window is ended goes with it. rfd starts it, so
/// it is not tied to the window ([`crate::desktop::tie_to_parent`]), and would otherwise
/// stay on screen with nothing behind it. Only this process's own children are ended
/// (never another window, which is a process of its own, or a print job).
fn end_file_choosers() {
    let me = std::process::id();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return;
    };
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|s| s.parse::<libc::pid_t>().ok())
        else {
            continue;
        };
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
            continue;
        };
        if let Some((comm, ppid)) = parse_proc_stat(&stat)
            && ppid == me
            && comm == FILE_CHOOSER
        {
            // SAFETY: signalling a child of this process (unreaped children keep their
            // pid, so it cannot belong to anything else).
            unsafe { libc::kill(pid, libc::SIGTERM) };
        }
    }
}

/// The command name and parent pid from `/proc/<pid>/stat` ("123 (zenity) S 456 ...";
/// the name may itself hold spaces and parentheses).
fn parse_proc_stat(stat: &str) -> Option<(&str, u32)> {
    let open = stat.find('(')?;
    let close = stat.rfind(')')?;
    let comm = stat.get(open + 1..close)?;
    let mut rest = stat.get(close + 1..)?.split_whitespace();
    let _state = rest.next()?;
    Some((comm, rest.next()?.parse().ok()?))
}

/// Remove this process's `<pid>.sock` (as [`crate::instance::InstanceServer`]'s drop does,
/// which does not run when the process is ended), and a per-profile runtime folder with it
/// once it is empty.
fn remove_window_socket(runtime_dir: &Path) {
    let socket = runtime_dir.join(format!("{}.sock", std::process::id()));
    if std::fs::remove_file(&socket).is_ok() && crate::instance::is_profile_runtime_dir(runtime_dir)
    {
        let _ = std::fs::remove_dir(runtime_dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::HostConfig;
    use crate::engine::input;
    use crate::test_support::{short_temp_dir, temp_dir};
    use std::os::unix::process::ExitStatusExt as _;
    use std::process::{Command, Stdio};
    use std::time::Instant;

    fn fonts() -> Arc<aw_text::FontSystem> {
        static F: OnceLock<Arc<aw_text::FontSystem>> = OnceLock::new();
        F.get_or_init(|| Arc::new(aw_text::FontSystem::new()))
            .clone()
    }

    fn editor_host(dir: &Path) -> EditorHost {
        EditorHost::with_fonts(HostConfig::headless(dir.join("run")), fonts())
    }

    fn wait_for(what: &str, timeout: Duration, mut f: impl FnMut() -> bool) {
        let t = Instant::now();
        while !f() {
            assert!(t.elapsed() < timeout, "timed out waiting for {what}");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// The snapshot `<dir>/*.docx` with a sidecar (the only one), and its meta.
    fn only_snapshot_doc(dir: &Path) -> (aw_model::Document, RecoverMeta) {
        let jsons: Vec<PathBuf> = std::fs::read_dir(dir)
            .expect("AutoRecover folder")
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "json"))
            .collect();
        assert_eq!(jsons.len(), 1, "one snapshot in {}", dir.display());
        let meta: RecoverMeta =
            serde_json::from_slice(&std::fs::read(&jsons[0]).unwrap()).expect("sidecar");
        let bytes = std::fs::read(jsons[0].with_extension("docx")).expect("snapshot .docx");
        let (doc, _) = aw_docx::read_docx(&bytes).expect("snapshot opens");
        (doc, meta)
    }

    /// The text of the only snapshot in `dir`, and its meta.
    fn only_snapshot(dir: &Path) -> (String, RecoverMeta) {
        let (doc, meta) = only_snapshot_doc(dir);
        (doc.plain_text(), meta)
    }

    /// File > Info properties are no edit (no new editor revision). Typed on a document
    /// that was already unsaved, they used to be missing from both the periodic and the
    /// last snapshot.
    #[test]
    fn properties_changed_on_an_unsaved_document_are_in_the_snapshots() {
        let dir = temp_dir("session-end-props");
        let ar = dir.join("autorecover");
        let recovery = Recovery::new(ar.clone(), true);
        let mut host = GuardedHost::new(editor_host(&dir), recovery.clone(), None);
        input::type_text(host.inner_mut(), "Body text first");
        assert!(host.is_dirty());
        host.autorecover(&ar).unwrap().expect("periodic snapshot");
        assert_eq!(host.autorecover(&ar).unwrap(), None, "nothing new yet");

        let mut props = host.properties();
        props.title = "PropTitleXYZ".into();
        host.set_properties(props);
        assert!(host.is_dirty());
        host.autorecover(&ar)
            .unwrap()
            .expect("the new title is a change worth a snapshot");
        let (doc, _) = only_snapshot_doc(&ar);
        assert_eq!(doc.core.title.as_deref(), Some("PropTitleXYZ"));

        // Properties set again, then the window is ended: the last snapshot has them.
        let mut props = host.properties();
        props.tags = "TagABC".into();
        host.set_properties(props.clone());
        // The same values again change nothing.
        host.set_properties(props);
        recovery.write_now().unwrap().expect("last snapshot");
        let (doc, _) = only_snapshot_doc(&ar);
        assert_eq!(doc.core.title.as_deref(), Some("PropTitleXYZ"));
        assert_eq!(doc.core.keywords.as_deref(), Some("TagABC"));
        assert!(doc.plain_text().contains("Body text first"));
    }

    /// Document Recovery shows the file a snapshot came from. A recovered document is
    /// unsaved and has no path of its own; its snapshots (periodic and last) used to
    /// record none, so after the window was ended a second time the entry no longer said
    /// where the document came from.
    #[test]
    fn a_recovered_document_keeps_its_original_file_in_later_snapshots() {
        let dir = temp_dir("session-end-recovered");
        let ar = dir.join("autorecover");
        let report = dir.join("Documents/Report.docx");
        let dead = RecoverMeta {
            original_path: Some(report.clone()),
            saved_at: "2026-10-21T08:00:00Z".into(),
            pid: i32::MAX as u32 - 13,
            title: "Report".into(),
        };
        assert!(!files::pid_alive(dead.pid));
        let bytes =
            aw_docx::write_docx(&aw_model::testing::doc_with_paragraphs(&["First session"]))
                .unwrap();
        files::write_autorecover(&ar, "ended-once", &bytes, &dead).unwrap();
        let item = files::find_recoverable(&ar).pop().expect("offered");

        let recovery = Recovery::new(ar.clone(), true);
        let mut host = GuardedHost::new(editor_host(&dir), recovery.clone(), None);
        host.inner_mut().recover(&item).unwrap();
        assert!(host.is_dirty());
        assert_eq!(host.title(), "Report (Recovered)");
        assert_eq!(host.path(), None);
        // Save As starts in the file's folder (passed through, not the trait's default).
        assert_eq!(host.save_as_folder(), report.parent());

        input::type_text(host.inner_mut(), "Second session ");
        host.autorecover(&ar).unwrap().expect("periodic snapshot");
        let (_, json) = host.inner().autorec.files.clone().expect("taken over");
        assert_ne!(json, item.json, "an AutoRecover id of its own");
        let meta = read_meta(&json).expect("sidecar");
        assert_eq!(meta.original_path.as_deref(), Some(report.as_path()));
        assert_eq!(meta.title, "Report");

        input::type_text(host.inner_mut(), "and more ");
        assert!(host.is_dirty());
        recovery.write_now().unwrap().expect("last snapshot");
        let (text, meta) = only_snapshot(&ar);
        assert!(
            text.contains("Second session and more First session"),
            "{text:?}"
        );
        assert_eq!(meta.original_path, Some(report));
        assert_eq!(meta.title, "Report");

        // Another document in the window is not that file any more.
        host.new_document(TemplateKind::Blank);
        input::type_text(host.inner_mut(), "Unrelated");
        assert!(host.is_dirty());
        assert_eq!(host.original_path(), None);
    }

    #[test]
    fn proc_stat_lines() {
        assert_eq!(
            parse_proc_stat("123 (zenity) S 456 123 123 0 -1 4194560"),
            Some(("zenity", 456))
        );
        assert_eq!(
            parse_proc_stat("9 (a) b (c)) R 1 9 9"),
            Some(("a) b (c)", 1))
        );
        assert_eq!(parse_proc_stat("garbage"), None);
        let own = std::fs::read_to_string("/proc/self/stat").unwrap();
        let (_, ppid) = parse_proc_stat(&own).unwrap();
        // SAFETY: getppid has no preconditions.
        assert_eq!(ppid as libc::pid_t, unsafe { libc::getppid() });
    }

    #[test]
    fn the_unsaved_document_is_published_and_written_once() {
        let dir = temp_dir("session-end-write");
        let ar = dir.join("autorecover");
        let recovery = Recovery::new(ar.clone(), true);
        let mut host = GuardedHost::new(editor_host(&dir), recovery.clone(), None);
        assert!(!host.is_dirty());
        assert!(
            !recovery.has_unsaved(),
            "a clean document has nothing to keep"
        );
        assert_eq!(recovery.write_now().unwrap(), None);

        // A fresh Recovery: the one above is spent.
        let recovery = Recovery::new(ar.clone(), true);
        host = GuardedHost::new(editor_host(&dir), recovery.clone(), None);
        input::type_text(host.inner_mut(), "Important unsaved paragraph");
        host.inner_mut().refresh();
        assert!(host.is_dirty());
        assert!(recovery.has_unsaved());
        let id = host.inner().autorec.id.clone();
        let written = recovery.write_now().unwrap().expect("snapshot written");
        assert_eq!(
            written,
            ar.join(format!("{id}.docx")),
            "the window's own id"
        );
        let (text, meta) = only_snapshot(&ar);
        assert!(text.contains("Important unsaved paragraph"), "{text:?}");
        assert_eq!(meta.pid, std::process::id());
        assert_eq!(meta.title, "Document1");
        assert_eq!(meta.original_path, None);
        assert_eq!(recovery.write_now().unwrap(), None, "written once");
    }

    #[test]
    fn a_normal_close_or_autorecover_off_writes_nothing() {
        let dir = temp_dir("session-end-closed");
        let ar = dir.join("autorecover");
        let recovery = Recovery::new(ar.clone(), true);
        let mut host = GuardedHost::new(editor_host(&dir), recovery.clone(), None);
        input::type_text(host.inner_mut(), "Discarded");
        assert!(host.is_dirty());
        recovery.disarm();
        assert_eq!(recovery.write_now().unwrap(), None);

        let recovery = Recovery::new(ar.clone(), true);
        let mut host = GuardedHost::new(editor_host(&dir), recovery.clone(), None);
        let mut settings = Settings::default();
        settings.save.autorecover_enabled = false;
        host.settings_changed(&settings);
        input::type_text(host.inner_mut(), "Not kept");
        assert!(host.is_dirty());
        assert_eq!(recovery.write_now().unwrap(), None, "AutoRecover is off");
        assert!(!ar.join("x").exists() && std::fs::read_dir(&ar).is_err());
    }

    #[test]
    fn saving_clears_the_published_document() {
        let dir = temp_dir("session-end-saved");
        let recovery = Recovery::new(dir.join("autorecover"), true);
        let mut host = GuardedHost::new(editor_host(&dir), recovery.clone(), None);
        input::type_text(host.inner_mut(), "Saved text");
        assert!(host.is_dirty() && recovery.has_unsaved());
        host.save(&dir.join("Saved.docx"), SaveFormat::Docx)
            .expect("save");
        assert!(!recovery.has_unsaved(), "nothing unsaved after a save");
        assert!(!host.is_dirty());
    }

    /// Wayland: winit leaves its loop with an error and eframe drops the window first,
    /// whose AutoRecover state removes (or renames) its periodic snapshot. The published
    /// copy is still written afterwards, with the latest text.
    #[test]
    fn the_snapshot_outlives_the_dropped_window() {
        let dir = temp_dir("session-end-dropped");
        let ar = dir.join("autorecover");
        let recovery = Recovery::new(ar.clone(), true);
        let mut host = GuardedHost::new(editor_host(&dir), recovery.clone(), None);
        input::type_text(host.inner_mut(), "First part");
        host.autorecover(&ar).expect("periodic snapshot");
        input::type_text(host.inner_mut(), " and the rest");
        host.inner_mut().autorec.keep_on_close = false;
        assert!(host.is_dirty());
        drop(host);
        assert!(
            std::fs::read_dir(&ar).unwrap().next().is_none(),
            "the window removed its periodic snapshot"
        );
        recovery
            .write_now()
            .unwrap()
            .expect("written after the drop");
        let (text, _) = only_snapshot(&ar);
        assert!(text.contains("First part and the rest"), "{text:?}");
    }

    #[test]
    fn snapshot_titles_drop_the_recovered_marks() {
        assert_eq!(snapshot_title("Report (Recovered)"), "Report");
        assert_eq!(
            snapshot_title("Document1 (Unsaved 2026-10-21 18.02)"),
            "Document1"
        );
        assert_eq!(snapshot_title("Plain"), "Plain");
    }

    #[test]
    fn the_socket_removed_is_the_one_the_window_listens_on() {
        let dir = short_temp_dir("se");
        let server = crate::instance::InstanceServer::start(&dir, || {}).expect("socket");
        let sockets = || {
            std::fs::read_dir(&dir)
                .unwrap()
                .flatten()
                .filter(|e| e.path().extension().is_some_and(|x| x == "sock"))
                .count()
        };
        assert_eq!(sockets(), 1);
        remove_window_socket(&dir);
        assert_eq!(sockets(), 0);
        drop(server);
    }

    /// Every `DocumentHost` method is passed through: a trait method `GuardedHost` does
    /// not implement would silently run the trait's default in the real window.
    #[test]
    fn guarded_host_passes_every_method_through() {
        fn methods(src: &str, start: &str) -> Vec<String> {
            let body = src.split_once(start).expect(start).1;
            let body = body.split("\n}\n").next().unwrap();
            let mut out: Vec<String> = body
                .lines()
                .filter_map(|l| l.trim_start().strip_prefix("fn "))
                .map(|l| l.split(['(', '<']).next().unwrap().trim().to_owned())
                .collect();
            out.sort();
            out
        }
        let trait_methods = methods(include_str!("host.rs"), "pub trait DocumentHost {");
        let ours = methods(
            include_str!("session_end.rs"),
            "impl DocumentHost for GuardedHost {",
        );
        assert!(trait_methods.len() > 30, "{trait_methods:?}");
        assert_eq!(
            ours, trait_methods,
            "DocumentHost changed: pass the new method through in session_end::GuardedHost"
        );
    }

    // --- the logout inhibitor, against a private bus with fake services -----------------

    /// A private dbus-daemon (no service activation), killed with the test.
    struct PrivateBus {
        child: std::process::Child,
        address: String,
    }

    impl PrivateBus {
        fn start(tag: &str) -> Option<Self> {
            let dir = short_temp_dir(tag);
            let config = dir.join("bus.conf");
            std::fs::write(
                &config,
                format!(
                    r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:path={}/bus</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
"#,
                    dir.display()
                ),
            )
            .ok()?;
            // A test fixture: the app itself never starts a bus (the programs it starts
            // are in crate::programs, which leaves test code out).
            let mut child = match Command::new("dbus-daemon")
                .arg(format!("--config-file={}", config.display()))
                .args(["--nofork", "--print-address=1"])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
            {
                Ok(c) => c,
                Err(e) => {
                    eprintln!("skipping: no dbus-daemon ({e})");
                    return None;
                }
            };
            let mut line = String::new();
            use std::io::BufRead as _;
            std::io::BufReader::new(child.stdout.take()?)
                .read_line(&mut line)
                .ok()?;
            let address = line.trim().to_owned();
            if address.is_empty() {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Some(Self { child, address })
        }
    }

    impl Drop for PrivateBus {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    #[derive(Clone, Default)]
    struct Calls(Arc<Mutex<Vec<String>>>);

    impl Calls {
        fn push(&self, s: String) {
            self.0.lock().unwrap().push(s);
        }
        fn get(&self) -> Vec<String> {
            self.0.lock().unwrap().clone()
        }
    }

    struct FakeSessionManager {
        calls: Calls,
        next: u32,
    }

    #[zbus::interface(name = "org.gnome.SessionManager")]
    impl FakeSessionManager {
        fn inhibit(
            &mut self,
            app_id: String,
            toplevel_xid: u32,
            reason: String,
            flags: u32,
        ) -> u32 {
            self.next += 1;
            self.calls.push(format!(
                "Inhibit {app_id} {toplevel_xid} {reason} {flags} -> {}",
                self.next
            ));
            self.next
        }
        fn uninhibit(&mut self, cookie: u32) {
            self.calls.push(format!("Uninhibit {cookie}"));
        }
    }

    struct FakePortal {
        calls: Calls,
    }

    const REQUEST: &str = "/org/freedesktop/portal/desktop/request/1_1/t1";

    #[zbus::interface(name = "org.freedesktop.portal.Inhibit")]
    impl FakePortal {
        fn inhibit(
            &mut self,
            window: String,
            flags: u32,
            options: HashMap<String, zbus::zvariant::OwnedValue>,
        ) -> zbus::zvariant::OwnedObjectPath {
            let reason = options
                .get("reason")
                .and_then(|v| v.try_clone().ok())
                .and_then(|v| String::try_from(v).ok())
                .unwrap_or_default();
            self.calls
                .push(format!("Inhibit '{window}' {flags} {reason}"));
            zbus::zvariant::OwnedObjectPath::try_from(REQUEST).unwrap()
        }
    }

    struct FakeRequest {
        calls: Calls,
    }

    #[zbus::interface(name = "org.freedesktop.portal.Request")]
    impl FakeRequest {
        fn close(&mut self) {
            self.calls.push("Close".into());
        }
    }

    #[test]
    fn unsaved_changes_inhibit_logout_until_saved() {
        let Some(bus) = PrivateBus::start("sm") else {
            return;
        };
        let calls = Calls::default();
        let _service = zbus::blocking::connection::Builder::address(bus.address.as_str())
            .unwrap()
            .serve_at(
                GNOME_SM_PATH,
                FakeSessionManager {
                    calls: calls.clone(),
                    next: 41,
                },
            )
            .unwrap()
            .name(GNOME_SM)
            .unwrap()
            .build()
            .expect("fake session manager");
        set_toplevel_xid(0);

        let dir = temp_dir("session-end-inhibit");
        let recovery = Recovery::new(dir.join("autorecover"), true);
        let inhibitor = Inhibitor::spawn(Bus::Address(bus.address.clone())).unwrap();
        let mut host = GuardedHost::new(editor_host(&dir), recovery, Some(inhibitor));
        assert!(!host.is_dirty());
        std::thread::sleep(Duration::from_millis(200));
        assert!(calls.get().is_empty(), "a clean window inhibits nothing");

        input::type_text(host.inner_mut(), "Unsaved");
        assert!(host.is_dirty());
        wait_for("Inhibit", Duration::from_secs(10), || {
            !calls.get().is_empty()
        });
        assert_eq!(
            calls.get(),
            vec!["Inhibit axentra-word 0 Unsaved documents 1 -> 42".to_owned()]
        );
        // More typing keeps the one inhibitor.
        input::type_text(host.inner_mut(), " text");
        assert!(host.is_dirty());

        host.save(&dir.join("Saved.docx"), SaveFormat::Docx)
            .expect("save");
        wait_for("Uninhibit", Duration::from_secs(10), || {
            calls.get().len() == 2
        });
        assert_eq!(calls.get()[1], "Uninhibit 42");

        // Unsaved again, then the window closes: released with it.
        input::type_text(host.inner_mut(), " more");
        assert!(host.is_dirty());
        wait_for("second Inhibit", Duration::from_secs(10), || {
            calls.get().len() == 3
        });
        drop(host);
        wait_for("release on close", Duration::from_secs(10), || {
            calls.get().len() == 4
        });
        assert_eq!(calls.get()[3], "Uninhibit 43");
    }

    #[test]
    fn the_portal_is_used_without_gnome_session() {
        let Some(bus) = PrivateBus::start("pt") else {
            return;
        };
        let calls = Calls::default();
        let _service = zbus::blocking::connection::Builder::address(bus.address.as_str())
            .unwrap()
            .serve_at(
                PORTAL_PATH,
                FakePortal {
                    calls: calls.clone(),
                },
            )
            .unwrap()
            .serve_at(
                REQUEST,
                FakeRequest {
                    calls: calls.clone(),
                },
            )
            .unwrap()
            .name(PORTAL)
            .unwrap()
            .build()
            .expect("fake portal");
        let inhibitor = Inhibitor::spawn(Bus::Address(bus.address.clone())).unwrap();
        inhibitor.set(true);
        wait_for("portal Inhibit", Duration::from_secs(10), || {
            !calls.get().is_empty()
        });
        assert_eq!(calls.get()[0], "Inhibit '' 1 Unsaved documents");
        inhibitor.set(false);
        wait_for("portal Close", Duration::from_secs(10), || {
            calls.get().len() == 2
        });
        assert_eq!(calls.get()[1], "Close");
    }

    #[test]
    fn no_session_manager_is_not_an_error() {
        let Some(bus) = PrivateBus::start("no") else {
            return;
        };
        let inhibitor = Inhibitor::spawn(Bus::Address(bus.address.clone())).unwrap();
        inhibitor.set(true);
        inhibitor.set(false);
        inhibitor.set(true);
        drop(inhibitor);
        // Nothing to assert beyond "no panic, no hang": the thread ends with the channel.
        std::thread::sleep(Duration::from_millis(200));
    }

    // --- signals and exit(1), in a child process -------------------------------------------

    const CHILD_ENV: &str = "AXENTRA_WORD_SESSION_END_CHILD";

    /// Makes [`Recovery::write_now`] panic, as the writer might on an unusual document.
    pub(super) static PANIC_WHILE_WRITING: std::sync::atomic::AtomicBool =
        std::sync::atomic::AtomicBool::new(false);

    /// The child: an unsaved window whose process is then ended (see the tests below).
    /// `how`: "exit" (Xlib's exit(1)), "panic" (the writer panics), "chooser" (a file
    /// chooser is open), anything else: wait to be signalled.
    fn child(dir: &Path, how: &str) -> ! {
        let run = dir.join("run");
        std::fs::create_dir_all(&run).unwrap();
        let recovery = Recovery::new(dir.join("autorecover"), true);
        assert!(install(Some(recovery.clone()), Some(run.clone())));
        arm_exit_hook();
        let mut host = GuardedHost::new(
            EditorHost::new(HostConfig::headless(run.clone())),
            recovery,
            None,
        );
        input::type_text(host.inner_mut(), "Important unsaved paragraph");
        assert!(host.is_dirty());
        // Stands in for the window's socket.
        std::fs::write(run.join(format!("{}.sock", std::process::id())), b"").unwrap();
        let mut _chooser = None;
        match how {
            "panic" => PANIC_WHILE_WRITING.store(true, Ordering::SeqCst),
            "chooser" => {
                // What rfd starts without a portal: a program called zenity, started by
                // the app (here a copy of sleep), not tied to the window.
                let fake = dir.join(FILE_CHOOSER);
                std::fs::copy(sleep_program(), &fake).unwrap();
                let c = Command::new(&fake)
                    .arg("60")
                    .stdin(Stdio::null())
                    .spawn()
                    .unwrap();
                std::fs::write(dir.join("chooser.pid"), c.id().to_string()).unwrap();
                _chooser = Some(c);
            }
            _ => {}
        }
        std::fs::write(dir.join("ready"), b"").unwrap();
        if how == "exit" {
            // What Xlib does when the X connection breaks.
            std::process::exit(1);
        }
        loop {
            std::thread::sleep(Duration::from_secs(1));
        }
    }

    fn sleep_program() -> &'static Path {
        ["/usr/bin/sleep", "/bin/sleep"]
            .into_iter()
            .map(Path::new)
            .find(|p| p.is_file())
            .expect("sleep")
    }

    /// Start the child test process (with `ignore`d signals, as `nohup` starts a program)
    /// and wait until its document is unsaved. An "exit" child may already have ended.
    fn start_child(
        test: &str,
        how: &str,
        ignore: &[libc::c_int],
    ) -> (std::process::Child, PathBuf) {
        use std::os::unix::process::CommandExt as _;
        let dir = temp_dir(&format!("session-end-{how}"));
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        cmd.args([test, "--exact", "--nocapture", "--test-threads=1"])
            .env(CHILD_ENV, format!("{how}:{}", dir.display()))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let ignore = ignore.to_vec();
        // SAFETY: signal(2) is async-signal-safe; nothing is allocated after fork.
        unsafe {
            cmd.pre_exec(move || {
                for &sig in &ignore {
                    libc::signal(sig, libc::SIG_IGN);
                }
                Ok(())
            });
        }
        let mut child = cmd.spawn().expect("child test process");
        let t = Instant::now();
        while !dir.join("ready").exists() {
            if let Some(status) = child.try_wait().unwrap() {
                assert_eq!(how, "exit", "child ended early: {status}");
                break;
            }
            if t.elapsed() > Duration::from_secs(60) {
                let _ = child.kill();
                let _ = child.wait();
                panic!("child never got ready");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        (child, dir)
    }

    fn signal_child(child: &std::process::Child, sig: libc::c_int) {
        // SAFETY: signalling the child this test started.
        unsafe { libc::kill(child.id() as libc::pid_t, sig) };
    }

    /// Wait for the child to end; one that does not is killed and the test fails.
    fn wait_end(child: &mut std::process::Child) -> std::process::ExitStatus {
        let t = Instant::now();
        loop {
            if let Some(s) = child.try_wait().unwrap() {
                return s;
            }
            if t.elapsed() > Duration::from_secs(30) {
                let _ = child.kill();
                let _ = child.wait();
                panic!("child did not end");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn run_child(test: &str, how: &str) -> (std::process::ExitStatus, PathBuf, u32) {
        let (mut child, dir) = start_child(test, how, &[]);
        if how == "signal" {
            signal_child(&child, libc::SIGTERM);
        }
        let pid = child.id();
        (wait_end(&mut child), dir, pid)
    }

    fn child_mode() -> Option<(String, PathBuf)> {
        let v = std::env::var(CHILD_ENV).ok()?;
        let (how, dir) = v.split_once(':')?;
        Some((how.to_owned(), PathBuf::from(dir)))
    }

    #[test]
    fn sigterm_keeps_the_unsaved_document_for_recovery() {
        if let Some((how, dir)) = child_mode() {
            child(&dir, &how);
        }
        let (status, dir, pid) = run_child(
            "session_end::tests::sigterm_keeps_the_unsaved_document_for_recovery",
            "signal",
        );
        assert_eq!(status.signal(), Some(libc::SIGTERM), "ended by the signal");
        let (text, meta) = only_snapshot(&dir.join("autorecover"));
        assert!(text.contains("Important unsaved paragraph"), "{text:?}");
        assert_eq!(meta.pid, pid);
        assert!(
            !dir.join("run").join(format!("{pid}.sock")).exists(),
            "the socket is removed"
        );
        // Document Recovery offers it now that the process is gone.
        assert_eq!(files::find_recoverable(&dir.join("autorecover")).len(), 1);
    }

    #[test]
    fn exit_from_inside_the_event_loop_keeps_the_unsaved_document() {
        if let Some((how, dir)) = child_mode() {
            child(&dir, &how);
        }
        let (status, dir, pid) = run_child(
            "session_end::tests::exit_from_inside_the_event_loop_keeps_the_unsaved_document",
            "exit",
        );
        assert_eq!(status.code(), Some(1));
        let (text, meta) = only_snapshot(&dir.join("autorecover"));
        assert!(text.contains("Important unsaved paragraph"), "{text:?}");
        assert_eq!(meta.pid, pid);
        assert!(!dir.join("run").join(format!("{pid}.sock")).exists());
    }

    /// `nohup AxentraWord &` (or a background job) starts the window with SIGHUP and SIGINT
    /// ignored: closing the terminal must not end it, as it did not before the window
    /// caught these signals. SIGTERM (logout, shutdown) still keeps the document.
    #[test]
    fn signals_ignored_at_start_stay_ignored() {
        if let Some((how, dir)) = child_mode() {
            child(&dir, &how);
        }
        let (mut child, dir) = start_child(
            "session_end::tests::signals_ignored_at_start_stay_ignored",
            "nohup",
            &[libc::SIGHUP, libc::SIGINT],
        );
        signal_child(&child, libc::SIGHUP);
        signal_child(&child, libc::SIGINT);
        std::thread::sleep(Duration::from_millis(700));
        let ended = child.try_wait().unwrap();
        assert!(ended.is_none(), "ended by an ignored signal: {ended:?}");
        assert!(
            std::fs::read_dir(dir.join("autorecover")).is_err(),
            "nothing written for an ignored signal"
        );
        signal_child(&child, libc::SIGTERM);
        assert_eq!(wait_end(&mut child).signal(), Some(libc::SIGTERM));
        let (text, _) = only_snapshot(&dir.join("autorecover"));
        assert!(text.contains("Important unsaved paragraph"), "{text:?}");
    }

    /// A writer panic while the last snapshot is written used to end the session-end thread
    /// with the handler still installed: the window then ignored SIGTERM, SIGHUP and
    /// Ctrl+C for good (systemd waits 90 s at logout, then kills it).
    #[test]
    fn a_panic_while_writing_still_ends_the_window_by_the_signal() {
        if let Some((how, dir)) = child_mode() {
            child(&dir, &how);
        }
        let (mut child, dir) = start_child(
            "session_end::tests::a_panic_while_writing_still_ends_the_window_by_the_signal",
            "panic",
            &[],
        );
        let pid = child.id();
        signal_child(&child, libc::SIGTERM);
        assert_eq!(wait_end(&mut child).signal(), Some(libc::SIGTERM));
        assert!(
            !dir.join("run").join(format!("{pid}.sock")).exists(),
            "the socket is still removed"
        );
    }

    /// The start time of a live (not zombie) process.
    fn proc_start(pid: libc::pid_t) -> Option<u64> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let fields: Vec<&str> = stat.rsplit_once(')')?.1.split_whitespace().collect();
        if fields.first() == Some(&"Z") {
            return None;
        }
        fields.get(19)?.parse().ok()
    }

    /// The fallback Save As chooser (zenity, without a portal) used to stay on screen after
    /// the window was ended by a signal.
    #[test]
    fn an_open_file_chooser_ends_with_the_window() {
        if let Some((how, dir)) = child_mode() {
            child(&dir, &how);
        }
        let (mut child, dir) = start_child(
            "session_end::tests::an_open_file_chooser_ends_with_the_window",
            "chooser",
            &[],
        );
        let chooser: libc::pid_t = std::fs::read_to_string(dir.join("chooser.pid"))
            .unwrap()
            .parse()
            .unwrap();
        let start = proc_start(chooser).expect("the chooser runs");
        signal_child(&child, libc::SIGTERM);
        assert_eq!(wait_end(&mut child).signal(), Some(libc::SIGTERM));
        let t = Instant::now();
        while proc_start(chooser) == Some(start) {
            if t.elapsed() > Duration::from_secs(10) {
                // SAFETY: the chooser this test's child started (same pid and start time).
                unsafe { libc::kill(chooser, libc::SIGKILL) };
                panic!("the file chooser outlived the window");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    // --- Document Recovery in two windows ------------------------------------------------

    /// A window that lists the crashed window's snapshot and opens it from its Document
    /// Recovery pane, types into whatever it then shows, and waits to be ended.
    fn recovering_window(dir: &Path, which: &str) -> ! {
        let run = dir.join("run");
        std::fs::create_dir_all(&run).unwrap();
        let ar = dir.join("autorecover");
        let recovery = Recovery::new(ar.clone(), true);
        assert!(install(Some(recovery.clone()), Some(run.clone())));
        let mut host = GuardedHost::new(
            EditorHost::new(HostConfig::headless(run.clone())),
            recovery,
            None,
        );
        // The entry as both windows listed it when they started.
        let (docx, json) = files::autorecover_paths(&ar, "crashed");
        let item = files::RecoverItem {
            docx,
            json,
            meta: RecoverMeta {
                title: "Document1".into(),
                ..RecoverMeta::default()
            },
        };
        host.inner_mut().recover(&item).unwrap();
        let typed = format!("{} typed in {which} ", which.repeat(3).to_uppercase());
        input::type_text(host.inner_mut(), &typed);
        assert!(host.is_dirty());
        let note = host
            .inner()
            .message
            .as_ref()
            .map(|(m, _)| m.clone())
            .unwrap_or_default();
        std::fs::write(
            dir.join(format!("note-{which}")),
            format!("{}\n{note}", host.title()),
        )
        .unwrap();
        std::fs::write(dir.join(format!("ready-{which}")), b"").unwrap();
        loop {
            std::thread::sleep(Duration::from_secs(1));
        }
    }

    /// Two windows both listed one Document Recovery entry. Both could open it and then
    /// shared its AutoRecover id, so when the session ended one window's last snapshot
    /// silently replaced the other's. Now the second Open finds it already open in the
    /// first window, and each window's work ends up in a snapshot of its own.
    #[test]
    fn two_windows_never_share_a_recovered_document() {
        if let Some((how, dir)) = child_mode()
            && let Some(which) = how.strip_prefix("recover-")
        {
            recovering_window(&dir, which);
        }
        let dir = temp_dir("session-end-two-windows");
        let ar = dir.join("autorecover");
        let crashed = RecoverMeta {
            original_path: None,
            saved_at: "2026-10-22T08:00:00Z".into(),
            pid: i32::MAX as u32 - 19,
            title: "Document1".into(),
        };
        let bytes = aw_docx::write_docx(&aw_model::testing::doc_with_paragraphs(&[
            "Original crash text",
        ]))
        .unwrap();
        files::write_autorecover(&ar, "crashed", &bytes, &crashed).unwrap();
        let spawn = |which: &str| {
            let child = Command::new(std::env::current_exe().unwrap())
                .args([
                    "session_end::tests::two_windows_never_share_a_recovered_document",
                    "--exact",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env(CHILD_ENV, format!("recover-{which}:{}", dir.display()))
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("child test process");
            wait_for(&format!("window {which}"), Duration::from_secs(60), || {
                dir.join(format!("ready-{which}")).exists()
            });
            child
        };
        let mut a = spawn("a");
        let mut b = spawn("b");
        let note =
            |which: &str| std::fs::read_to_string(dir.join(format!("note-{which}"))).unwrap();
        assert!(
            note("a").starts_with("Document1 (Recovered)\n"),
            "{}",
            note("a")
        );
        assert!(
            !note("b").contains("(Recovered)")
                && note("b").contains("Document1 is already open in another window."),
            "{}",
            note("b")
        );
        // The session ends.
        for c in [&a, &b] {
            signal_child(c, libc::SIGTERM);
        }
        assert_eq!(wait_end(&mut a).signal(), Some(libc::SIGTERM));
        assert_eq!(wait_end(&mut b).signal(), Some(libc::SIGTERM));
        let mut snapshots: Vec<(u32, String, String)> = std::fs::read_dir(&ar)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "json"))
            .map(|json| {
                let meta = read_meta(&json).expect("sidecar");
                let docx = std::fs::read(json.with_extension("docx")).expect("snapshot");
                let (doc, _) = aw_docx::read_docx(&docx).expect("opens");
                (meta.pid, meta.title, doc.plain_text())
            })
            .collect();
        snapshots.sort();
        assert_eq!(snapshots.len(), 2, "one snapshot per window: {snapshots:?}");
        let of = |pid: u32| snapshots.iter().find(|s| s.0 == pid).expect("its snapshot");
        let (_, title_a, text_a) = of(a.id());
        assert_eq!(title_a, "Document1");
        assert!(
            text_a.contains("AAA typed in a") && text_a.contains("Original crash text"),
            "{snapshots:?}"
        );
        assert!(!text_a.contains("BBB"), "{text_a:?}");
        let (_, _, text_b) = of(b.id());
        assert!(text_b.contains("BBB typed in b"), "{text_b:?}");
        assert!(!text_b.contains("Original crash text") && !text_b.contains("AAA"));
        // Both are offered at the next start, as two entries.
        assert_eq!(files::find_recoverable(&ar).len(), 2);
    }
}
