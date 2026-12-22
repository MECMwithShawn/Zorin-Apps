//! Per-user folders, following the Axentra suite (research/GAPS.md §2.6):
//!
//! | Purpose  | Path |
//! |----------|------|
//! | Settings | `$XDG_CONFIG_HOME/axentra/word/` (`settings.json`, `custom.dic`) |
//! | Data     | `$XDG_DATA_HOME/axentra/word/` (`recent.json`, `autorecover/`, `templates/`) |
//! | Cache    | `$XDG_CACHE_HOME/axentra/word/` |
//! | Runtime  | `$XDG_RUNTIME_DIR/axentra-word/`, mode 0700, owner-checked |
//!
//! XDG variables are honoured only when they hold absolute paths (Command's `xdg()`).
//! `AXENTRA_WORD_HOME=<dir>` replaces all four with `<dir>/{config,data,cache,run}` so tests
//! and profiles never touch the real home directory. One exception: when `<dir>/run` is too
//! long for a Unix socket address (`sun_path`, 108 bytes), the runtime folder becomes
//! `$XDG_RUNTIME_DIR/axentra-word-<hash of dir>/`, still private to that profile, so the
//! "already open in another window" check keeps working from deep test folders.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};

use crate::identity;

/// The resolved per-user folders. Nothing is created until one of the `ensure_*`
/// functions is called.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Paths {
    /// Settings and the custom dictionary.
    pub config_dir: PathBuf,
    /// Recent files, AutoRecover snapshots and user templates.
    pub data_dir: PathBuf,
    /// Font index and thumbnails.
    pub cache_dir: PathBuf,
    /// Sockets and temporary print files; private to the user.
    pub runtime_dir: PathBuf,
    /// The user's home folder (used for display and the Documents fallback).
    pub home_dir: PathBuf,
}

impl Paths {
    /// Resolve from the process environment.
    pub fn from_env() -> Self {
        Self::resolve(|name| std::env::var_os(name))
    }

    /// Resolve with an injectable environment lookup (used by tests).
    pub fn resolve(env: impl Fn(&str) -> Option<OsString>) -> Self {
        let home_dir = env("HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(passwd_home)
            .unwrap_or_else(|| std::env::temp_dir().join(format!("axentra-{}", euid())));

        let runtime_base = env("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .unwrap_or_else(temp_runtime_base);

        if let Some(root) = env(identity::HOME_ENV)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
        {
            let root = if root.is_absolute() {
                root
            } else {
                std::env::current_dir()
                    .map(|cwd| cwd.join(&root))
                    .unwrap_or(root)
            };
            let mut runtime_dir = root.join("run");
            if !socket_dir_fits(&runtime_dir) {
                // `<root>/run/<pid>.sock` would not fit in `sun_path`; use a short folder
                // that is still unique to this profile, so windows of one profile find
                // each other and different profiles stay apart.
                runtime_dir = runtime_base.join(format!(
                    "{}-{:016x}",
                    identity::APP_ID,
                    fnv1a(root.as_os_str().as_encoded_bytes())
                ));
            }
            return Self {
                config_dir: root.join("config"),
                data_dir: root.join("data"),
                cache_dir: root.join("cache"),
                runtime_dir,
                home_dir,
            };
        }

        let xdg = |name: &str, fallback: &str| {
            env(name)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| home_dir.join(fallback))
        };
        let app = |base: PathBuf| {
            base.join(identity::XDG_SUITE_DIR)
                .join(identity::XDG_APP_DIR)
        };
        Self {
            config_dir: app(xdg("XDG_CONFIG_HOME", ".config")),
            data_dir: app(xdg("XDG_DATA_HOME", ".local/share")),
            cache_dir: app(xdg("XDG_CACHE_HOME", ".cache")),
            runtime_dir: runtime_base.join(identity::APP_ID),
            home_dir,
        }
    }

    /// `settings.json`.
    pub fn settings_file(&self) -> PathBuf {
        self.config_dir.join("settings.json")
    }

    /// The custom dictionary (one UTF-8 word per line), Word's CUSTOM.DIC.
    pub fn custom_dictionary(&self) -> PathBuf {
        self.config_dir.join("custom.dic")
    }

    /// `recent.json` (Backstage Recent list, at most 50 entries).
    pub fn recent_file(&self) -> PathBuf {
        self.data_dir.join("recent.json")
    }

    /// AutoRecover snapshots (`<uuid>.docx` + `<uuid>.json`).
    pub fn autorecover_dir(&self) -> PathBuf {
        self.data_dir.join("autorecover")
    }

    /// User templates.
    pub fn templates_dir(&self) -> PathBuf {
        self.data_dir.join("templates")
    }

    /// The user's documents folder: `XDG_DOCUMENTS_DIR` from `user-dirs.dirs`, else
    /// `~/Documents` when it exists, else the home folder.
    pub fn documents_dir(&self) -> PathBuf {
        let user_dirs = self.home_dir.join(".config/user-dirs.dirs");
        if let Ok(text) = fs::read_to_string(&user_dirs)
            && let Some(dir) = parse_user_dir(&text, "XDG_DOCUMENTS_DIR", &self.home_dir)
            && dir.is_dir()
        {
            return dir;
        }
        let documents = self.home_dir.join("Documents");
        if documents.is_dir() {
            documents
        } else {
            self.home_dir.clone()
        }
    }

    /// Create the config, data and cache folders (mode 0700) if they are missing.
    pub fn ensure_user_dirs(&self) -> io::Result<()> {
        for dir in [&self.config_dir, &self.data_dir, &self.cache_dir] {
            ensure_dir(dir)?;
        }
        Ok(())
    }

    /// Create (if needed) and verify the private runtime folder.
    ///
    /// Without `$XDG_RUNTIME_DIR` the folder lives under the shared temporary directory
    /// (`/tmp/axentra-<uid>/`). Anyone can pre-create a name there, so that parent is
    /// always checked as strictly as the folder itself (Command's `private_dir` rule).
    pub fn ensure_runtime_dir(&self) -> io::Result<&Path> {
        if let Some(parent) = self.runtime_dir.parent()
            && (!parent.exists() || parent == temp_runtime_base())
        {
            private_dir(parent)?;
        }
        private_dir(&self.runtime_dir)?;
        Ok(&self.runtime_dir)
    }
}

/// The runtime base used when `$XDG_RUNTIME_DIR` is unset: `/tmp/axentra-<uid>`.
fn temp_runtime_base() -> PathBuf {
    std::env::temp_dir().join(format!("axentra-{}", euid()))
}

/// Longest socket path Linux accepts (`sun_path` is 108 bytes including the NUL).
pub const MAX_SOCKET_PATH: usize = 107;

/// Whether `<dir>/<pid>.sock` fits in a Unix socket address for any pid (Linux pids have
/// at most 7 digits).
pub fn socket_dir_fits(dir: &Path) -> bool {
    dir.as_os_str().len() + "/4194304.sock".len() <= MAX_SOCKET_PATH
}

/// FNV-1a, 64 bit: a stable, dependency-free hash for folder names.
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Create `dir` and its parents with mode 0700 (existing folders are left alone).
pub fn ensure_dir(dir: &Path) -> io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

/// Create a private folder and check it is safe to put sockets in: a real directory
/// (not a symlink), owned by us, with no group or other permission bits. This is
/// Command's `private_dir` rule.
pub fn private_dir(path: &Path) -> io::Result<()> {
    match fs::DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir()
        || meta.file_type().is_symlink()
        || meta.uid() != euid()
        || meta.mode() & 0o077 != 0
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("unsafe runtime directory {}", path.display()),
        ));
    }
    Ok(())
}

/// Parse one entry of `~/.config/user-dirs.dirs` (`XDG_DOCUMENTS_DIR="$HOME/Documents"`).
pub fn parse_user_dir(text: &str, key: &str, home: &Path) -> Option<PathBuf> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.starts_with('#'))
        .find_map(|line| {
            let value = line
                .strip_prefix(key)?
                .trim_start()
                .strip_prefix('=')?
                .trim();
            let value = value
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
                .unwrap_or(value);
            let path = if let Some(rest) = value.strip_prefix("$HOME") {
                home.join(rest.trim_start_matches('/'))
            } else {
                PathBuf::from(value)
            };
            path.is_absolute().then_some(path)
        })
}

/// The effective user id.
pub fn euid() -> u32 {
    // SAFETY: geteuid has no preconditions and cannot fail.
    unsafe { libc::geteuid() }
}

/// The home folder from the password database, for sessions without `$HOME`.
fn passwd_home() -> Option<PathBuf> {
    let mut buf = vec![0u8; 4096];
    let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
    let mut result: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: the buffers are valid for the given length and outlive the call; on
    // success `result` points at `pwd`, whose string fields point into `buf`.
    let rc = unsafe {
        libc::getpwuid_r(
            euid(),
            &mut pwd,
            buf.as_mut_ptr().cast(),
            buf.len(),
            &mut result,
        )
    };
    if rc != 0 || result.is_null() || pwd.pw_dir.is_null() {
        return None;
    }
    // SAFETY: pw_dir is a NUL-terminated string inside `buf`.
    let dir = unsafe { std::ffi::CStr::from_ptr(pwd.pw_dir) };
    use std::os::unix::ffi::OsStrExt;
    let path = PathBuf::from(std::ffi::OsStr::from_bytes(dir.to_bytes()));
    path.is_absolute().then_some(path)
}

/// Write `bytes` to `path` atomically: a temporary file in the same folder, `fsync`, then
/// `rename` over the target. A crash leaves either the old or the new file, never half.
/// The file is private (0600): use this for settings and other per-user state.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_atomic_mode(path, bytes, FileMode::Private)
}

/// [`write_atomic`] for a user's document: a replaced file keeps its permission bits, a new
/// one gets 0666 minus the umask (what other editors create), not 0600. A symbolic link
/// is saved through: the file it points to is replaced and the link stays a link (as
/// LibreOffice and gedit save), instead of the link being replaced by a regular file.
/// A file with other hard links is written in place (see [`write_in_place`]), so every
/// name keeps showing the same, new content. The document's folder is never created: a
/// folder that was moved or renamed while the document was open makes the save fail
/// (ENOENT), as in Word, instead of silently recreating the old folder.
pub fn write_document_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let path = resolve_symlinks(path);
    let mode = match fs::metadata(&path) {
        Ok(m) if m.is_file() && m.nlink() > 1 => return write_in_place(&path, bytes),
        Ok(m) if m.is_file() => FileMode::Exact(m.permissions().mode() & 0o7777),
        _ => FileMode::Umask,
    };
    write_atomic_in(&path, bytes, mode, false)
}

/// Start of the name of the hidden temporary file an atomic save writes beside the
/// document (`.axentra-word-<pid>-<n>.tmp`). The names have a fixed length, as GLib's
/// `.goutputstream-XXXXXX`, so a document whose own name is near the 255-byte limit
/// (NAME_MAX) can still be saved.
const TEMP_PREFIX: &str = ".axentra-word-";

/// Start of the name of the hidden copy [`write_in_place`] keeps of the content it is
/// writing: `.axentra-word-saving-<inode>-<pid>-<n>[.<ext>]`, with its record (what the
/// file held when the save began, and which process wrote it) in the same name ending
/// in `.info`. Named by the file's inode, so every hard-linked name in the folder finds
/// it; of a fixed length (see [`TEMP_PREFIX`]).
const SAVING_PREFIX: &str = ".axentra-word-saving-";

/// The copies earlier versions kept: `.<name>.saving-<pid>-<n>`, without a record.
const LEGACY_SAVING_TAG: &str = ".saving-";

/// What an in-place save records beside its copy ([`SAVING_PREFIX`]): the file it was
/// writing, what the file held when the save began (so a copy is only offered over a file
/// that has not changed since), and the process that wrote it (so a pid that a later
/// process reuses, after a reboot or a power cut, is not taken for it).
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SavingInfo {
    /// The document's file name, as it was saved under.
    pub name: String,
    pub dev: u64,
    pub ino: u64,
    /// The file's birth time (ns after the epoch), when the file system records it: an
    /// inode reused by another file has another birth time.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub btime_ns: Option<u64>,
    /// Length and FNV-1a hash of the content the file had when the save began; `None`
    /// when unknown (a copy kept by an older version).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_len: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_hash: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_mtime_ns: Option<u64>,
    pub pid: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub boot_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pid_start: Option<u64>,
}

impl SavingInfo {
    /// The record for a save of `path` (whose metadata is `meta` and content `old`) by
    /// this process.
    fn new(path: &Path, meta: &fs::Metadata, old: Option<&[u8]>) -> Self {
        let stamp = crate::engine::files::ProcessStamp::of(std::process::id());
        Self {
            name: path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            dev: meta.dev(),
            ino: meta.ino(),
            btime_ns: meta.created().ok().and_then(time_ns),
            base_len: old.map(|o| o.len() as u64),
            base_hash: old.map(content_hash),
            base_mtime_ns: meta.modified().ok().and_then(time_ns),
            pid: std::process::id(),
            boot_id: stamp.boot_id,
            pid_start: stamp.pid_start,
        }
    }

    fn stamp(&self) -> crate::engine::files::ProcessStamp {
        crate::engine::files::ProcessStamp {
            boot_id: self.boot_id.clone(),
            pid_start: self.pid_start,
        }
    }
}

fn time_ns(t: std::time::SystemTime) -> Option<u64> {
    t.duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| u64::try_from(d.as_nanos()).ok())
}

/// The hash [`SavingInfo`] records of a file's content.
fn content_hash(bytes: &[u8]) -> String {
    format!("{:016x}", fnv1a(bytes))
}

/// Overwrite `path` in place: what GLib's file replace (gedit, Nautilus) does for a file
/// with more than one hard link, where a rename would give this name a new file and leave
/// the other names on the old content. The new content is first written to a hidden
/// copy beside the file ([`SAVING_PREFIX`], fsynced, and renamed to that name only once
/// complete) with a record of what the file holds now, then the file is overwritten and
/// the copy removed. A crash or power cut while the file is being overwritten leaves the
/// copy, and opening the document again offers it ([`interrupted_save`]): never only half
/// a document. If the write fails, the old content is put back.
pub fn write_in_place(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::{Seek as _, SeekFrom, Write as _};
    use std::os::unix::fs::OpenOptionsExt;
    let old = fs::read(path)?;
    let journal = match create_saving_copy(path, bytes, Some(&old)) {
        Ok(j) => Some(j),
        // A folder this user may not create files in: the file itself is still
        // writable, so it is written without the safety copy (as GLib does).
        Err(e)
            if matches!(
                e.raw_os_error(),
                Some(libc::EACCES | libc::EPERM | libc::EROFS)
            ) =>
        {
            None
        }
        Err(e) => return Err(e),
    };
    let mut file = match fs::OpenOptions::new()
        .write(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)
    {
        Ok(f) => f,
        Err(e) => {
            if let Some(j) = &journal {
                remove_interrupted_save(j);
            }
            return Err(e);
        }
    };
    let mut put = |data: &[u8]| -> io::Result<()> {
        file.seek(SeekFrom::Start(0))?;
        file.write_all(data)?;
        file.set_len(data.len() as u64)?;
        file.sync_all()
    };
    match put(bytes) {
        Ok(()) => {
            if let Some(j) = &journal {
                remove_interrupted_save(j);
            }
            Ok(())
        }
        Err(e) => {
            let restored = put(&old).is_ok();
            match journal {
                Some(j) if restored => {
                    remove_interrupted_save(&j);
                    Err(e)
                }
                Some(j) => Err(io::Error::new(
                    e.kind(),
                    format!(
                        "{e}. The file may be damaged; the version being saved is kept in {}.",
                        j.display()
                    ),
                )),
                None => Err(e),
            }
        }
    }
}

/// Write the copy [`write_in_place`] keeps while it overwrites `path` (holding `old`
/// now), and its record. Returns the copy.
fn create_saving_copy(path: &Path, bytes: &[u8], old: Option<&[u8]>) -> io::Result<PathBuf> {
    let meta = fs::metadata(path)?;
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let id = format!(
        "{SAVING_PREFIX}{:x}-{}-{seq}",
        meta.ino(),
        std::process::id()
    );
    let dir = folder_of(path);
    let journal = dir.join(format!("{id}{}", copy_extension(path)));
    let info = dir.join(format!("{id}.info"));
    let record =
        serde_json::to_vec(&SavingInfo::new(path, &meta, old)).map_err(io::Error::other)?;
    write_atomic_in(&info, &record, FileMode::Private, false)?;
    let tmp = match create_temp_beside(path, bytes, FileMode::Private, false) {
        Ok(t) => t,
        Err(e) => {
            let _ = fs::remove_file(&info);
            return Err(e);
        }
    };
    if let Err(e) = fs::rename(&tmp, &journal) {
        let _ = fs::remove_file(&tmp);
        let _ = fs::remove_file(&info);
        return Err(e);
    }
    if let Ok(d) = fs::File::open(dir) {
        let _ = d.sync_all();
    }
    index_copy(&journal, meta.dev(), meta.ino());
    Ok(journal)
}

/// The per-user list of in-place save copies ([`write_in_place`]), one small record per
/// copy naming it and the file (device and inode) it is a save of. A copy lives beside
/// the name the file was saved under; this list is how the file's other names, hard
/// links in other folders, find it too.
fn copy_index_dir() -> PathBuf {
    #[cfg(test)]
    {
        static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
        DIR.get_or_init(|| crate::test_support::temp_dir("in-place-save-index"))
            .clone()
    }
    #[cfg(not(test))]
    {
        Paths::from_env().data_dir.join("in-place-saves")
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct CopyIndexEntry {
    copy: PathBuf,
    dev: u64,
    ino: u64,
}

fn copy_index_entry(copy: &Path) -> PathBuf {
    copy_index_dir().join(format!(
        "{:016x}.json",
        fnv1a(copy.as_os_str().as_encoded_bytes())
    ))
}

/// Record `copy` (a save of the file `dev`/`ino`) in the per-user list. Best effort: a
/// copy that is not listed is still found from its own folder.
fn index_copy(copy: &Path, dev: u64, ino: u64) {
    let entry = CopyIndexEntry {
        copy: copy.to_path_buf(),
        dev,
        ino,
    };
    let r = ensure_dir(&copy_index_dir()).and_then(|()| {
        let json = serde_json::to_vec(&entry).map_err(io::Error::other)?;
        write_atomic(&copy_index_entry(copy), &json)
    });
    if let Err(e) = r {
        log::warn!("could not list {}: {e}", copy.display());
    }
}

/// Remove `copy` from the per-user list.
fn unindex_copy(copy: &Path) {
    if let Err(e) = fs::remove_file(copy_index_entry(copy))
        && e.kind() != io::ErrorKind::NotFound
    {
        log::warn!("could not unlist {}: {e}", copy.display());
    }
}

/// The listed copies of saves of the file `dev`/`ino` that are not in `skip_dir` (that
/// folder is searched by name). Records of copies that are gone are removed.
fn indexed_copies(dev: u64, ino: u64, skip_dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(copy_index_dir()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for e in rd.flatten() {
        let Some(entry) = fs::read(e.path())
            .ok()
            .filter(|b| b.len() <= 64 * 1024)
            .and_then(|b| serde_json::from_slice::<CopyIndexEntry>(&b).ok())
        else {
            continue;
        };
        if !entry.copy.is_file() {
            let _ = fs::remove_file(e.path());
            continue;
        }
        if entry.dev == dev && entry.ino == ino && folder_of(&entry.copy) != skip_dir {
            out.push(entry.copy);
        }
    }
    out
}

/// The document's extension for its copy's name (".docx"), so the copy opens as what it
/// is; nothing for an unusual one.
fn copy_extension(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .filter(|e| !e.is_empty() && e.len() <= 16 && e.chars().all(|c| c.is_ascii_alphanumeric()))
        .filter(|e| *e != "info" && *e != "tmp")
        .map(|e| format!(".{e}"))
        .unwrap_or_default()
}

/// The record file of a copy named `copy` ([`SAVING_PREFIX`]), if it has one.
fn info_of(copy: &Path) -> Option<PathBuf> {
    let name = copy.file_name()?.to_str()?;
    let rest = name.strip_prefix(SAVING_PREFIX)?;
    let id = rest.split('.').next()?;
    Some(folder_of(copy).join(format!("{SAVING_PREFIX}{id}.info")))
}

fn read_info(info: &Path) -> Option<SavingInfo> {
    let bytes = fs::read(info).ok().filter(|b| b.len() <= 64 * 1024)?;
    serde_json::from_slice(&bytes).ok()
}

/// Remove an interrupted save's copy and its record (missing files are fine).
pub fn remove_interrupted_save(copy: &Path) {
    unindex_copy(copy);
    for p in std::iter::once(copy.to_path_buf()).chain(info_of(copy)) {
        if let Err(e) = fs::remove_file(&p)
            && e.kind() != io::ErrorKind::NotFound
        {
            log::warn!("could not remove {}: {e}", p.display());
        }
    }
}

/// The copy of a save of a document that was being written in place
/// ([`write_in_place`]) when its process ended (a crash or power cut). See
/// [`interrupted_save`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InterruptedSave {
    /// The copy: the whole version that was being saved.
    pub copy: PathBuf,
    /// Its record; `None` for a copy an older version kept.
    pub info: Option<SavingInfo>,
}

impl InterruptedSave {
    /// The window that had this copy open as its document ([`adopt_interrupted_save`]
    /// names it), as opposed to one whose own save was cut off.
    pub fn adopted_by(&self) -> Option<u32> {
        let name = self.copy.file_name()?.to_str()?;
        let id = name.strip_prefix(SAVING_PREFIX)?.split('.').next()?;
        let mut parts = id.split('-');
        let (_ino, pid, seq) = (parts.next()?, parts.next()?, parts.next()?);
        seq.strip_prefix('a')?.parse::<u64>().ok()?;
        pid.parse().ok()
    }

    /// True when `current` (what the file holds now; `None` when it can't be read) is
    /// still what the file held when the save began: the save was cut off before it
    /// changed the file, so saving the copy over the file loses nothing. Otherwise the
    /// file was changed since (half written, or saved again later, perhaps through
    /// another of its names or by another program), and the copy may be older than the
    /// file: it is offered only as a separate document.
    pub fn file_unchanged(&self, current: Option<&[u8]>) -> bool {
        let (Some(info), Some(now)) = (self.info.as_ref(), current) else {
            return false;
        };
        info.base_len == Some(now.len() as u64)
            && info.base_hash.as_deref() == Some(content_hash(now).as_str())
    }
}

/// Whether the process that wrote a copy may still be running: its pid exists, and it is
/// the same process (its boot and start time, from the record; for a copy without a
/// record, a process started after the copy was written can't have written it).
fn writer_alive(pid: u32, info: Option<&SavingInfo>, written: std::time::SystemTime) -> bool {
    // An older version's copy has no stamp: see `files::writer_alive`.
    let stamp = info.map(SavingInfo::stamp).unwrap_or_default();
    crate::engine::files::writer_alive(pid, &stamp, written)
}

/// The copies of a save of `path` that was being written in place ([`write_in_place`])
/// when its process ended (a crash or power cut), newest first: those of the file itself
/// (by inode: whichever of its hard-linked names it was saved under, in this folder or,
/// through the per-user list of copies, in another one) and those of its name. Copies of
/// a process that is still running are not listed.
pub fn interrupted_saves(path: &Path) -> Vec<InterruptedSave> {
    let path = resolve_symlinks(path);
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return Vec::new();
    };
    let file = fs::metadata(&path).ok().filter(fs::Metadata::is_file);
    let btime = file
        .as_ref()
        .and_then(|m| m.created().ok())
        .and_then(time_ns);
    let legacy = format!(".{name}{LEGACY_SAVING_TAG}");
    let dir = folder_of(&path);
    let Ok(rd) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut candidates: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    if let Some(m) = &file
        && m.nlink() > 1
    {
        candidates.extend(indexed_copies(m.dev(), m.ino(), dir));
    }
    let mut found: Vec<(std::time::SystemTime, InterruptedSave)> = candidates
        .into_iter()
        .filter_map(|copy| {
            let file_name = copy.file_name()?.to_str()?.to_owned();
            let copy_dir = folder_of(&copy);
            let (pid, info) = if let Some(rest) = file_name.strip_prefix(SAVING_PREFIX) {
                let (id, ext) = rest.split_once('.').unwrap_or((rest, ""));
                if ext == "info" || ext == "tmp" {
                    return None;
                }
                let mut parts = id.split('-');
                let ino = u64::from_str_radix(parts.next()?, 16).ok()?;
                let pid: u32 = parts.next()?.parse().ok()?;
                let info = read_info(&copy_dir.join(format!("{SAVING_PREFIX}{id}.info")));
                let same_file = file.as_ref().is_some_and(|m| {
                    m.ino() == ino
                        && info.as_ref().is_none_or(|i| {
                            i.dev == m.dev()
                                && (i.btime_ns.is_none() || btime.is_none() || i.btime_ns == btime)
                        })
                });
                // A copy in another folder is only ever a save of this very file.
                let same_name = copy_dir == dir && info.as_ref().is_some_and(|i| i.name == name);
                if !same_file && !same_name {
                    return None;
                }
                (pid, info)
            } else if copy_dir == dir {
                let rest = file_name.strip_prefix(&legacy)?;
                (rest.split('-').next()?.parse().ok()?, None)
            } else {
                return None;
            };
            let meta = fs::symlink_metadata(&copy)
                .ok()
                .filter(fs::Metadata::is_file)?;
            let written = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
            (!writer_alive(pid, info.as_ref(), written))
                .then_some((written, InterruptedSave { copy, info }))
        })
        .collect();
    found.sort_by_key(|f| std::cmp::Reverse(f.0));
    found.into_iter().map(|(_, j)| j).collect()
}

/// The newest [`interrupted_saves`] copy of `path`.
pub fn interrupted_save(path: &Path) -> Option<InterruptedSave> {
    interrupted_saves(path).into_iter().next()
}

/// Take an interrupted save's copy over for this process (renamed to carry this pid,
/// and its record this process, so another window does not offer it while this one has
/// it open; if this one ends without saving, the next start offers it again). Returns
/// its new name.
pub fn adopt_interrupted_save(j: &InterruptedSave, path: &Path) -> io::Result<PathBuf> {
    let path = resolve_symlinks(path);
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let ino = j
        .info
        .as_ref()
        .map(|i| i.ino)
        .or_else(|| fs::metadata(&path).ok().map(|m| m.ino()))
        .unwrap_or(0);
    let id = format!("{SAVING_PREFIX}{ino:x}-{}-a{seq}", std::process::id());
    let dir = folder_of(&path);
    let to = dir.join(format!("{id}{}", copy_extension(&path)));
    let stamp = crate::engine::files::ProcessStamp::of(std::process::id());
    let info = match &j.info {
        Some(i) => SavingInfo {
            pid: std::process::id(),
            boot_id: stamp.boot_id,
            pid_start: stamp.pid_start,
            ..i.clone()
        },
        None => SavingInfo {
            name: path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            dev: fs::metadata(&path).map(|m| m.dev()).unwrap_or(0),
            ino,
            pid: std::process::id(),
            boot_id: stamp.boot_id,
            pid_start: stamp.pid_start,
            ..SavingInfo::default()
        },
    };
    let record = serde_json::to_vec(&info).map_err(io::Error::other)?;
    let info_path = dir.join(format!("{id}.info"));
    write_atomic_in(&info_path, &record, FileMode::Private, false)?;
    if let Err(e) = fs::rename(&j.copy, &to) {
        let _ = fs::remove_file(&info_path);
        return Err(e);
    }
    if let Some(old) = info_of(&j.copy) {
        let _ = fs::remove_file(old);
    }
    unindex_copy(&j.copy);
    index_copy(&to, info.dev, info.ino);
    Ok(to)
}

/// Tests: a copy as a crash while overwriting `file` in place leaves it, the version
/// being saved, recorded as written by `pid` (with this process's boot and start time)
/// while the file held `base`.
#[cfg(test)]
pub(crate) fn interrupted_save_for_tests(
    file: &Path,
    saving: &[u8],
    base: Option<&[u8]>,
    pid: u32,
) -> PathBuf {
    let meta = fs::metadata(file).unwrap();
    let mut info = SavingInfo::new(file, &meta, base);
    info.pid = pid;
    let id = format!("{SAVING_PREFIX}{:x}-{pid}-7", meta.ino());
    let dir = folder_of(file);
    fs::write(
        dir.join(format!("{id}.info")),
        serde_json::to_vec(&info).unwrap(),
    )
    .unwrap();
    let copy = dir.join(format!("{id}{}", copy_extension(file)));
    fs::write(&copy, saving).unwrap();
    index_copy(&copy, meta.dev(), meta.ino());
    copy
}

/// The file a chain of symbolic links ends at (`path` itself when it is not a link). A
/// dangling link resolves to the missing file it names, so saving creates that file.
pub fn resolve_symlinks(path: &Path) -> PathBuf {
    let mut p = path.to_path_buf();
    // Linux follows at most 40 links (ELOOP); a loop just stops here.
    for _ in 0..40 {
        let is_link = fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_symlink());
        if !is_link {
            break;
        }
        let Ok(target) = fs::read_link(&p) else {
            break;
        };
        p = if target.is_absolute() {
            target
        } else {
            p.parent().unwrap_or(Path::new(".")).join(target)
        };
    }
    p
}

/// True when `path` is an existing file this user may not write (its permission bits,
/// or a read-only mount). Word opens such a file read-only and Save goes to Save As;
/// replacing it with a rename would only need a writable folder and would ignore the
/// file's own write protection.
pub fn is_read_only_file(path: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    if !fs::metadata(path).is_ok_and(|m| m.is_file()) {
        return false;
    }
    let Ok(c) = std::ffi::CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: `c` is a valid NUL-terminated path for the duration of the call.
    let rc = unsafe { libc::access(c.as_ptr(), libc::W_OK) };
    rc != 0
        && matches!(
            io::Error::last_os_error().raw_os_error(),
            Some(libc::EACCES | libc::EROFS | libc::EPERM)
        )
}

/// Permission bits of a file written by [`write_atomic_mode`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FileMode {
    /// 0600.
    Private,
    /// 0666 minus the process umask.
    Umask,
    /// These bits exactly (the file being replaced).
    Exact(u32),
}

/// The folder `path` is in (`.` for a bare name).
fn folder_of(path: &Path) -> &Path {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

/// Write `bytes` to a new hidden temporary file beside `path` (fsynced) and return its
/// name; nothing is left behind on failure. The folder is created first (0700) with
/// `create_dirs`.
fn create_temp_beside(
    path: &Path,
    bytes: &[u8],
    mode: FileMode,
    create_dirs: bool,
) -> io::Result<PathBuf> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::fs::PermissionsExt as _;
    let dir = folder_of(path);
    if create_dirs {
        ensure_dir(dir)?;
    }
    path.file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))?;
    // Unique per process *and* per call, so two threads saving the same file never share
    // one temporary file; a name left by a crashed process is skipped, never reused.
    static NEXT_TMP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let mut attempt = 0;
    let (tmp, mut file) = loop {
        let seq = NEXT_TMP.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = dir.join(format!("{TEMP_PREFIX}{}-{seq}.tmp", std::process::id()));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(match mode {
                FileMode::Umask => 0o666,
                _ => 0o600,
            })
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&tmp)
        {
            Ok(f) => break (tmp, f),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && attempt < 16 => attempt += 1,
            Err(e) => return Err(e),
        }
    };
    let result = (|| {
        if let FileMode::Exact(bits) = mode {
            file.set_permissions(fs::Permissions::from_mode(bits))?;
        }
        file.write_all(bytes)?;
        file.sync_all()
    })();
    match result {
        Ok(()) => Ok(tmp),
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            Err(e)
        }
    }
}

fn write_atomic_mode(path: &Path, bytes: &[u8], mode: FileMode) -> io::Result<()> {
    write_atomic_in(path, bytes, mode, true)
}

/// [`write_atomic_mode`], creating the folder only with `create_dirs`.
fn write_atomic_in(path: &Path, bytes: &[u8], mode: FileMode, create_dirs: bool) -> io::Result<()> {
    let tmp = create_temp_beside(path, bytes, mode, create_dirs)?;
    let result = fs::rename(&tmp, path);
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    } else if let Ok(d) = fs::File::open(folder_of(path)) {
        // Persist the rename itself.
        let _ = d.sync_all();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn env_of(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let map: HashMap<String, OsString> = pairs
            .iter()
            .map(|(k, v)| (k.to_string(), OsString::from(v)))
            .collect();
        move |k| map.get(k).cloned()
    }

    #[test]
    fn defaults_follow_the_suite_layout() {
        let p = Paths::resolve(env_of(&[
            ("HOME", "/home/u"),
            ("XDG_RUNTIME_DIR", "/run/user/1000"),
        ]));
        assert_eq!(p.config_dir, PathBuf::from("/home/u/.config/axentra/word"));
        assert_eq!(
            p.data_dir,
            PathBuf::from("/home/u/.local/share/axentra/word")
        );
        assert_eq!(p.cache_dir, PathBuf::from("/home/u/.cache/axentra/word"));
        assert_eq!(p.runtime_dir, PathBuf::from("/run/user/1000/axentra-word"));
        assert_eq!(
            p.settings_file(),
            PathBuf::from("/home/u/.config/axentra/word/settings.json")
        );
        assert_eq!(
            p.recent_file(),
            PathBuf::from("/home/u/.local/share/axentra/word/recent.json")
        );
        assert_eq!(
            p.autorecover_dir(),
            PathBuf::from("/home/u/.local/share/axentra/word/autorecover")
        );
        assert_eq!(
            p.custom_dictionary(),
            PathBuf::from("/home/u/.config/axentra/word/custom.dic")
        );
    }

    #[test]
    fn absolute_xdg_values_are_honoured_and_relative_ones_ignored() {
        let p = Paths::resolve(env_of(&[
            ("HOME", "/home/u"),
            ("XDG_CONFIG_HOME", "/cfg"),
            ("XDG_DATA_HOME", "relative/data"),
            ("XDG_CACHE_HOME", "/var/cache/u"),
        ]));
        assert_eq!(p.config_dir, PathBuf::from("/cfg/axentra/word"));
        assert_eq!(
            p.data_dir,
            PathBuf::from("/home/u/.local/share/axentra/word")
        );
        assert_eq!(p.cache_dir, PathBuf::from("/var/cache/u/axentra/word"));
    }

    #[test]
    fn home_override_wins_over_xdg() {
        let p = Paths::resolve(env_of(&[
            ("HOME", "/home/u"),
            ("XDG_CONFIG_HOME", "/cfg"),
            ("XDG_RUNTIME_DIR", "/run/user/1000"),
            (identity::HOME_ENV, "/tmp/profile"),
        ]));
        assert_eq!(p.config_dir, PathBuf::from("/tmp/profile/config"));
        assert_eq!(p.data_dir, PathBuf::from("/tmp/profile/data"));
        assert_eq!(p.cache_dir, PathBuf::from("/tmp/profile/cache"));
        assert_eq!(p.runtime_dir, PathBuf::from("/tmp/profile/run"));
    }

    #[test]
    fn long_override_gets_a_socket_sized_runtime_dir() {
        let long = format!("/tmp/{}", "deep/".repeat(30));
        let p = Paths::resolve(env_of(&[
            ("HOME", "/home/u"),
            ("XDG_RUNTIME_DIR", "/run/user/1000"),
            (identity::HOME_ENV, &long),
        ]));
        assert!(p.config_dir.starts_with(&long), "files stay in the profile");
        assert!(p.runtime_dir.starts_with("/run/user/1000"));
        assert!(
            socket_dir_fits(&p.runtime_dir),
            "{}",
            p.runtime_dir.display()
        );
        // Stable for one profile, different for another.
        let again = Paths::resolve(env_of(&[
            ("HOME", "/home/u"),
            ("XDG_RUNTIME_DIR", "/run/user/1000"),
            (identity::HOME_ENV, &long),
        ]));
        assert_eq!(again.runtime_dir, p.runtime_dir);
        let other = Paths::resolve(env_of(&[
            ("HOME", "/home/u"),
            ("XDG_RUNTIME_DIR", "/run/user/1000"),
            (identity::HOME_ENV, &format!("{long}x")),
        ]));
        assert_ne!(other.runtime_dir, p.runtime_dir);
        // Short profiles keep `<dir>/run`.
        assert!(socket_dir_fits(Path::new("/tmp/profile/run")));
    }

    #[test]
    fn concurrent_atomic_writes_do_not_clobber_each_other() {
        let root = crate::test_support::temp_dir("paths-atomic-threads");
        let file = root.join("shared.json");
        let handles: Vec<_> = (0..8u8)
            .map(|i| {
                let file = file.clone();
                std::thread::spawn(move || {
                    for _ in 0..20 {
                        write_atomic(&file, &[i; 4096]).expect("atomic write");
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().expect("writer thread");
        }
        let bytes = fs::read(&file).unwrap();
        assert_eq!(bytes.len(), 4096, "never a mix or a truncated file");
        assert!(bytes.iter().all(|&b| b == bytes[0]));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn empty_override_is_ignored() {
        let p = Paths::resolve(env_of(&[("HOME", "/home/u"), (identity::HOME_ENV, "")]));
        assert_eq!(p.config_dir, PathBuf::from("/home/u/.config/axentra/word"));
    }

    #[test]
    fn user_dirs_parsing() {
        let text =
            "# comment\nXDG_DESKTOP_DIR=\"$HOME/Desktop\"\nXDG_DOCUMENTS_DIR=\"$HOME/Docs\"\n";
        assert_eq!(
            parse_user_dir(text, "XDG_DOCUMENTS_DIR", Path::new("/home/u")),
            Some(PathBuf::from("/home/u/Docs"))
        );
        assert_eq!(
            parse_user_dir(
                "XDG_DOCUMENTS_DIR=\"/srv/docs\"",
                "XDG_DOCUMENTS_DIR",
                Path::new("/h")
            ),
            Some(PathBuf::from("/srv/docs"))
        );
        assert_eq!(
            parse_user_dir(
                "XDG_DOCUMENTS_DIR=\"rel\"",
                "XDG_DOCUMENTS_DIR",
                Path::new("/h")
            ),
            None
        );
        assert_eq!(
            parse_user_dir("", "XDG_DOCUMENTS_DIR", Path::new("/h")),
            None
        );
    }

    #[test]
    fn runtime_dir_is_private_and_checked() {
        let root = crate::test_support::temp_dir("paths-runtime");
        let p = Paths::resolve(env_of(&[
            ("HOME", "/home/u"),
            (identity::HOME_ENV, root.to_str().unwrap()),
        ]));
        let dir = p.ensure_runtime_dir().expect("runtime dir").to_path_buf();
        let mode = fs::metadata(&dir).unwrap().mode() & 0o777;
        assert_eq!(mode, 0o700);
        // A world-readable folder is refused.
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        assert!(p.ensure_runtime_dir().is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn document_writes_follow_umask_or_keep_the_old_mode() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::test_support::short_temp_dir("docmode");
        let new_file = dir.join("new.docx");
        write_document_atomic(&new_file, b"a").unwrap();
        // SAFETY: umask only reads and restores the process mask.
        let mask = unsafe {
            let m = libc::umask(0o022);
            libc::umask(m);
            m
        } as u32;
        let mode = fs::metadata(&new_file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o666 & !mask);
        let kept = dir.join("kept.docx");
        fs::write(&kept, b"old").unwrap();
        fs::set_permissions(&kept, fs::Permissions::from_mode(0o640)).unwrap();
        write_document_atomic(&kept, b"new").unwrap();
        assert_eq!(fs::read(&kept).unwrap(), b"new");
        assert_eq!(
            fs::metadata(&kept).unwrap().permissions().mode() & 0o777,
            0o640
        );
        let private = dir.join("settings.json");
        write_atomic(&private, b"{}").unwrap();
        assert_eq!(
            fs::metadata(&private).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn saving_through_a_symlink_updates_its_target_and_keeps_the_link() {
        let dir = crate::test_support::short_temp_dir("doclink");
        fs::create_dir_all(dir.join("real")).unwrap();
        fs::create_dir_all(dir.join("links")).unwrap();
        let target = dir.join("real/target.docx");
        fs::write(&target, b"old").unwrap();
        let link = dir.join("links/link.docx");
        std::os::unix::fs::symlink("../real/target.docx", &link).unwrap();
        // A chain of two links.
        let link2 = dir.join("links/link2.docx");
        std::os::unix::fs::symlink(&link, &link2).unwrap();
        assert_eq!(
            resolve_symlinks(&link2),
            dir.join("links/../real/target.docx")
        );
        write_document_atomic(&link2, b"new").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"new");
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert!(
            fs::symlink_metadata(&link2)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        // No temporary file is left next to the link or the target.
        for d in ["real", "links"] {
            assert!(
                fs::read_dir(dir.join(d))
                    .unwrap()
                    .flatten()
                    .all(|e| !e.file_name().to_string_lossy().contains(".tmp-"))
            );
        }
        // A dangling link: saving creates the file it names.
        let dangling = dir.join("links/dangling.docx");
        std::os::unix::fs::symlink("../real/new.docx", &dangling).unwrap();
        write_document_atomic(&dangling, b"made").unwrap();
        assert_eq!(fs::read(dir.join("real/new.docx")).unwrap(), b"made");
        assert!(
            fs::symlink_metadata(&dangling)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        // A loop does not hang.
        let a = dir.join("links/a");
        let b = dir.join("links/b");
        std::os::unix::fs::symlink(&b, &a).unwrap();
        std::os::unix::fs::symlink(&a, &b).unwrap();
        let _ = resolve_symlinks(&a);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn read_only_files_are_detected() {
        use std::os::unix::fs::PermissionsExt;
        let dir = crate::test_support::short_temp_dir("docro");
        let file = dir.join("ro.docx");
        fs::write(&file, b"x").unwrap();
        assert!(!is_read_only_file(&file));
        fs::set_permissions(&file, fs::Permissions::from_mode(0o444)).unwrap();
        // root may write anything; the check follows what the kernel allows.
        if euid() != 0 {
            assert!(is_read_only_file(&file));
        }
        assert!(!is_read_only_file(&dir.join("missing.docx")));
        assert!(!is_read_only_file(&dir));
        fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn atomic_write_replaces_and_leaves_no_temp_files() {
        let root = crate::test_support::temp_dir("paths-atomic");
        let file = root.join("nested/settings.json");
        write_atomic(&file, b"one").unwrap();
        write_atomic(&file, b"two").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"two");
        let leftovers: Vec<_> = fs::read_dir(file.parent().unwrap())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().starts_with(TEMP_PREFIX))
            .collect();
        assert!(leftovers.is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn saving_a_hard_linked_document_updates_every_name() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let dir = crate::test_support::temp_dir("paths-hardlink");
        let a = dir.join("a.docx");
        let b = dir.join("b.docx");
        fs::write(&a, b"old content, longer than the new one").unwrap();
        fs::set_permissions(&a, fs::Permissions::from_mode(0o640)).unwrap();
        fs::hard_link(&a, &b).unwrap();
        let inode = fs::metadata(&a).unwrap().ino();
        write_document_atomic(&a, b"EDITED").unwrap();
        // Written in place: both names show the new content, still one file.
        assert_eq!(fs::read(&a).unwrap(), b"EDITED");
        assert_eq!(fs::read(&b).unwrap(), b"EDITED");
        let m = fs::metadata(&a).unwrap();
        assert_eq!((m.ino(), m.nlink()), (inode, 2));
        assert_eq!(m.permissions().mode() & 0o777, 0o640);
        // Growing works too, and the safety copy is gone afterwards.
        write_document_atomic(&b, b"EDITED again, and longer than before").unwrap();
        assert_eq!(
            fs::read(&a).unwrap(),
            b"EDITED again, and longer than before"
        );
        assert!(
            fs::read_dir(&dir)
                .unwrap()
                .flatten()
                .all(|e| !e.file_name().to_string_lossy().starts_with(TEMP_PREFIX)),
            "no temporary file or saving copy left"
        );
        assert!(interrupted_save(&a).is_none());
        // A file with one name is still replaced atomically (a new inode).
        let c = dir.join("c.docx");
        fs::write(&c, b"one").unwrap();
        let before = fs::metadata(&c).unwrap().ino();
        write_document_atomic(&c, b"two").unwrap();
        assert_eq!(fs::read(&c).unwrap(), b"two");
        assert_ne!(fs::metadata(&c).unwrap().ino(), before);
        let _ = fs::remove_dir_all(&dir);
    }

    use super::interrupted_save_for_tests as crashed_copy;

    const DEAD: u32 = i32::MAX as u32 - 5;

    #[test]
    fn an_interrupted_in_place_save_leaves_the_whole_new_version() {
        // What a crash while overwriting leaves: the copy, complete, under its final name
        // (its pid gone); a copy of a running process is not offered.
        let dir = crate::test_support::temp_dir("paths-interrupted");
        let a = dir.join("a.docx");
        fs::write(&a, b"half wri").unwrap();
        let dead = crashed_copy(&a, b"half written no more", Some(b"old"), DEAD);
        let live = crashed_copy(&a, b"being saved now", None, std::process::id());
        // Another file's copy, and an older version's copy of a.docx (no record).
        fs::write(dir.join(".b.docx.saving-1-0"), b"another file's").unwrap();
        let legacy = dir.join(format!(".a.docx{LEGACY_SAVING_TAG}{DEAD}-3"));
        fs::write(&legacy, b"older version's copy").unwrap();
        let mut found: Vec<PathBuf> = interrupted_saves(&a).into_iter().map(|j| j.copy).collect();
        found.sort();
        let mut want = vec![dead.clone(), legacy.clone()];
        want.sort();
        assert_eq!(found, want, "not {live:?}");
        // Taken over: it carries this pid and this process's record, so it is no longer
        // offered while we run.
        let j = interrupted_saves(&a)
            .into_iter()
            .find(|j| j.copy == dead)
            .unwrap();
        assert_eq!(j.info.as_ref().unwrap().name, "a.docx");
        let mine = adopt_interrupted_save(&j, &a).unwrap();
        assert!(!dead.exists() && mine.exists());
        assert!(info_of(&dead).is_some_and(|i| !i.exists()));
        let record = read_info(&info_of(&mine).unwrap()).unwrap();
        assert_eq!(record.pid, std::process::id());
        assert_eq!(
            record.base_hash,
            j.info.unwrap().base_hash,
            "the base is kept"
        );
        assert_eq!(
            interrupted_saves(&a)
                .into_iter()
                .map(|j| j.copy)
                .collect::<Vec<_>>(),
            vec![legacy.clone()]
        );
        assert_eq!(fs::read(&mine).unwrap(), b"half written no more");
        remove_interrupted_save(&mine);
        assert!(!mine.exists() && !info_of(&mine).unwrap().exists());
        // A copy is written whole, with its record, before the file is touched.
        let copy = create_saving_copy(&a, b"NEW", Some(b"half wri")).unwrap();
        assert_eq!(fs::read(&copy).unwrap(), b"NEW");
        let name = copy.file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            name.starts_with(SAVING_PREFIX) && name.ends_with(".docx"),
            "{name}"
        );
        let record = read_info(&info_of(&copy).unwrap()).unwrap();
        assert_eq!(record.base_len, Some(8));
        assert_eq!(record.name, "a.docx");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_interrupted_save_is_offered_over_the_file_only_while_the_file_is_unchanged() {
        let dir = crate::test_support::temp_dir("paths-interrupted-base");
        let a = dir.join("a.docx");
        let b = dir.join("b.docx");
        fs::write(&a, b"the old version").unwrap();
        fs::hard_link(&a, &b).unwrap();
        crashed_copy(
            &a,
            b"the version being saved",
            Some(b"the old version"),
            DEAD,
        );
        // Found through either hard-linked name.
        for name in [&a, &b] {
            let j = interrupted_save(name).expect("offered");
            assert!(j.file_unchanged(fs::read(name).ok().as_deref()));
        }
        // Newer work saved since (through b.docx, in place): the copy is older than the
        // file and must never replace it.
        fs::write(&b, b"NEWER WORK VIA B").unwrap();
        let j = interrupted_save(&a).expect("still offered, as a separate copy");
        assert!(!j.file_unchanged(fs::read(&a).ok().as_deref()));
        assert!(!j.file_unchanged(None), "a file that can't be read");
        // Half written by the crash: changed as well.
        fs::write(&a, b"the version be").unwrap();
        assert!(
            !interrupted_save(&a)
                .unwrap()
                .file_unchanged(fs::read(&a).ok().as_deref())
        );
        // An older version's copy has no record: never offered over the file.
        let legacy = dir.join(format!(".c.docx{LEGACY_SAVING_TAG}{DEAD}-0"));
        let c = dir.join("c.docx");
        fs::write(&c, b"c").unwrap();
        fs::write(&legacy, b"c, being saved").unwrap();
        assert!(!interrupted_save(&c).unwrap().file_unchanged(Some(b"c")));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_interrupted_save_is_found_through_a_hard_link_in_another_folder() {
        // The file has names in two folders; the save that was cut off went through the
        // first, so its copy is there. Opening the other name finds it too.
        let dir = crate::test_support::temp_dir("paths-interrupted-elsewhere");
        let (one, two) = (dir.join("one"), dir.join("two"));
        fs::create_dir_all(&one).unwrap();
        fs::create_dir_all(&two).unwrap();
        let a = one.join("notes.txt");
        let b = two.join("other name.txt");
        fs::write(&a, b"old").unwrap();
        fs::hard_link(&a, &b).unwrap();
        let copy = crashed_copy(&a, b"being saved", Some(b"old"), DEAD);
        let found = interrupted_save(&b).expect("found through the other name");
        assert_eq!(found.copy, copy);
        assert!(found.file_unchanged(Some(b"old")));
        // An unrelated file in that folder is not offered it.
        let c = two.join("unrelated.txt");
        fs::write(&c, b"old").unwrap();
        assert!(interrupted_save(&c).is_none());
        // Taken over through the second name: it moves there, this window has it (so
        // no name offers it), and once it is removed nothing is listed any more.
        let mine = adopt_interrupted_save(&found, &b).unwrap();
        assert_eq!(mine.parent(), Some(two.as_path()));
        assert!(interrupted_save(&a).is_none() && interrupted_save(&b).is_none());
        remove_interrupted_save(&mine);
        assert!(!fs::read_dir(copy_index_dir()).unwrap().flatten().any(|e| {
            fs::read_to_string(e.path()).is_ok_and(|t| t.contains("paths-interrupted-elsewhere"))
        }));
        // A save in place that finishes leaves nothing listed either.
        write_document_atomic(&a, b"saved").unwrap();
        assert_eq!(fs::read(&b).unwrap(), b"saved");
        assert!(!fs::read_dir(copy_index_dir()).unwrap().flatten().any(|e| {
            fs::read_to_string(e.path()).is_ok_and(|t| t.contains("paths-interrupted-elsewhere"))
        }));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_reused_pid_does_not_hide_an_interrupted_save() {
        // After a reboot (or a power cut) another process may have the pid of the window
        // that was saving, this one included: its boot and start time tell them apart.
        let dir = crate::test_support::temp_dir("paths-interrupted-pid");
        let t = dir.join("t.txt");
        fs::write(&t, b"half writ").unwrap();
        let copy = crashed_copy(&t, b"full new version", Some(b"old"), std::process::id());
        assert!(
            interrupted_save(&t).is_none(),
            "our own copy, written by us"
        );
        let info = info_of(&copy).unwrap();
        let mut record = read_info(&info).unwrap();
        record.pid_start = record.pid_start.map(|s| s + 1);
        fs::write(&info, serde_json::to_vec(&record).unwrap()).unwrap();
        assert_eq!(
            interrupted_save(&t).map(|j| j.copy),
            Some(copy.clone()),
            "same pid, another start"
        );
        record.pid_start = None;
        record.boot_id = Some("another-boot".into());
        fs::write(&info, serde_json::to_vec(&record).unwrap()).unwrap();
        assert_eq!(
            interrupted_save(&t).map(|j| j.copy),
            Some(copy.clone()),
            "another boot"
        );
        remove_interrupted_save(&copy);
        // An older version's copy, without a record, named after pid 1 (always running,
        // but not this program): offered too.
        let legacy = dir.join(format!(".t.txt{LEGACY_SAVING_TAG}1-0"));
        fs::write(&legacy, b"full new version").unwrap();
        assert_eq!(interrupted_save(&t).map(|j| j.copy), Some(legacy));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_document_with_a_name_near_the_limit_can_be_saved() {
        // 240 bytes is a legal name; the temporary file and the saving copy must not
        // add to it (NAME_MAX is 255).
        let dir = crate::test_support::temp_dir("paths-long-name");
        let long = dir.join(format!("{}.docx", "\u{6587}".repeat(80)));
        assert_eq!(long.file_name().unwrap().len(), 245);
        fs::write(&long, b"one").unwrap();
        write_document_atomic(&long, b"two").unwrap();
        assert_eq!(fs::read(&long).unwrap(), b"two");
        // In place (a second hard link) too.
        let other = dir.join("other.docx");
        fs::hard_link(&long, &other).unwrap();
        write_document_atomic(&long, b"three").unwrap();
        assert_eq!(fs::read(&other).unwrap(), b"three");
        let names: Vec<String> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names.len(), 2, "{names:?}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_document_save_never_creates_its_folder() {
        let dir = crate::test_support::temp_dir("paths-no-mkdir");
        let gone = dir.join("moved/doc.docx");
        let e = write_document_atomic(&gone, b"x").unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::NotFound);
        assert!(!dir.join("moved").exists());
        // Settings and other private state still get their folder.
        write_atomic(&dir.join("state/s.json"), b"{}").unwrap();
        assert!(dir.join("state/s.json").is_file());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_stale_temporary_file_never_blocks_a_save() {
        let dir = crate::test_support::temp_dir("paths-stale-tmp");
        let f = dir.join("doc.docx");
        // Names this process would try first.
        for seq in 0..4 {
            fs::write(
                dir.join(format!("{TEMP_PREFIX}{}-{seq}.tmp", std::process::id())),
                b"stale",
            )
            .unwrap();
        }
        write_document_atomic(&f, b"saved").unwrap();
        assert_eq!(fs::read(&f).unwrap(), b"saved");
        let _ = fs::remove_dir_all(&dir);
    }
}
