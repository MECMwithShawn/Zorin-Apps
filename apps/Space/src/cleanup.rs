//! Cleanup tab: rebuildable items found in the finished scan, deleted only after confirmation.
use super::*;
use egui::{Align2, Frame, Id, Rect, RichText, Ui, pos2};
use rustix::fd::{AsFd, OwnedFd};
use rustix::fs::{AtFlags, Dir, FileType, Mode, OFlags, StatxAttributes, StatxFlags};
use rustix::io::Errno;
use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;

const CACHEDIR_SIGNATURE: &[u8] = b"Signature: 8a477f597d28d172789f06886806bc55";
const ROW: f32 = 30.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    RustBuild,
    TaggedCache,
    NodeModules,
    PyCache,
    PipCache,
    Thumbnails,
    BrowserCache,
    Trash,
}

impl Kind {
    pub const ALL: [Kind; 8] = [
        Kind::RustBuild,
        Kind::TaggedCache,
        Kind::NodeModules,
        Kind::PyCache,
        Kind::PipCache,
        Kind::Thumbnails,
        Kind::BrowserCache,
        Kind::Trash,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Kind::RustBuild => "Rust build output",
            Kind::TaggedCache => "Tagged cache",
            Kind::NodeModules => "Node packages",
            Kind::PyCache => "Python bytecode",
            Kind::PipCache => "pip cache",
            Kind::Thumbnails => "Thumbnails",
            Kind::BrowserCache => "Browser cache",
            Kind::Trash => "Trash",
        }
    }
    pub fn note(self) -> &'static str {
        match self {
            Kind::RustBuild => "Cargo rebuilds it on the next build",
            Kind::TaggedCache => "Marked by its program as safe to delete",
            Kind::NodeModules => "Comes back with npm install",
            Kind::PyCache => "Python recreates it when the code runs",
            Kind::PipCache => "Downloads again when needed",
            Kind::Thumbnails => "Picture previews; Files makes them again",
            Kind::BrowserCache => "Saved web page files; close the browser first. Sign-ins and history stay",
            Kind::Trash => "Empties the Trash for good",
        }
    }
    fn color(self) -> Color32 {
        match self {
            Kind::RustBuild => Color32::from_rgb(240, 150, 90),
            Kind::TaggedCache => Color32::from_rgb(120, 170, 240),
            Kind::NodeModules => Color32::from_rgb(140, 200, 100),
            Kind::PyCache => Color32::from_rgb(240, 210, 90),
            Kind::PipCache => Color32::from_rgb(190, 140, 240),
            Kind::Thumbnails => Color32::from_rgb(90, 200, 200),
            Kind::BrowserCache => Color32::from_rgb(240, 120, 150),
            Kind::Trash => Color32::from_rgb(160, 175, 190),
        }
    }
}

/// A small pill: Safe, Review or Keep, starting at `left` and centred on its y.
fn advice_badge(ui: &Ui, left_center: egui::Pos2, a: Advice) {
    let r = Rect::from_min_size(pos2(left_center.x, left_center.y - 10.0), vec2(60.0, 20.0));
    let c = a.color();
    ui.painter().rect(r, 10, c.gamma_multiply(0.16), Stroke::new(1.0, c.gamma_multiply(0.7)), StrokeKind::Inside);
    ui.painter().text(r.center(), Align2::CENTER_CENTER, a.name(), semibold(11.5), c);
}

fn items(n: usize) -> String {
    if n == 1 { "1 item".into() } else { format!("{n} items") }
}

pub struct Item {
    pub node: u32,
    pub kind: Kind,
    pub path: PathBuf,
    pub size: u64,
    pub picked: bool,
    pub advice: Advice,
    pub why: String,
}

/// What Space recommends for an item.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Advice {
    /// Recommended: nothing is lost and nothing you use soon needs it.
    Safe,
    /// Fine to delete, but look first.
    Review,
    /// You probably want it: in use lately, and slow to bring back.
    Keep,
}

impl Advice {
    pub fn name(self) -> &'static str {
        match self {
            Advice::Safe => "Safe",
            Advice::Review => "Review",
            Advice::Keep => "Keep",
        }
    }
    pub fn color(self) -> Color32 {
        match self {
            Advice::Safe => Color32::from_rgb(79, 195, 161),
            Advice::Review => Color32::from_rgb(240, 190, 90),
            Advice::Keep => Color32::from_rgb(150, 160, 175),
        }
    }
}

/// Days since a project counts as idle.
const IDLE_DAYS: u64 = 30;

/// When the folder or anything directly in it last changed. A build or an
/// install touches the top level, so this is cheap and close enough.
fn last_changed(path: &Path) -> Option<std::time::SystemTime> {
    let mut newest = fs::symlink_metadata(path).and_then(|m| m.modified()).ok()?;
    if let Ok(entries) = fs::read_dir(path) {
        for e in entries.flatten() {
            if let Ok(t) = e.metadata().and_then(|m| m.modified())
                && t > newest
            {
                newest = t;
            }
        }
    }
    Some(newest)
}

fn days_ago(n: u64) -> String {
    match n {
        0 => "today".into(),
        1 => "yesterday".into(),
        n => format!("{n} days ago"),
    }
}

/// The recommendation for one item, with the reason in plain words.
pub fn advise(kind: Kind, path: &Path, now: std::time::SystemTime) -> (Advice, String) {
    let age = last_changed(path)
        .and_then(|t| now.duration_since(t).ok())
        .map(|d| d.as_secs() / 86_400);
    let idle = age.is_some_and(|d| d >= IDLE_DAYS);
    let when = age.map(days_ago).unwrap_or_else(|| "at an unknown time".into());
    match kind {
        Kind::RustBuild | Kind::NodeModules => {
            let (what, again) = if kind == Kind::RustBuild {
                ("Built", "the next build starts from scratch and can take minutes")
            } else {
                ("Installed", "npm install has to download everything again")
            };
            if idle {
                (Advice::Safe, format!("{what} {when}. The project looks idle; {again}."))
            } else {
                (Advice::Keep, format!("{what} {when}. You're likely still working on it; {again}."))
            }
        }
        Kind::TaggedCache if idle => (Advice::Safe, format!("Last used {when}. Its program marked it safe to delete.")),
        Kind::TaggedCache => (Advice::Review, format!("Used {when}. Safe, but its program has to fill it again.")),
        Kind::PyCache => (Advice::Safe, "Python writes it again the next time the code runs.".into()),
        Kind::PipCache => (Advice::Safe, "Only downloads; pip fetches them again when needed.".into()),
        Kind::Thumbnails => (Advice::Safe, "Picture previews; Files makes them again as you browse.".into()),
        Kind::BrowserCache => (
            Advice::Review,
            "Safe for your sign-ins and history, but close the browser first; sites load slower for a while.".into(),
        ),
        Kind::Trash => (Advice::Review, "Files you deleted. Look through the Trash for anything you still need.".into()),
    }
}

/// Folders the user asked to keep, never offered.
fn excluded(path: &Path, home: &Path) -> bool {
    path.starts_with(home.join(".cache/axentra"))
}

/// A folder's device and inode: the same whichever path reaches it, through
/// a symlink, a `..` or a bind mount.
type FileId = (u64, u64);

fn file_id(md: &fs::Metadata) -> FileId {
    (md.dev(), md.ino())
}

/// Why a folder can't be offered or deleted.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Refusal {
    /// It is a protected folder.
    Protected,
    /// It is inside one.
    Inside,
    /// It holds one, so deleting it would delete that too.
    Holds,
    /// It is the home folder.
    Home,
    /// It isn't there any more.
    Gone,
}

impl Refusal {
    fn why(self) -> &'static str {
        match self {
            Refusal::Protected => "protected folder",
            Refusal::Inside => "inside a protected folder",
            Refusal::Holds => "holds a protected folder",
            Refusal::Home => "your home folder",
            Refusal::Gone => "no longer there",
        }
    }
}

/// The folders Cleanup never offers or deletes: `~/.cache/axentra`, where
/// Axentra CloudDrive keeps the only copy of files that haven't uploaded.
/// They are known by identity, not by path, so a scan reached through a
/// symlink, a `..` or a bind mount can't get at them under another name.
struct Protected {
    keep: Vec<FileId>,
    /// Every folder that holds one of them, up to `/`.
    holders: Vec<FileId>,
    home: Option<FileId>,
}

impl Protected {
    fn new(home: &Path) -> Self {
        let mut folders = vec![home.join(".cache/axentra")];
        // Where CloudDrive keeps it when the cache folder is moved.
        if let Some(cache) = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from)
            && cache.is_absolute()
        {
            folders.push(cache.join("axentra"));
        }
        Self {
            home: fs::metadata(home).ok().map(|md| file_id(&md)),
            ..Self::of(&folders)
        }
    }

    /// `folders` and what holds them. One that doesn't exist has nothing to protect.
    fn of(folders: &[PathBuf]) -> Self {
        let mut p = Self { keep: Vec::new(), holders: Vec::new(), home: None };
        for folder in folders {
            // A symlinked folder protects where it points.
            let Ok(real) = fs::canonicalize(folder) else { continue };
            let Ok(md) = fs::metadata(&real) else { continue };
            p.keep.push(file_id(&md));
            for parent in real.ancestors().skip(1) {
                if let Ok(md) = fs::metadata(parent) {
                    p.holders.push(file_id(&md));
                }
            }
        }
        p
    }

    /// Why the folder with this identity can't be deleted, if it can't.
    fn refuses(&self, id: FileId) -> Option<Refusal> {
        if self.keep.contains(&id) {
            Some(Refusal::Protected)
        } else if self.holders.contains(&id) {
            Some(Refusal::Holds)
        } else if self.home == Some(id) {
            Some(Refusal::Home)
        } else {
            None
        }
    }

    /// Whether `path` may be offered and deleted: it isn't, doesn't hold and
    /// isn't inside a protected folder, whatever path reached it.
    fn check(&self, path: &Path) -> Result<(), Refusal> {
        let real = fs::canonicalize(path).map_err(|_| Refusal::Gone)?;
        let md = fs::metadata(&real).map_err(|_| Refusal::Gone)?;
        if let Some(refusal) = self.refuses(file_id(&md)) {
            return Err(refusal);
        }
        // By the identity of each real parent, so a bind mount of a protected
        // folder counts as that folder.
        let inside = real
            .ancestors()
            .skip(1)
            .any(|parent| fs::metadata(parent).is_ok_and(|md| self.keep.contains(&file_id(&md))));
        if inside { Err(Refusal::Inside) } else { Ok(()) }
    }
}

/// Browser cache folders in `~/.cache`. They hold only cached page files;
/// profiles, sign-ins and history live in `~/.config` or `~/.mozilla`.
const BROWSER_CACHES: [&str; 7] = [
    "BraveSoftware",
    "google-chrome",
    "chromium",
    "mozilla",
    "microsoft-edge",
    "vivaldi",
    "opera",
];

fn is_browser_cache(path: &Path, home: &Path) -> bool {
    path.parent() == Some(&home.join(".cache"))
        && path.file_name().is_some_and(|n| BROWSER_CACHES.iter().any(|b| n == OsStr::new(b)))
}

fn has_child(tree: &Tree, i: u32, name: &str) -> bool {
    tree.children(i)
        .any(|c| &*tree.nodes[c as usize].name == OsStr::new(name))
}

/// Walks the scan for rebuildable folders; a match is not searched further.
pub fn find(tree: &Tree, home: &Path) -> Vec<Item> {
    let pip = home.join(".cache/pip");
    let trash = home.join(".local/share/Trash");
    let thumbs = home.join(".cache/thumbnails");
    let now = std::time::SystemTime::now();
    let protected = Protected::new(home);
    let mut out = Vec::new();
    let mut stack: Vec<u32> = tree.children(0).collect();
    while let Some(i) = stack.pop() {
        let n = &tree.nodes[i as usize];
        if !n.is_dir() || n.size == 0 {
            continue;
        }
        let name = &*n.name;
        let path = tree.path(i);
        if excluded(&path, home) {
            continue;
        }
        let kind = if path == pip {
            Some(Kind::PipCache)
        } else if path == trash {
            Some(Kind::Trash)
        } else if path == thumbs {
            Some(Kind::Thumbnails)
        } else if is_browser_cache(&path, home) {
            Some(Kind::BrowserCache)
        } else if has_child(tree, i, "CACHEDIR.TAG") {
            Some(if name == "target" { Kind::RustBuild } else { Kind::TaggedCache })
        } else if name == "node_modules" {
            Some(Kind::NodeModules)
        } else if name == "__pycache__" {
            Some(Kind::PyCache)
        } else {
            None
        };
        match kind {
            Some(kind) => match protected.check(&path) {
                Ok(()) => {
                    let (advice, why) = advise(kind, &path, now);
                    out.push(Item { node: i, kind, path, size: n.size, picked: false, advice, why });
                }
                // Not as a whole, but what else is in it can be.
                Err(Refusal::Holds | Refusal::Home) => stack.extend(tree.children(i)),
                Err(_) => {}
            },
            None => stack.extend(tree.children(i)),
        }
    }
    out.sort_by(|a, b| b.size.cmp(&a.size));
    out
}

/// Re-checks an item on disk right before deleting it.
fn still_matches(path: &Path, kind: Kind, home: &Path, protected: &Protected) -> Result<(), String> {
    if path.components().count() < 3 || path == home || excluded(path, home) {
        return Err("refused: protected location".into());
    }
    protected.check(path).map_err(|r| match r {
        Refusal::Gone => r.why().to_string(),
        _ => format!("refused: {}", r.why()),
    })?;
    let md = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if !md.is_dir() {
        return Err("no longer a folder".into());
    }
    let name = path.file_name().unwrap_or_default();
    let ok = match kind {
        Kind::RustBuild | Kind::TaggedCache => fs::read(path.join("CACHEDIR.TAG"))
            .map(|b| b.starts_with(CACHEDIR_SIGNATURE))
            .unwrap_or(false),
        Kind::NodeModules => name == "node_modules",
        Kind::PyCache => name == "__pycache__",
        Kind::PipCache => path == home.join(".cache/pip"),
        Kind::Trash => path == home.join(".local/share/Trash"),
        Kind::Thumbnails => path == home.join(".cache/thumbnails"),
        Kind::BrowserCache => is_browser_cache(path, home),
    };
    if ok { Ok(()) } else { Err("no longer matches its cleanup rule".into()) }
}

/// Deletes one item. The Trash keeps its folders and loses their contents.
pub fn delete(path: &Path, kind: Kind, home: &Path) -> Result<(), String> {
    let protected = Protected::new(home);
    still_matches(path, kind, home, &protected)?;
    if kind == Kind::Trash {
        for sub in ["files", "info", "expunged"] {
            let Ok(rd) = fs::read_dir(path.join(sub)) else { continue };
            for e in rd.flatten() {
                let p = e.path();
                let r = if e.file_type().is_ok_and(|t| t.is_dir()) {
                    remove_tree(&p, &protected)
                } else {
                    fs::remove_file(&p).map_err(|e| e.to_string())
                };
                r.map_err(|err| format!("{}: {err}", p.display()))?;
            }
        }
        return Ok(());
    }
    remove_tree(path, &protected)
}

/// Like `fs::remove_dir_all`, but it never follows a symlink, never enters
/// another filesystem or a mount, and never enters or removes a protected
/// folder or one that holds one, however it is reached (a bind mount inside
/// the item, say). What it leaves is named in the error.
fn remove_tree(path: &Path, protected: &Protected) -> Result<(), String> {
    let io = |e: Errno| std::io::Error::from(e).to_string();
    let name = path.file_name().ok_or("refused: protected location")?;
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let parent = rustix::fs::openat(rustix::fs::CWD, parent, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty())
        .map_err(io)?;
    let (dir, id) = open_folder(&parent, name).map_err(io)?;
    if let Some(refusal) = protected.refuses(id) {
        return Err(format!("refused: {}", refusal.why()));
    }
    if is_mount_point(&dir) {
        return Err("refused: a mount point".into());
    }
    let mut kept = None;
    if empty_folder(dir, id.0, protected, Path::new(""), &mut kept)? {
        rustix::fs::unlinkat(&parent, name, AtFlags::REMOVEDIR).map_err(io)
    } else {
        Err(kept.unwrap_or_else(|| "not everything in it could be deleted".into()))
    }
}

/// Opens the folder `name` in `dir`, refusing a symlink, with its identity.
fn open_folder(dir: impl AsFd, name: impl rustix::path::Arg) -> Result<(OwnedFd, FileId), Errno> {
    let fd = rustix::fs::openat(dir, name, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())?;
    let file = fs::File::from(fd);
    let id = file.metadata().map_err(|e| Errno::from_io_error(&e).unwrap_or(Errno::IO))?;
    Ok((OwnedFd::from(file), file_id(&id)))
}

/// Whether the open folder is where something is mounted (another
/// filesystem, or a bind mount of a folder from anywhere).
fn is_mount_point(dir: &OwnedFd) -> bool {
    rustix::fs::statx(dir, c"", AtFlags::EMPTY_PATH, StatxFlags::empty()).is_ok_and(|x| {
        x.stx_attributes_mask.contains(StatxAttributes::MOUNT_ROOT) && x.stx_attributes.contains(StatxAttributes::MOUNT_ROOT)
    })
}

/// Deletes everything in `dir` (on device `dev`; `at` is its path inside the
/// item) and says whether it is empty now. A folder that is protected, holds
/// a protected folder or is a mount point stays, with all that's in it, and
/// the first one is noted in `kept`.
fn empty_folder(dir: OwnedFd, dev: u64, protected: &Protected, at: &Path, kept: &mut Option<String>) -> Result<bool, String> {
    let fail = |path: &Path, e: Errno| {
        let e = std::io::Error::from(e);
        if path.as_os_str().is_empty() { e.to_string() } else { format!("{}: {e}", path.display()) }
    };
    // Something else removing an entry first is fine: it's gone either way.
    let gone = |r: Result<(), Errno>| match r {
        Err(Errno::NOENT) => Ok(()),
        r => r,
    };
    let mut entries = Dir::new(dir).map_err(|e| fail(at, e))?;
    let mut emptied = true;
    while let Some(entry) = entries.read() {
        let entry = entry.map_err(|e| fail(at, e))?;
        let name = entry.file_name();
        if name == c"." || name == c".." {
            continue;
        }
        let fd = entries.fd().map_err(|e| fail(at, e))?;
        let child = at.join(OsStr::from_bytes(name.to_bytes()));
        let is_dir = match entry.file_type() {
            FileType::Directory => true,
            FileType::Unknown => rustix::fs::statat(fd, name, AtFlags::SYMLINK_NOFOLLOW)
                .is_ok_and(|st| FileType::from_raw_mode(st.st_mode) == FileType::Directory),
            _ => false,
        };
        if is_dir {
            match open_folder(fd, name) {
                Ok((sub, id)) => {
                    let leave = if id.0 != dev || is_mount_point(&sub) {
                        Some("a mount point")
                    } else {
                        protected.refuses(id).map(Refusal::why)
                    };
                    if let Some(why) = leave {
                        kept.get_or_insert_with(|| format!("kept {}: {why}", child.display()));
                        emptied = false;
                    } else if empty_folder(sub, dev, protected, &child, kept)? {
                        gone(rustix::fs::unlinkat(fd, name, AtFlags::REMOVEDIR)).map_err(|e| fail(&child, e))?;
                    } else {
                        emptied = false;
                    }
                    continue;
                }
                // It became a file or a symlink after it was listed: removed below.
                Err(Errno::NOTDIR | Errno::LOOP) => {}
                Err(Errno::NOENT) => continue,
                Err(e) => return Err(fail(&child, e)),
            }
        }
        gone(rustix::fs::unlinkat(fd, name, AtFlags::empty())).map_err(|e| fail(&child, e))?;
    }
    Ok(emptied)
}

pub struct Deleting {
    pub rx: mpsc::Receiver<(u32, Result<(), String>)>,
    pub total: usize,
    pub done: usize,
    pub freed: u64,
    pub failed: Vec<String>,
}

#[derive(Default)]
pub struct CleanupState {
    pub items: Vec<Item>,
    pub found: bool,
    pub confirm: bool,
    pub deleting: Option<Deleting>,
    /// System items (admin commands), looked at once per scan.
    pub system: Vec<system::SysItem>,
    pub system_rx: Option<mpsc::Receiver<Vec<system::SysItem>>>,
    pub system_probed: bool,
}

const SYS_ROW: f32 = 42.0;

impl App {
    fn ensure_cleanup_list(&mut self) {
        if self.cleanup.found {
            return;
        }
        if let Some(t) = &self.tree {
            self.cleanup.items = find(t, &home_dir());
            self.cleanup.found = true;
        }
    }

    pub(super) fn poll_cleanup(&mut self) {
        let Some(d) = &mut self.cleanup.deleting else { return };
        let mut removed = Vec::new();
        while let Ok((node, result)) = d.rx.try_recv() {
            d.done += 1;
            let item = self.cleanup.items.iter().find(|it| it.node == node);
            match result {
                Ok(()) => {
                    if let Some(it) = item {
                        d.freed += it.size;
                        removed.push((node, it.kind));
                    }
                }
                Err(e) => d.failed.push(format!(
                    "{} — {e}",
                    item.map(|it| display_path(&it.path).into_owned()).unwrap_or_default()
                )),
            }
        }
        if let Some(t) = &mut self.tree {
            for &(node, kind) in &removed {
                if kind == Kind::Trash {
                    let subs: Vec<u32> = t.children(node).collect();
                    for s in subs {
                        let kids: Vec<u32> = t.children(s).collect();
                        for k in kids {
                            t.remove(k);
                        }
                    }
                } else {
                    t.remove(node);
                }
            }
        }
        if !removed.is_empty() {
            self.cleanup.items.retain(|it| !removed.iter().any(|r| r.0 == it.node));
            self.map_dirty = true;
            self.rows_dirty = true;
            self.selected = None;
        }
        let d = self.cleanup.deleting.as_ref().unwrap();
        if d.done >= d.total {
            let d = self.cleanup.deleting.take().unwrap();
            self.toast = Some((format!("Freed {}", human(d.freed)), Instant::now()));
            if !d.failed.is_empty() {
                self.error = Some(format!(
                    "{} not deleted: {}",
                    items(d.failed.len()),
                    d.failed.join("; ")
                ));
            }
        }
    }

    fn start_delete(&mut self) {
        let jobs: Vec<(u32, PathBuf, Kind)> = self
            .cleanup
            .items
            .iter()
            .filter(|it| it.picked)
            .map(|it| (it.node, it.path.clone(), it.kind))
            .collect();
        if jobs.is_empty() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let home = home_dir();
        let total = jobs.len();
        std::thread::spawn(move || {
            for (node, path, kind) in jobs {
                let _ = tx.send((node, delete(&path, kind, &home)));
            }
        });
        self.cleanup.deleting = Some(Deleting { rx, total, done: 0, freed: 0, failed: Vec::new() });
    }

    fn probe_system(&mut self) {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(system::probe());
        });
        self.cleanup.system_rx = Some(rx);
        self.cleanup.system_probed = true;
    }

    /// The System section at the bottom of `r`; returns what is left above it.
    fn system_section(&mut self, ui: &mut Ui, r: Rect) -> Rect {
        if !self.cleanup.system_probed {
            self.probe_system();
        }
        if let Some(rx) = &self.cleanup.system_rx {
            match rx.try_recv() {
                Ok(list) => {
                    self.cleanup.system = list;
                    self.cleanup.system_rx = None;
                }
                Err(mpsc::TryRecvError::Empty) => ui.ctx().request_repaint_after(Duration::from_millis(150)),
                Err(mpsc::TryRecvError::Disconnected) => self.cleanup.system_rx = None,
            }
        }
        let checking = self.cleanup.system_rx.is_some();
        let n = self.cleanup.system.len();
        if n == 0 && !checking {
            return r;
        }
        let h = 40.0 + SYS_ROW * n.max(1) as f32;
        let area = Rect::from_min_max(pos2(r.left(), r.bottom() - h), r.max);
        let p = ui.painter();
        p.hline(area.x_range().shrink(7.0), area.top(), Stroke::new(1.0, LINE));
        let hy = area.top() + 20.0;
        text(ui, pos2(area.left() + 14.0, hy), "System", semibold(13.5), INK);
        let total: u64 = self.cleanup.system.iter().filter_map(|i| i.size).sum();
        let sub = if checking {
            "Checking…".to_string()
        } else {
            format!("{} · needs your password in a terminal · Space only copies the command", human(total))
        };
        text(ui, pos2(area.left() + 76.0, hy), sub, regular(12.0), MUTED);
        let again = Rect::from_min_size(pos2(area.right() - 124.0, hy - 13.0), vec2(110.0, 26.0));
        if button(ui, again, "Check again", Skin::Plain, !checking).clicked() {
            self.probe_system();
        }
        let mut copy = None;
        for (k, it) in self.cleanup.system.iter().enumerate() {
            let row = Rect::from_min_size(pos2(area.left() + 7.0, area.top() + 36.0 + SYS_ROW * k as f32), vec2(area.width() - 14.0, SYS_ROW));
            let resp = ui.interact(row, Id::new(("sys-row", k)), Sense::hover());
            if resp.hovered() {
                ui.painter().rect_filled(row, 4, SURFACE_HOVER);
            }
            let btn = Rect::from_min_size(pos2(row.right() - 130.0, row.center().y - 13.0), vec2(122.0, 26.0));
            let size_x = btn.left() - 14.0;
            let words = Rect::from_min_max(pos2(row.left() + 14.0, row.top()), pos2(size_x - 160.0, row.bottom()));
            label(ui, Rect::from_min_max(words.min, pos2(words.right(), words.top() + 23.0)), it.name, semibold(12.5), INK);
            label(ui, Rect::from_min_max(pos2(words.left(), words.top() + 19.0), pos2(words.right(), words.bottom() - 2.0)), it.note, regular(11.5), MUTED);
            advice_badge(ui, pos2(size_x - 150.0, row.center().y), it.advice);
            let size = it.size.map(human).unwrap_or_else(|| "—".into());
            ui.painter().text(pos2(size_x, row.center().y), Align2::RIGHT_CENTER, size, semibold(12.5), INK);
            if button(ui, btn, "Copy command", Skin::Accent, true).on_hover_text(&it.command).clicked() {
                copy = Some(it.command.clone());
            }
        }
        if let Some(cmd) = copy {
            ui.ctx().copy_text(cmd);
            self.toast = Some(("Command copied. Paste it in a terminal, then Check again".into(), Instant::now()));
        }
        Rect::from_min_max(r.min, pos2(r.right(), area.top() - 2.0))
    }


    pub(super) fn cleanup_view(&mut self, ui: &mut Ui, r: Rect) {
        self.ensure_cleanup_list();
        panel(ui, r);
        let header_y = r.top() + 21.0;
        glyph(ui, Glyph::Broom, pos2(r.left() + 21.0, header_y), ACCENT);
        text(ui, pos2(r.left() + 38.0, header_y), "Cleanup", semibold(15.0), INK);
        let picked: u64 = self.cleanup.items.iter().filter(|i| i.picked).map(|i| i.size).sum();
        let count = self.cleanup.items.iter().filter(|i| i.picked).count();
        let busy = self.cleanup.deleting.is_some();

        // Delete button + progress on the header row.
        let del = Rect::from_min_size(pos2(r.right() - 190.0, r.top() + 8.0), vec2(180.0, 26.0));
        let del_label = if count == 0 { "Delete selected".to_string() } else { format!("Delete {} ({})", count, human(picked)) };
        if button(ui, del, &del_label, Skin::Danger, count > 0 && !busy).clicked() {
            self.cleanup.confirm = true;
        }
        let tally = |a: Advice| self.cleanup.items.iter().filter(|i| i.advice == a).fold((0, 0u64), |t, i| (t.0 + 1, t.1 + i.size));
        let (safe_n, safe_b) = tally(Advice::Safe);
        let (review_n, _) = tally(Advice::Review);
        let (keep_n, _) = tally(Advice::Keep);
        if !self.cleanup.items.is_empty() {
            let mut x = r.left() + 124.0;
            for (a, n, word) in [(Advice::Safe, safe_n, "safe to delete"), (Advice::Review, review_n, "to review"), (Advice::Keep, keep_n, "worth keeping")] {
                if n == 0 {
                    continue;
                }
                ui.painter().circle_filled(pos2(x, header_y), 4.0, a.color());
                let t = format!("{n} {word}");
                let w = ui.painter().layout_no_wrap(t.clone(), regular(12.0), SOFT).size().x;
                text(ui, pos2(x + 9.0, header_y), t, regular(12.0), SOFT);
                x += w + 26.0;
            }
        }
        let rec = Rect::from_min_size(pos2(del.left() - 228.0, del.top()), vec2(220.0, 26.0));
        let rec_label = if safe_n == 0 { "Select recommended".to_string() } else { format!("Select recommended ({})", human(safe_b)) };
        if button(ui, rec, &rec_label, Skin::Accent, safe_n > 0 && !busy)
            .on_hover_text("Selects only the items marked Safe")
            .clicked()
        {
            for i in self.cleanup.items.iter_mut() {
                i.picked = i.advice == Advice::Safe;
            }
        }
        if let Some(d) = &self.cleanup.deleting {
            ui.painter().text(
                pos2(del.left() - 12.0, header_y),
                Align2::RIGHT_CENTER,
                format!("Deleting {}/{} · {} freed", d.done, d.total, human(d.freed)),
                regular(12.0),
                ACCENT,
            );
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }

        // Category chips: totals, and a click selects/clears that category.
        let mut x = r.left() + 14.0;
        let chip_y = r.top() + 44.0;
        for kind in Kind::ALL {
            let (n, bytes) = self
                .cleanup
                .items
                .iter()
                .filter(|i| i.kind == kind)
                .fold((0, 0u64), |a, i| (a.0 + 1, a.1 + i.size));
            if n == 0 {
                continue;
            }
            let all = self.cleanup.items.iter().filter(|i| i.kind == kind).all(|i| i.picked);
            let label = format!("{}  {}  ·  {}", kind.name(), human(bytes), n);
            let w = ui.painter().layout_no_wrap(label.clone(), semibold(12.0), INK).size().x + 34.0;
            if x + w > r.right() - 14.0 {
                break;
            }
            let chip = Rect::from_min_size(pos2(x, chip_y), vec2(w, 28.0));
            let resp = ui.interact(chip, Id::new(("chip", kind as u8)), Sense::click());
            let fill = if all { TINT } else if resp.hovered() { SURFACE_HOVER } else { SURFACE };
            ui.painter().rect(chip, 14, fill, Stroke::new(1.0, if all { ACCENT } else { LINE }), StrokeKind::Inside);
            ui.painter().circle_filled(pos2(chip.left() + 14.0, chip.center().y), 4.0, kind.color());
            text(ui, pos2(chip.left() + 24.0, chip.center().y), &label, semibold(12.0), INK);
            let resp = resp.on_hover_text(kind.note()).on_hover_cursor(egui::CursorIcon::PointingHand);
            if resp.clicked() && !busy {
                for i in self.cleanup.items.iter_mut().filter(|i| i.kind == kind) {
                    i.picked = !all;
                }
            }
            x = chip.right() + 8.0;
        }

        let rest = self.system_section(ui, Rect::from_min_max(pos2(r.left(), chip_y + 38.0), r.max - vec2(0.0, 4.0)));
        let list = Rect::from_min_max(pos2(r.left() + 7.0, rest.top()), pos2(r.right() - 7.0, rest.bottom()));
        let mut ui = child(ui, "cleanup-list", list);
        if self.cleanup.items.is_empty() {
            ui.painter().text(list.center(), Align2::CENTER_CENTER, "Nothing to clean up in this scan.", semibold(15.0), MUTED);
            return;
        }
        ui.spacing_mut().item_spacing.y = 0.0;
        let w = list.width() - 10.0;
        let mut toggle = None;
        let mut open = None;
        egui::ScrollArea::vertical().id_salt("cleanup").auto_shrink([false, false]).show_rows(
            &mut ui,
            ROW,
            self.cleanup.items.len(),
            |ui, range| {
                for idx in range {
                    let it = &self.cleanup.items[idx];
                    let (row, resp) = ui.allocate_exact_size(vec2(w, ROW), Sense::click());
                    let p = ui.painter();
                    if it.picked {
                        p.rect_filled(row, 4, TINT);
                    } else if resp.hovered() {
                        p.rect_filled(row, 4, SURFACE_HOVER);
                    }
                    let cy = row.center().y;
                    let bx = Rect::from_center_size(pos2(row.left() + 16.0, cy), vec2(14.0, 14.0));
                    p.rect(bx, 3, if it.picked { ACCENT } else { SURFACE }, Stroke::new(1.2, if it.picked { ACCENT } else { DIM }), StrokeKind::Inside);
                    if it.picked {
                        p.line(vec![bx.left_center() + vec2(3.0, 0.0), bx.center_bottom() + vec2(-1.0, -3.5), bx.right_top() + vec2(-3.0, 3.5)], Stroke::new(1.8, CANVAS));
                    }
                    p.circle_filled(pos2(row.left() + 38.0, cy), 4.0, it.kind.color());
                    label(ui, Rect::from_min_size(pos2(row.left() + 50.0, row.top()), vec2(140.0, ROW)), it.kind.name(), regular(12.5), SOFT);
                    let path_r = Rect::from_min_max(pos2(row.left() + 196.0, row.top()), pos2(row.right() - 186.0, row.bottom()));
                    advice_badge(ui, pos2(row.right() - 176.0, cy), it.advice);
                    label(ui, path_r, &display_path(&it.path), regular(12.5), INK);
                    ui.painter().text(pos2(row.right() - 10.0, cy), Align2::RIGHT_CENTER, human(it.size), semibold(12.5), INK);
                    let resp = resp.on_hover_text(format!("{}\n{}: {}\nDouble-click to open the folder", display_path(&it.path), it.advice.name(), it.why));
                    if resp.double_clicked() {
                        open = Some(it.path.clone());
                    } else if resp.clicked() {
                        toggle = Some(idx);
                    }
                }
            },
        );
        if let Some(i) = toggle
            && !busy
        {
            self.cleanup.items[i].picked ^= true;
        }
        if let Some(p) = open {
            let _ = std::process::Command::new("xdg-open").arg(p).spawn();
        }
    }

    pub(super) fn cleanup_confirm(&mut self, ui: &mut Ui) {
        if !self.cleanup.confirm {
            return;
        }
        let picked: Vec<&Item> = self.cleanup.items.iter().filter(|i| i.picked).collect();
        let bytes: u64 = picked.iter().map(|i| i.size).sum();
        let mut go = false;
        let dialog = egui::Modal::new(Id::new("cleanup-confirm"))
            .frame(Frame::new().fill(SURFACE).stroke(Stroke::new(1.0, LINE)).corner_radius(10).inner_margin(20))
            .show(ui.ctx(), |ui| {
                ui.set_width(440.0);
                ui.label(RichText::new(format!("Permanently delete {}?", items(picked.len()))).font(semibold(20.0)).color(INK));
                ui.add_space(8.0);
                ui.label(RichText::new(format!("Frees about {}. This skips the Trash and can't be undone.", human(bytes))).color(INK));
                ui.add_space(8.0);
                egui::ScrollArea::vertical().max_height(150.0).show(ui, |ui| {
                    for it in &picked {
                        ui.label(RichText::new(format!("{}  ·  {}", display_path(&it.path), human(it.size))).font(regular(12.0)).color(SOFT));
                    }
                });
                ui.add_space(8.0);
                let keep = picked.iter().filter(|i| i.advice == Advice::Keep).count();
                let review = picked.iter().filter(|i| i.advice == Advice::Review).count();
                if keep + review > 0 {
                    let mut parts = Vec::new();
                    if keep > 0 {
                        parts.push(format!("{keep} marked Keep (in use lately)"));
                    }
                    if review > 0 {
                        parts.push(format!("{review} marked Review"));
                    }
                    ui.label(RichText::new(format!("Includes {}. Hover an item in the list to see why.", parts.join(" and "))).color(Advice::Review.color()));
                    ui.add_space(4.0);
                }
                ui.label(RichText::new("Each item is checked again just before it is deleted.").color(MUTED));
                ui.add_space(16.0);
                let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 31.0), Sense::hover());
                let yes = row.with_min_x(row.right() - 150.0);
                let cancel = Rect::from_min_size(pos2(yes.left() - 78.0, row.top()), vec2(70.0, row.height()));
                if button(ui, cancel, "Cancel", Skin::Plain, true).clicked() {
                    ui.close();
                }
                go = button(ui, yes, "Delete permanently", Skin::Danger, true).clicked();
            });
        if go {
            self.cleanup.confirm = false;
            self.start_delete();
        } else if dialog.should_close() {
            self.cleanup.confirm = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_and_deletes_only_matching_folders() {
        let base = std::env::temp_dir().join(format!("axspace-clean-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let home = base.join("home");
        let proj = home.join("proj");
        fs::create_dir_all(proj.join("target/release")).unwrap();
        fs::write(proj.join("target/CACHEDIR.TAG"), [CACHEDIR_SIGNATURE, b"\n"].concat()).unwrap();
        fs::write(proj.join("target/release/app"), vec![1u8; 50_000]).unwrap();
        fs::create_dir_all(proj.join("src/__pycache__")).unwrap();
        fs::write(proj.join("src/__pycache__/m.pyc"), vec![1u8; 9000]).unwrap();
        fs::write(proj.join("src/main.rs"), b"fn main(){}").unwrap();
        fs::create_dir_all(home.join(".cache/axentra/onedrive")).unwrap();
        fs::write(home.join(".cache/axentra/onedrive/CACHEDIR.TAG"), CACHEDIR_SIGNATURE).unwrap();
        fs::write(home.join(".cache/axentra/onedrive/f"), vec![1u8; 9000]).unwrap();
        // A "target" folder without the tag is someone's data, not a build folder.
        fs::create_dir_all(home.join("notes/target")).unwrap();
        fs::write(home.join("notes/target/plan.txt"), vec![1u8; 9000]).unwrap();

        let tree = scan::scan(&home, &Progress::default()).unwrap();
        let items = find(&tree, &home);
        let kinds: Vec<_> = items.iter().map(|i| (i.kind, i.path.clone())).collect();
        assert_eq!(items.len(), 2, "{kinds:?}");
        assert!(kinds.contains(&(Kind::RustBuild, proj.join("target"))));
        assert!(kinds.contains(&(Kind::PyCache, proj.join("src/__pycache__"))));

        // A tag removed after the scan blocks the delete.
        fs::remove_file(proj.join("target/CACHEDIR.TAG")).unwrap();
        assert!(delete(&proj.join("target"), Kind::RustBuild, &home).is_err());
        assert!(proj.join("target/release/app").exists());
        delete(&proj.join("src/__pycache__"), Kind::PyCache, &home).unwrap();
        assert!(!proj.join("src/__pycache__").exists() && proj.join("src/main.rs").exists());
        fs::remove_dir_all(&base).unwrap();
    }

    /// A home whose `~/.cache/axentra` holds CloudDrive's tagged cache (the
    /// only copy of files that haven't uploaded), next to another tagged cache.
    fn protected_home(name: &str) -> (PathBuf, PathBuf) {
        let base = std::env::temp_dir().join(format!("axspace-protect-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let home = base.join("home");
        for dir in [".cache/axentra/onedrive", ".cache/other"] {
            fs::create_dir_all(home.join(dir)).unwrap();
            fs::write(home.join(dir).join("CACHEDIR.TAG"), CACHEDIR_SIGNATURE).unwrap();
        }
        fs::write(home.join(".cache/axentra/onedrive/pending-upload"), vec![1u8; 9000]).unwrap();
        fs::write(home.join(".cache/other/blob"), vec![1u8; 9000]).unwrap();
        (base, home)
    }

    fn unsynced_file_is_there(home: &Path) -> bool {
        home.join(".cache/axentra/onedrive/pending-upload").exists()
    }

    // From the 2026-11-29 audit (audit_exclusion_is_lexical): a scan of
    // `home/../home` offered CloudDrive's cache, and deleting it went through.
    #[test]
    fn the_protected_cache_is_safe_from_a_scan_by_another_path() {
        let (base, home) = protected_home("roots");
        std::os::unix::fs::symlink(&home, base.join("link")).unwrap();
        for root in [base.join("home/../home"), base.join("link"), base.join("link/./")] {
            let tree = scan::scan(&root, &Progress::default()).unwrap();
            let paths: Vec<_> = find(&tree, &home).into_iter().map(|i| i.path).collect();
            assert!(paths.contains(&root.join(".cache/other")), "{root:?}: {paths:?}");
            assert!(!paths.iter().any(|p| p.ends_with("axentra/onedrive")), "{root:?}: {paths:?}");
            for p in [root.join(".cache/axentra/onedrive"), root.join(".cache/axentra")] {
                let e = delete(&p, Kind::TaggedCache, &home).unwrap_err();
                assert!(e.starts_with("refused"), "{p:?}: {e}");
            }
            assert!(unsynced_file_is_there(&home));
        }
        fs::remove_dir_all(&base).unwrap();
    }

    // From the 2026-11-29 audit (audit_tagged_ancestor_swallows_exclusion): a
    // tag on `~/.cache` offered all of it, CloudDrive's cache included.
    #[test]
    fn a_tagged_folder_holding_the_protected_cache_is_not_offered() {
        let (base, home) = protected_home("holder");
        fs::write(home.join(".cache/CACHEDIR.TAG"), CACHEDIR_SIGNATURE).unwrap();
        fs::create_dir_all(home.join(".cache/pip/http")).unwrap();
        fs::write(home.join(".cache/pip/http/wheel"), vec![1u8; 9000]).unwrap();
        std::os::unix::fs::symlink(&home, base.join("link")).unwrap();
        for root in [home.clone(), base.join("link")] {
            let tree = scan::scan(&root, &Progress::default()).unwrap();
            let items: Vec<_> = find(&tree, &home).into_iter().map(|i| (i.kind, i.path)).collect();
            // Not `~/.cache` as a whole, but what else is in it.
            assert!(!items.iter().any(|(_, p)| p == &root.join(".cache")), "{items:?}");
            assert!(items.contains(&(Kind::TaggedCache, root.join(".cache/other"))), "{items:?}");
            assert!(!items.iter().any(|(_, p)| p.starts_with(root.join(".cache/axentra"))), "{items:?}");
            let e = delete(&root.join(".cache"), Kind::TaggedCache, &home).unwrap_err();
            assert_eq!(e, "refused: holds a protected folder");
            assert!(unsynced_file_is_there(&home));
        }
        let tree = scan::scan(&home, &Progress::default()).unwrap();
        let items: Vec<_> = find(&tree, &home).into_iter().map(|i| (i.kind, i.path)).collect();
        assert!(items.contains(&(Kind::PipCache, home.join(".cache/pip"))), "{items:?}");
        delete(&home.join(".cache/other"), Kind::TaggedCache, &home).unwrap();
        assert!(!home.join(".cache/other").exists() && unsynced_file_is_there(&home));
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn deleting_follows_no_symlink_and_keeps_a_protected_folder_found_inside() {
        let (base, home) = protected_home("walk");
        let target = home.join("proj/target");
        fs::create_dir_all(target.join("debug/deep")).unwrap();
        fs::write(target.join("CACHEDIR.TAG"), CACHEDIR_SIGNATURE).unwrap();
        fs::write(target.join("debug/deep/a.o"), vec![1u8; 100]).unwrap();
        fs::write(home.join("notes.txt"), b"mine").unwrap();
        std::os::unix::fs::symlink(home.join(".cache/axentra"), target.join("debug/cache")).unwrap();
        std::os::unix::fs::symlink(home.join("notes.txt"), target.join("notes")).unwrap();
        delete(&target, Kind::RustBuild, &home).unwrap();
        assert!(!target.exists());
        assert!(unsynced_file_is_there(&home) && home.join("notes.txt").exists());

        // A protected folder met inside an item, as through a bind mount there,
        // stays with what's in it; everything else goes.
        let target = home.join("proj2/target");
        fs::create_dir_all(target.join("mnt/inner")).unwrap();
        fs::create_dir_all(target.join("sub")).unwrap();
        for f in ["mnt/inner/f", "sub/g", "h"] {
            fs::write(target.join(f), b"x").unwrap();
        }
        // Through a mount, the folders that hold it aren't on this path.
        let guard = Protected { holders: Vec::new(), ..Protected::of(&[target.join("mnt")]) };
        assert_eq!(remove_tree(&target, &guard).unwrap_err(), "kept mnt: protected folder");
        assert!(target.join("mnt/inner/f").exists());
        assert!(!target.join("sub").exists() && !target.join("h").exists());
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn the_trash_is_emptied_in_place() {
        let (base, home) = protected_home("trash");
        let trash = home.join(".local/share/Trash");
        fs::create_dir_all(trash.join("files/old/deep")).unwrap();
        fs::write(trash.join("files/old/deep/x"), vec![1u8; 9000]).unwrap();
        fs::write(trash.join("files/loose.txt"), b"x").unwrap();
        fs::create_dir_all(trash.join("info")).unwrap();
        fs::write(trash.join("info/old.trashinfo"), b"[Trash Info]").unwrap();
        let tree = scan::scan(&home, &Progress::default()).unwrap();
        assert!(find(&tree, &home).iter().any(|i| i.kind == Kind::Trash && i.path == trash));
        delete(&trash, Kind::Trash, &home).unwrap();
        assert_eq!(fs::read_dir(trash.join("files")).unwrap().count(), 0);
        assert_eq!(fs::read_dir(trash.join("info")).unwrap().count(), 0);
        assert!(unsynced_file_is_there(&home));
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn offers_thumbnails_and_browser_caches_but_not_browser_profiles() {
        let base = std::env::temp_dir().join(format!("axspace-browser-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let home = base.join("home");
        for f in [".cache/thumbnails/large/a.png", ".cache/BraveSoftware/Brave-Browser/Default/Cache/x",
                  ".cache/mozilla/firefox/p.default/cache2/y", ".config/BraveSoftware/Brave-Browser/Default/Cookies",
                  ".cache/somethingelse/mozilla/z"] {
            fs::create_dir_all(home.join(f).parent().unwrap()).unwrap();
            fs::write(home.join(f), vec![1u8; 9000]).unwrap();
        }
        let tree = scan::scan(&home, &Progress::default()).unwrap();
        let mut got: Vec<_> = find(&tree, &home).into_iter().map(|i| (i.kind, i.path)).collect();
        got.sort_by(|a, b| a.1.cmp(&b.1));
        assert_eq!(got, vec![
            (Kind::BrowserCache, home.join(".cache/BraveSoftware")),
            (Kind::BrowserCache, home.join(".cache/mozilla")),
            (Kind::Thumbnails, home.join(".cache/thumbnails")),
        ]);
        delete(&home.join(".cache/BraveSoftware"), Kind::BrowserCache, &home).unwrap();
        delete(&home.join(".cache/thumbnails"), Kind::Thumbnails, &home).unwrap();
        assert!(!home.join(".cache/BraveSoftware").exists() && !home.join(".cache/thumbnails").exists());
        assert!(home.join(".config/BraveSoftware/Brave-Browser/Default/Cookies").exists());
        // The rule is checked again: a browser name somewhere else is refused.
        assert!(delete(&home.join(".cache/somethingelse/mozilla"), Kind::BrowserCache, &home).is_err());
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn recommends_by_kind_and_how_recently_a_project_was_built() {
        let base = std::env::temp_dir().join(format!("axspace-advice-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let (old, fresh) = (base.join("old/target"), base.join("fresh/target"));
        for t in [&old, &fresh] {
            fs::create_dir_all(t.join("release")).unwrap();
        }
        let day = std::time::Duration::from_secs(86_400);
        let now = std::time::SystemTime::now();
        // As if the old project was last built 90 days ago.
        for p in [old.join("release"), old.clone()] {
            fs::File::open(&p).unwrap().set_modified(now - day * 90).unwrap();
        }
        let (a, why) = advise(Kind::RustBuild, &old, now);
        assert_eq!(a, Advice::Safe, "{why}");
        assert!(why.starts_with("Built 90 days ago"), "{why}");
        assert_eq!(advise(Kind::RustBuild, &fresh, now).0, Advice::Keep);
        assert_eq!(advise(Kind::NodeModules, &fresh, now).0, Advice::Keep);
        assert_eq!(advise(Kind::TaggedCache, &old, now).0, Advice::Safe);
        assert_eq!(advise(Kind::TaggedCache, &fresh, now).0, Advice::Review);
        assert_eq!(advise(Kind::Trash, &fresh, now).0, Advice::Review);
        assert_eq!(advise(Kind::BrowserCache, &old, now).0, Advice::Review);
        assert_eq!(advise(Kind::PyCache, &fresh, now).0, Advice::Safe);
        fs::remove_dir_all(&base).unwrap();
    }
}
