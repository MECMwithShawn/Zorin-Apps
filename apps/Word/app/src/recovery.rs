//! Document Recovery: which window owns a recovered snapshot.
//!
//! Every window started while a crashed window's AutoRecover snapshot is in the
//! AutoRecover folder lists it in its Document Recovery pane (one process per window, so
//! several can). Word shows each recovered file once; here, opening it **claims** it for
//! one window:
//!
//! * Claims are made under an exclusive `flock` on `<autorecover>/.recovery-claims`, and
//!   the snapshot is checked again under it, so two windows clicking Open at the same
//!   moment cannot both get it. The lock is held only while the claim file and the folder
//!   are read or changed, never while a document is read, so a window waits a moment at
//!   most; one that cannot get it within [`LOCK_WAIT`] claims nothing and says so
//!   ([`Claim::Busy`]) rather than going ahead without it.
//! * The claim file records `old id -> new id, window` as soon as the entry is claimed,
//!   before the document is read: a window whose pane still lists the entry (even one
//!   clicking Open while the first still reads it) brings the window that has it to the
//!   front instead and says so. When that window has ended since, its later snapshot is
//!   opened instead, and every record that led to the entry is pointed at the window that
//!   opens it now, so an older listing still finds it after any number of moves.
//! * Opened, the snapshot moves to that fresh AutoRecover id that names this window: its
//!   periodic and session-end snapshots replace that pair, and no other window writes,
//!   renames or removes it. (Two windows used to share the old id, so at logout one
//!   window's last snapshot silently replaced the other's.)
//! * A text file's text format, kept beside its snapshot, is read while the snapshot is
//!   still in place (another window's listing removes a record whose snapshot has gone)
//!   and moves with it.
//! * Delete follows the claim records as Open does ([`delete`]): an entry that moved to
//!   a window that has ended since deletes that window's later snapshot (what Open would
//!   open), one that a running window has is not deleted, and the pane says so.
//! * A pane lists what was there when its window started, and its rows never move while
//!   it is open: an entry opened or deleted here or in another window stays in its row,
//!   which says so ([`Mark`]) with its Open and Delete disabled, so a click always acts on
//!   the entry drawn where it lands. Rows go only when the pane is opened again. When it
//!   draws (twice a second while it shows, [`POLL`]) it looks at the folder's and the claim
//!   file's times, and checks the entries again after either changed (or a few seconds
//!   on), so other windows' changes show in their rows before the pointer gets there, and
//!   an entry that moved to a window that has ended since shows that window's snapshot
//!   ([`refresh`]). Not while a pointer button is down.
//!
//! The snapshot files and sidecars are integrity's ([`files::RecoverMeta`],
//! [`files::find_recoverable`], [`files::read_text_record`]); this module only decides
//! who owns one, and draws Word's Document Recovery pane ([`pane`]).

use std::fs::File;
use std::io::{self, Read as _, Seek as _, Write as _};
use std::os::fd::AsRawFd as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use eframe::egui::{self, Rect, Stroke, vec2};
use serde::{Deserialize, Serialize};

use crate::engine::EditorHost;
use crate::engine::files::{self, ProcessStamp, RecoverItem, RecoverMeta, TextFormat};

/// The claim file (also the lock) in the AutoRecover folder. A dot file, so Recover
/// Unsaved Documents (which shows this folder) does not list it; no `.json` extension, so
/// it is never read as a snapshot's sidecar.
pub const CLAIMS_FILE: &str = ".recovery-claims";

/// Longest claim file read (a few records per running window).
const MAX_CLAIMS_BYTES: u64 = 256 * 1024;

/// How many times a claim follows "moved to" records (a window that recovered the
/// document and then ended too).
const MAX_HOPS: usize = 8;

/// How long a claim waits for another window's claim to finish. Each holds the lock for
/// a few file operations only, so a window that holds it longer hangs: the UI thread does
/// not wait for it any longer than this.
pub const LOCK_WAIT: Duration = Duration::from_secs(2);

/// One claim: the snapshot `from` was opened by window `pid` and lives on as `to` (or
/// will, once that window has read it).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Record {
    from: String,
    to: String,
    pid: u32,
    #[serde(flatten)]
    stamp: ProcessStamp,
}

impl Record {
    fn owner_alive(&self) -> bool {
        files::sidecar_owner_alive(self.pid, &self.stamp)
    }
}

/// The outcome of [`claim`].
pub enum Claim {
    /// This window may open it: read [`Pending::docx`], then [`Pending::commit`].
    Mine(Pending),
    /// Another running window opened it first (or is opening it); it was asked to come
    /// to the front.
    OpenElsewhere { pid: u32 },
    /// Deleted in another window (or opened there, saved and closed).
    Gone,
    /// Another window kept the claim file locked: nothing was claimed, so the entry can be
    /// opened again in a moment.
    Busy,
}

impl Claim {
    /// The status-bar note for an entry this window did not get. Short, so it fits the
    /// status bar beside the page and word counts (a long title is cut, see
    /// [`short_title`]).
    pub fn notice(&self, title: &str) -> String {
        let title = short_title(title);
        match self {
            Self::Mine(_) => String::new(),
            Self::OpenElsewhere { .. } => {
                format!("{title} is already open in another window.")
            }
            Self::Gone => format!("{title} was opened or deleted in another window."),
            Self::Busy => format!("Couldn't open {title} yet. Try again in a moment."),
        }
    }

    /// What the entry's row says when this window did not get it, or `None` when it can be
    /// opened again.
    pub fn mark(&self) -> Option<Mark> {
        match self {
            Self::Mine(_) | Self::Busy => None,
            Self::OpenElsewhere { .. } => Some(Mark::OpenedElsewhere),
            Self::Gone => Some(Mark::DeletedElsewhere),
        }
    }
}

/// Longest document title a recovery note shows whole.
const NOTE_TITLE_CHARS: usize = 24;

/// A document title for a status-bar note: "Document" when it has none, and cut to
/// [`NOTE_TITLE_CHARS`] with an ellipsis when longer, so the note's point stays in view.
pub fn short_title(title: &str) -> String {
    let title = title.trim();
    if title.is_empty() {
        return "Document".into();
    }
    if title.chars().count() <= NOTE_TITLE_CHARS {
        return title.into();
    }
    let cut: String = title.chars().take(NOTE_TITLE_CHARS - 1).collect();
    format!("{}\u{2026}", cut.trim_end())
}

/// Why [`Pending::commit`] did not move the snapshot.
#[derive(Debug)]
pub enum NotMoved {
    /// A window that does not take part in claims (an earlier version) took the snapshot
    /// over in place meanwhile; it was asked to come to the front. Open nothing.
    OpenElsewhere { pid: u32 },
    /// Deleted meanwhile (by such a window). Open nothing.
    Gone,
    /// It could not be moved (a read-only folder, a full disk): the document opens anyway,
    /// under the window's own AutoRecover id. The claim stays while this window runs
    /// (other windows are told it has the document), and the entry stays where it was for
    /// the next start.
    Failed(io::Error),
}

impl NotMoved {
    /// The status-bar note when nothing opens (as [`Claim::notice`]).
    pub fn notice(&self, title: &str) -> String {
        match self {
            Self::OpenElsewhere { pid } => Claim::OpenElsewhere { pid: *pid }.notice(title),
            Self::Gone => Claim::Gone.notice(title),
            Self::Failed(e) => format!("{}: {e}", short_title(title)),
        }
    }

    /// What the entry's row says when nothing opens (as [`Claim::mark`]).
    pub fn mark(&self) -> Option<Mark> {
        match self {
            Self::OpenElsewhere { .. } => Some(Mark::OpenedElsewhere),
            Self::Gone => Some(Mark::DeletedElsewhere),
            Self::Failed(_) => None,
        }
    }
}

/// The outcome of [`delete`].
#[derive(Debug)]
pub enum Deleted {
    /// Deleted: the listed snapshot, or the later snapshot of a window that opened it and
    /// has ended since (what Open would open).
    Done,
    /// Opened (or being opened) in another running window: nothing was deleted.
    OpenElsewhere { pid: u32 },
    /// Not there any more (deleted, or opened, saved and closed, in another window).
    Gone,
    /// Another window kept the claim file locked: nothing was deleted, so it can be
    /// deleted again in a moment.
    Busy,
    /// The snapshot could not be removed (a read-only folder).
    Failed(io::Error),
}

impl Deleted {
    /// The status-bar note, or `None` when the entry is simply gone from the pane.
    pub fn notice(&self, title: &str) -> Option<String> {
        let title = short_title(title);
        match self {
            Self::Done | Self::Gone => None,
            Self::OpenElsewhere { .. } => {
                Some(format!("Not deleted: {title} is open in another window."))
            }
            Self::Busy => Some(format!(
                "Couldn't delete {title} yet. Try again in a moment."
            )),
            Self::Failed(e) => Some(format!("Couldn't delete {title}: {e}")),
        }
    }

    /// What the entry's row says from now on, or `None` when it can be deleted again.
    pub fn mark(&self) -> Option<Mark> {
        match self {
            Self::Done => Some(Mark::Deleted),
            Self::Gone => Some(Mark::DeletedElsewhere),
            Self::OpenElsewhere { .. } => Some(Mark::OpenedElsewhere),
            Self::Busy | Self::Failed(_) => None,
        }
    }
}

/// What became of a Document Recovery entry since its pane listed it. Its row stays where
/// it is and says so, with Open and Delete disabled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    /// Opened in this window.
    Opened,
    /// Deleted from this pane.
    Deleted,
    /// Opened (or being opened) in another window.
    OpenedElsewhere,
    /// Deleted in another window (or opened there, saved and closed).
    DeletedElsewhere,
}

impl Mark {
    /// What the row says.
    pub fn label(self) -> &'static str {
        match self {
            Self::Opened => "Opened in this window",
            Self::Deleted => "Deleted",
            Self::OpenedElsewhere => "Opened in another window",
            Self::DeletedElsewhere => "Deleted in another window",
        }
    }

    /// This window's own doing: no later check changes it.
    fn is_final(self) -> bool {
        matches!(self, Self::Opened | Self::Deleted)
    }
}

/// A claim of an entry, recorded in the claim file (other windows are told this window
/// has it) while its snapshot is read; nothing has moved yet. Dropped without
/// [`Pending::commit`] (the document did not open), it is withdrawn and the entry is left
/// as it was.
pub struct Pending {
    dir: PathBuf,
    item: Box<RecoverItem>,
    /// The fresh AutoRecover id the snapshot moves to.
    id: String,
    /// The claim file's records this claim replaced, as they were.
    replaced: Vec<Record>,
    /// Whether the claim file names this claim (`false` when it could not be opened, as
    /// in a read-only folder: the move is still atomic, so at most one window gets it).
    recorded: bool,
    text_format: Option<TextFormat>,
    runtime_dir: Option<PathBuf>,
    /// Committed or withdrawn.
    settled: bool,
}

/// A snapshot this window owns now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Claimed {
    /// The fresh AutoRecover id for this window's snapshots of the document.
    pub id: String,
    pub docx: PathBuf,
    pub json: PathBuf,
}

impl Pending {
    /// The snapshot to read (still at its old place).
    pub fn docx(&self) -> &Path {
        &self.item.docx
    }

    /// The entry as it is on disk now.
    pub fn item(&self) -> &RecoverItem {
        &self.item
    }

    /// The text format kept for the snapshot (a document opened from a text file), read
    /// when it was claimed.
    pub fn text_format(&self) -> Option<&TextFormat> {
        self.text_format.as_ref()
    }

    /// Move the snapshot to the fresh id that names this window. The new sidecar (and
    /// text format) are written before the snapshot moves and the old ones go last, so a
    /// crash at any point leaves one complete, recoverable pair.
    pub fn commit(mut self) -> Result<Claimed, NotMoved> {
        self.settled = true;
        let mut lock = self.relock();
        let me = std::process::id();
        let old = &self.item;
        // Taken over in place or deleted meanwhile by a window that does not claim.
        let lost = if !old.docx.is_file() || !old.json.is_file() {
            Some(NotMoved::Gone)
        } else {
            sidecar_pid(&old.json)
                .filter(|&p| p != old.meta.pid && p != me && files::pid_alive(p))
                .map(|pid| {
                    elsewhere(pid, self.runtime_dir.as_deref());
                    NotMoved::OpenElsewhere { pid }
                })
        };
        if let Some(lost) = lost {
            self.withdraw(lock.as_mut());
            return Err(lost);
        }
        let (docx, json) = files::autorecover_paths(&self.dir, &self.id);
        let meta = RecoverMeta {
            pid: me,
            ..old.meta.clone()
        };
        if let Err(e) = files::adopt_autorecover(&json, &meta) {
            let _ = std::fs::remove_file(&json);
            return Err(NotMoved::Failed(e));
        }
        let record = self.text_format.as_ref().and_then(|fmt| {
            files::write_text_record(&self.dir, &self.id, fmt)
                .map_err(|e| log::warn!("could not keep the text format: {e}"))
                .ok()
        });
        if let Err(e) = std::fs::rename(&old.docx, &docx) {
            let _ = std::fs::remove_file(&json);
            if let Some(record) = record {
                let _ = std::fs::remove_file(record);
            }
            if e.kind() != io::ErrorKind::NotFound {
                return Err(NotMoved::Failed(e));
            }
            self.withdraw(lock.as_mut());
            return Err(NotMoved::Gone);
        }
        let old_record = old.json.with_extension("textformat");
        for path in [&old.json, &old_record] {
            if let Err(e) = std::fs::remove_file(path)
                && e.kind() != io::ErrorKind::NotFound
            {
                log::warn!("could not remove {}: {e}", path.display());
            }
        }
        Ok(Claimed {
            id: self.id.clone(),
            docx,
            json,
        })
    }

    /// The lock again, to change what the claim recorded (`None` when it was not
    /// recorded, or another window hangs with the lock: the record then stays as it is,
    /// naming this window, which is still true of a claim that moved).
    fn relock(&self) -> Option<ClaimLock> {
        if !self.recorded {
            return None;
        }
        ClaimLock::acquire(&self.dir, LOCK_WAIT)
            .map_err(|e| {
                log::warn!(
                    "could not lock {}: {e}",
                    self.dir.join(CLAIMS_FILE).display()
                )
            })
            .ok()
    }

    /// Take this claim's records out of the claim file again, restoring what they
    /// replaced.
    fn withdraw(&self, lock: Option<&mut ClaimLock>) {
        let Some(lock) = lock else {
            return;
        };
        let me = std::process::id();
        let mut records = lock.records();
        records.retain(|r| !(r.to == self.id && r.pid == me));
        for r in &self.replaced {
            if !records.iter().any(|k| k.from == r.from) {
                records.push(r.clone());
            }
        }
        lock.store(&records);
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if !self.settled {
            self.settled = true;
            let mut lock = self.relock();
            self.withdraw(lock.as_mut());
        }
    }
}

/// Claim the Document Recovery entry `item` for this window. `runtime_dir` holds the
/// windows' sockets (`<pid>.sock`): a window that already has the entry is asked to come
/// to the front, from a thread of its own.
pub fn claim(item: &RecoverItem, runtime_dir: Option<&Path>) -> Claim {
    claim_within(item, runtime_dir, LOCK_WAIT)
}

/// [`claim`], waiting at most `wait` for the lock.
fn claim_within(item: &RecoverItem, runtime_dir: Option<&Path>, wait: Duration) -> Claim {
    let Some(dir) = item.json.parent().filter(|d| d.is_dir()) else {
        return Claim::Gone;
    };
    let claims = dir.join(CLAIMS_FILE);
    let mut lock = match ClaimLock::acquire(dir, wait) {
        Ok(lock) => Some(lock),
        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
            log::warn!("{} stayed locked by another window", claims.display());
            return Claim::Busy;
        }
        // Not usable at all (a read-only folder): the move is still atomic.
        Err(e) => {
            log::warn!("could not lock {}: {e}", claims.display());
            None
        }
    };
    let mut records = lock.as_ref().map(ClaimLock::records).unwrap_or_default();
    let me = std::process::id();
    let listing = files::find_recoverable(dir);
    let (current, ids) = match follow(dir, &records, &listing, &item.json) {
        Found::Offered { item, ids } => (item, ids),
        Found::Claimed { pid } if pid == me => return Claim::Gone,
        Found::Claimed { pid } | Found::InPlace { pid } => return elsewhere(pid, runtime_dir),
        Found::Gone => return Claim::Gone,
    };
    // Read while the snapshot is in place and the lock is held: a listing in another
    // window removes a text format whose snapshot has gone.
    let text_format = ids.last().and_then(|id| files::read_text_record(dir, id));
    let new_id = files::session_id();
    let mut replaced = Vec::new();
    let recorded = match &mut lock {
        Some(lock) => {
            let stamp = ProcessStamp::of(me);
            // Every record that leads to the entry leads to this window now.
            for r in &mut records {
                if ids.contains(&r.from) || (ids.contains(&r.to) && !r.owner_alive()) {
                    replaced.push(r.clone());
                    r.to.clone_from(&new_id);
                    r.pid = me;
                    r.stamp = stamp.clone();
                }
            }
            for from in &ids {
                if !records.iter().any(|r| &r.from == from) {
                    records.push(Record {
                        from: from.clone(),
                        to: new_id.clone(),
                        pid: me,
                        stamp: stamp.clone(),
                    });
                }
            }
            lock.store(&records)
        }
        None => false,
    };
    Claim::Mine(Pending {
        dir: dir.to_path_buf(),
        item: Box::new(current),
        id: new_id,
        replaced,
        recorded,
        text_format,
        runtime_dir: runtime_dir.map(Path::to_path_buf),
        settled: false,
    })
}

/// Where a listed entry is now ([`follow`]).
#[derive(Debug)]
enum Found {
    /// Opened, or being opened, in the running window `pid` (this one, possibly).
    Claimed { pid: u32 },
    /// Offered as `item`, reached through the snapshot ids `ids` (the listed one first,
    /// `item`'s last).
    Offered { item: RecoverItem, ids: Vec<String> },
    /// Taken over in place by window `pid` of an earlier version, which does not claim.
    InPlace { pid: u32 },
    /// Deleted, or opened in another window, saved and closed.
    Gone,
}

/// Follow the claim `records` from the entry whose sidecar is `json` to where it is now.
/// `listing` is what [`files::find_recoverable`] offers now. Lookup order: a claim whose
/// window still runs, then the entry itself if it is offered, then "moved to" records of
/// windows that ended (so a crash between a claim and its move cannot hide an entry).
fn follow(dir: &Path, records: &[Record], listing: &[RecoverItem], json: &Path) -> Found {
    let me = std::process::id();
    let mut json = json.to_path_buf();
    let mut ids: Vec<String> = Vec::new();
    for _ in 0..MAX_HOPS {
        let Some(id) = snapshot_id(&json) else {
            return Found::Gone;
        };
        let record = records.iter().find(|r| r.from == id);
        if let Some(r) = record.filter(|r| r.owner_alive()) {
            return Found::Claimed { pid: r.pid };
        }
        if let Some(current) = listing.iter().find(|i| i.json == json) {
            ids.push(id);
            return Found::Offered {
                item: current.clone(),
                ids,
            };
        }
        if let Some(r) = record {
            // The window that opened it has ended too: its own snapshot is the entry now.
            ids.push(id);
            json = files::autorecover_paths(dir, &r.to).1;
            continue;
        }
        // Still there but owned: a window of an earlier version took it over in place.
        if json.is_file()
            && json.with_extension("docx").is_file()
            && let Some(pid) = sidecar_pid(&json).filter(|&p| p != me && files::pid_alive(p))
        {
            return Found::InPlace { pid };
        }
        return Found::Gone;
    }
    Found::Gone
}

/// Delete the Document Recovery entry `item` (the pane's Delete), following the claim
/// records as [`claim`] does, under the claim lock.
pub fn delete(item: &RecoverItem) -> Deleted {
    delete_within(item, LOCK_WAIT)
}

/// [`delete`], waiting at most `wait` for the lock.
fn delete_within(item: &RecoverItem, wait: Duration) -> Deleted {
    let Some(dir) = item.json.parent().filter(|d| d.is_dir()) else {
        return Deleted::Gone;
    };
    let mut lock = match ClaimLock::acquire(dir, wait) {
        Ok(lock) => Some(lock),
        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
            log::warn!(
                "{} stayed locked by another window",
                dir.join(CLAIMS_FILE).display()
            );
            return Deleted::Busy;
        }
        Err(e) => {
            log::warn!("could not lock {}: {e}", dir.join(CLAIMS_FILE).display());
            None
        }
    };
    let records = lock.as_ref().map(ClaimLock::records).unwrap_or_default();
    let listing = files::find_recoverable(dir);
    let current = match follow(dir, &records, &listing, &item.json) {
        Found::Offered { item, .. } => item,
        // Opened in this window (from another entry that led to it): it is not deleted
        // from under the document, and there is nothing left to list.
        Found::Claimed { pid } if pid == std::process::id() => return Deleted::Gone,
        Found::Claimed { pid } | Found::InPlace { pid } => {
            return Deleted::OpenElsewhere { pid };
        }
        Found::Gone => return Deleted::Gone,
    };
    // The sidecar first: without it the snapshot is not offered.
    if let Err(e) = std::fs::remove_file(&current.json)
        && e.kind() != io::ErrorKind::NotFound
    {
        log::warn!("could not remove {}: {e}", current.json.display());
        return Deleted::Failed(e);
    }
    files::remove_autorecover(&current.docx, &current.json);
    if let Some(lock) = &mut lock {
        // Records that led to it lead nowhere now.
        let kept = lock.records();
        lock.store(&kept);
    }
    Deleted::Done
}

/// Where each of `items` (a pane's list) is now, or `None` when another window holds the
/// claim lock this moment (try again later; this never waits).
fn recheck(dir: &Path, items: &[RecoverItem]) -> Option<Vec<Found>> {
    if !dir.is_dir() {
        return Some(items.iter().map(|_| Found::Gone).collect());
    }
    let records = match ClaimLock::acquire(dir, Duration::ZERO) {
        Ok(lock) => lock.records(),
        Err(e) if e.kind() == io::ErrorKind::WouldBlock => return None,
        Err(_) => Vec::new(),
    };
    let listing = files::find_recoverable(dir);
    Some(
        items
            .iter()
            .map(|i| follow(dir, &records, &listing, &i.json))
            .collect(),
    )
}

/// Bring the rows of this window's Document Recovery pane up to date with what other
/// windows did since it was listed. Rows never move: an entry opened (or being opened) or
/// deleted elsewhere stays in its row and `marks` (one per row, `None` while the entry can
/// be opened) says so, and an entry whose window opened it and ended since shows that
/// window's snapshot in its row, to open again. The marks of this window's own Open and
/// Delete stay. `Some(true)` when a row changed, `None` when the rows could not be checked
/// this moment (another window held the claim lock).
pub(crate) fn refresh(host: &mut EditorHost, marks: &mut Vec<Option<Mark>>) -> Option<bool> {
    let Some(dir) = host.cfg.recovery_dir.clone() else {
        return Some(false);
    };
    if host.recovery.is_empty() {
        return Some(false);
    }
    marks.resize(host.recovery.len(), None);
    let found = recheck(&dir, &host.recovery)?;
    let me = std::process::id();
    let mut changed = false;
    for ((item, mark), found) in host.recovery.iter_mut().zip(marks.iter_mut()).zip(found) {
        if mark.is_some_and(Mark::is_final) {
            continue;
        }
        let now = match found {
            Found::Offered { item: current, .. } => {
                if *item != current {
                    *item = current;
                    changed = true;
                }
                None
            }
            Found::Claimed { pid } if pid == me => Some(Mark::Opened),
            Found::Claimed { .. } | Found::InPlace { .. } => Some(Mark::OpenedElsewhere),
            // Opened there, then saved and closed: still what the row said.
            Found::Gone if *mark == Some(Mark::OpenedElsewhere) => *mark,
            Found::Gone => Some(Mark::DeletedElsewhere),
        };
        if *mark != now {
            *mark = now;
            changed = true;
        }
    }
    Some(changed)
}

/// What [`pane`] last checked against: the AutoRecover folder's and the claim file's
/// modification times.
#[derive(Clone, Debug, PartialEq)]
struct Seen {
    folder: Option<SystemTime>,
    claims: Option<SystemTime>,
}

/// How long a pane trusts a check whose folder and claim file look unchanged (two
/// changes within one timestamp tick look like one).
const RECHECK_AFTER: Duration = Duration::from_secs(5);

fn seen(dir: &Path) -> Seen {
    let mtime = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    Seen {
        folder: mtime(dir),
        claims: mtime(&dir.join(CLAIMS_FILE)),
    }
}

/// [`refresh`], when the folder or the claim file changed since `last` (or
/// [`RECHECK_AFTER`] has passed): a couple of `stat` calls otherwise, so it can run
/// whenever the pane draws.
fn refresh_if_changed(
    host: &mut EditorHost,
    last: &mut Option<(Seen, Instant)>,
    marks: &mut Vec<Option<Mark>>,
) -> bool {
    let Some(dir) = host.cfg.recovery_dir.clone() else {
        return false;
    };
    let now = seen(&dir);
    if let Some((was, at)) = last
        && *was == now
        && at.elapsed() < RECHECK_AFTER
    {
        return false;
    }
    // Not checked while another window holds the lock: the next draw tries again.
    let changed = refresh(host, marks);
    if changed.is_some() {
        *last = Some((now, Instant::now()));
    }
    changed == Some(true)
}

/// The pane's Open: open `item` in this window if it is empty. What its row says from now
/// on ([`EditorHost::recover`]), or `None` when it can be opened again: it could not be
/// opened yet (another window held the claim lock) or not here (this window is not empty,
/// or the snapshot could not be read).
pub(crate) fn open_entry(host: &mut EditorHost, item: &RecoverItem) -> Option<Mark> {
    if !crate::host::DocumentHost::is_pristine(host) {
        host.say("Open recovered files in a new, empty window (File > New).");
        return None;
    }
    match host.recover(item) {
        Ok(mark) => mark,
        Err(e) => {
            host.say(format!(
                "Couldn't open {}: {e}",
                short_title(&item.meta.title)
            ));
            None
        }
    }
}

/// The pane's Delete for `item` ([`delete`]): what its row says from now on, or `None`
/// when nothing was deleted for now. The status bar says why whenever the entry was not
/// simply deleted.
pub(crate) fn delete_entry(host: &mut EditorHost, item: &RecoverItem) -> Option<Mark> {
    let got = delete(item);
    if let Some(note) = got.notice(&item.meta.title) {
        host.say(note);
    }
    got.mark()
}

/// A row button of the pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    Open,
    Delete,
}

/// A row of the pane as drawn (for tests): its entry, its buttons and their ids.
#[cfg(test)]
#[derive(Clone, Debug)]
struct Row {
    item: RecoverItem,
    open: Rect,
    delete: Rect,
    ids: [egui::Id; 2],
}

/// How often a pane that is shown is drawn again, and so looks at the folder and the claim
/// file (two `stat` calls when nothing changed): other windows' changes show in its rows
/// before the pointer gets there, in a window left alone too.
const POLL: Duration = Duration::from_millis(500);

/// Where the keyboard goes after a Delete from it (Word moves on to the next file).
#[derive(Clone, Copy, Debug)]
enum Focus {
    /// The Delete of this row.
    Delete(usize),
    /// Close: no entry is left to delete.
    Close,
}

/// What [`pane`] keeps from frame to frame (egui temp data under [`PANE_MEMORY`]).
#[derive(Clone, Default)]
struct PaneMemory {
    /// What the last check of other windows' changes compared against.
    seen: Option<(Seen, Instant)>,
    /// What became of each row's entry ([`refresh`]); `None` while it can be opened.
    marks: Vec<Option<Mark>>,
    focus: Option<Focus>,
    /// The rows and Close as last drawn.
    #[cfg(test)]
    rows: Vec<Row>,
    #[cfg(test)]
    close: Option<Rect>,
}

const PANE_MEMORY: &str = "axentra-word.recovery.pane";

/// Word's Document Recovery pane, docked at the left of the document area below the
/// ribbon and any message bar; times are local. Its rows stay where they are while it is
/// open, so a click acts on the entry drawn where it lands: an entry opened or deleted,
/// here or in another window, says so in its row, with its buttons disabled ([`Mark`]).
/// While it shows it is drawn twice a second ([`POLL`]) and brought up to date with other
/// windows' changes ([`refresh`]) when no pointer button is down.
pub(crate) fn pane(host: &mut EditorHost, ui: &mut egui::Ui, rect: Rect) {
    let ctx = ui.ctx().clone();
    let mem_id = egui::Id::new(PANE_MEMORY);
    let mut mem: PaneMemory = ctx.data(|d| d.get_temp(mem_id)).unwrap_or_default();
    let pointer_busy = ctx.input(|i| {
        let p = &i.pointer;
        p.any_down() || p.any_pressed() || p.any_released()
    });
    // Before drawing, so the rows show what is there now. Not while a button is down: a
    // press and its release act on the row as it was drawn.
    if !pointer_busy && refresh_if_changed(host, &mut mem.seen, &mut mem.marks) {
        ctx.request_repaint();
    }
    mem.marks.resize(host.recovery.len(), None);

    let visuals = ui.visuals().clone();
    let tokens = crate::theme::Tokens::for_dark(visuals.dark_mode);
    let painter = ui.painter().with_clip_rect(rect);
    painter.rect_filled(rect, 0.0, visuals.window_fill);
    painter.vline(
        rect.right() - 0.5,
        rect.y_range(),
        Stroke::new(1.0, visuals.widgets.noninteractive.bg_stroke.color),
    );
    let mut open = true;
    let mut pane = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("axentra-word.recovery")
            .max_rect(rect.shrink2(vec2(12.0, 10.0)))
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    pane.set_clip_rect(rect);
    pane.horizontal(|ui| {
        ui.label(egui::RichText::new("Document Recovery").font(crate::fonts::semibold(13.5)));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let close = ui
                .add(egui::Button::new("\u{2715}").frame(false))
                .on_hover_text("Close");
            // Frameless, so it shows the keyboard with a ring of its own.
            crate::ui_kit::focus_ring_if(ui, &close, close.rect, tokens);
            if close.clicked() {
                open = false;
            }
        });
    });
    pane.add_space(4.0);
    pane.label("Axentra Word has recovered the following files. Open the ones you want to keep.");
    pane.add_space(6.0);
    let list_height = (pane.available_height() - 40.0).max(60.0);
    #[cfg(test)]
    let mut rows: Vec<Row> = Vec::with_capacity(host.recovery.len());
    // The row clicked, its button, and whether from the keyboard.
    let mut action: Option<(usize, Act, bool)> = None;
    let focus = mem.focus.take();
    // The list takes the pane's height, so Close stays at the bottom (Word).
    egui::ScrollArea::vertical()
        .id_salt("axentra-word.recovery.list")
        .max_height(list_height)
        .auto_shrink([false, false])
        .show(&mut pane, |ui| {
            for (n, item) in host.recovery.iter().enumerate() {
                let mark = mem.marks[n];
                // Rows never move, so a row's place is its id.
                ui.push_id(n, |ui| {
                    ui.group(|ui| {
                        ui.set_width(ui.available_width());
                        let name = if item.meta.title.is_empty() {
                            "Document"
                        } else {
                            &item.meta.title
                        };
                        ui.strong(format!("{name} [AutoRecovered]"));
                        ui.small(format!(
                            "Saved {}",
                            crate::recent::describe_utc(&item.meta.saved_at)
                        ));
                        if let Some(p) = &item.meta.original_path {
                            ui.small(p.display().to_string());
                        }
                        ui.horizontal(|ui| {
                            let enabled = mark.is_none();
                            let open = ui.add_enabled(enabled, egui::Button::new("Open"));
                            let delete = ui.add_enabled(enabled, egui::Button::new("Delete"));
                            if let Some(mark) = mark {
                                // On the buttons' line, so the row keeps its height.
                                let text = egui::RichText::new(mark.label()).small().weak();
                                ui.add(egui::Label::new(text).truncate());
                            }
                            if matches!(focus, Some(Focus::Delete(f)) if f == n) {
                                delete.request_focus();
                            }
                            for (resp, act) in [(&open, Act::Open), (&delete, Act::Delete)] {
                                if resp.has_focus() {
                                    crate::ui_kit::mark_focus_shown(ui.ctx(), resp.id);
                                }
                                if resp.clicked_by(egui::PointerButton::Primary) {
                                    action = Some((n, act, false));
                                } else if resp.clicked() {
                                    action = Some((n, act, true));
                                }
                            }
                            #[cfg(test)]
                            rows.push(Row {
                                item: item.clone(),
                                open: open.interact_rect,
                                delete: delete.interact_rect,
                                ids: [open.id, delete.id],
                            });
                        });
                    });
                });
            }
        });
    pane.add_space(8.0);
    let close = pane.button("Close");
    if matches!(focus, Some(Focus::Close)) {
        close.request_focus();
    }
    if close.has_focus() {
        crate::ui_kit::mark_focus_shown(&ctx, close.id);
    }
    if close.clicked() {
        open = false;
    }

    if let Some((n, act, keyboard)) = action {
        let item = host.recovery[n].clone();
        let mark = match act {
            Act::Open => open_entry(host, &item),
            Act::Delete => delete_entry(host, &item),
        };
        if mark.is_some() {
            mem.marks[n] = mark;
            ctx.request_repaint();
            if keyboard && act == Act::Delete {
                // Its Delete is disabled now: on to the next entry's, else the one before.
                let free = |i: &usize| mem.marks[*i].is_none();
                let next = (n + 1..mem.marks.len())
                    .find(free)
                    .or_else(|| (0..n).rev().find(free));
                mem.focus = Some(next.map_or(Focus::Close, Focus::Delete));
            }
        }
    }
    if !open {
        // Rows go when the pane is opened again: only the entries still to be had.
        let mut kept = mem.marks.iter().map(Option::is_none);
        host.recovery.retain(|_| kept.next().unwrap_or(true));
        host.recovery_open = false;
        ctx.data_mut(|d| d.remove::<PaneMemory>(mem_id));
        return;
    }
    #[cfg(test)]
    {
        mem.rows = rows;
        mem.close = Some(close.interact_rect);
    }
    ctx.request_repaint_after(POLL);
    ctx.data_mut(|d| d.insert_temp(mem_id, mem));
}

fn elsewhere(pid: u32, runtime_dir: Option<&Path>) -> Claim {
    if let Some(runtime) = runtime_dir {
        bring_to_front(runtime.join(format!("{pid}.sock")));
    }
    Claim::OpenElsewhere { pid }
}

/// Ask the window listening on `socket` to come to the front ([`crate::instance`]'s
/// protocol), without waiting for it.
fn bring_to_front(socket: PathBuf) {
    let _ = std::thread::Builder::new()
        .name("recovery-focus".into())
        .spawn(move || {
            let request = crate::instance::Request {
                has: None,
                focus: true,
            };
            let Ok(mut line) = serde_json::to_string(&request) else {
                return;
            };
            line.push('\n');
            if let Ok(mut stream) = std::os::unix::net::UnixStream::connect(&socket) {
                let _ = stream.set_write_timeout(Some(Duration::from_millis(400)));
                let _ = stream.set_read_timeout(Some(Duration::from_millis(400)));
                if stream.write_all(line.as_bytes()).is_ok() {
                    let mut reply = [0u8; 64];
                    let _ = stream.read(&mut reply);
                }
            }
        });
}

/// `<id>` of `<dir>/<id>.json`.
fn snapshot_id(json: &Path) -> Option<String> {
    json.file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| valid_id(s))
        .map(str::to_owned)
}

/// An id that names a file in the AutoRecover folder and nothing else.
fn valid_id(id: &str) -> bool {
    !id.is_empty() && !id.starts_with('.') && !id.contains('/') && !id.contains('\0')
}

/// The window a sidecar names.
fn sidecar_pid(json: &Path) -> Option<u32> {
    let bytes = std::fs::read(json).ok().filter(|b| b.len() <= 64 * 1024)?;
    serde_json::from_slice::<RecoverMeta>(&bytes)
        .ok()
        .map(|m| m.pid)
}

/// The claim file, locked exclusively while this is alive.
struct ClaimLock {
    dir: PathBuf,
    file: File,
}

impl ClaimLock {
    /// Lock the claim file, waiting at most `wait` for another window's claim to finish
    /// (`ErrorKind::WouldBlock` after that).
    fn acquire(dir: &Path, wait: Duration) -> io::Result<Self> {
        use std::os::unix::fs::OpenOptionsExt as _;
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
            .open(dir.join(CLAIMS_FILE))?;
        let start = std::time::Instant::now();
        loop {
            // SAFETY: flock on a descriptor this function owns; the lock goes with it.
            if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                break;
            }
            let e = io::Error::last_os_error();
            match e.raw_os_error() {
                Some(libc::EWOULDBLOCK | libc::EINTR) if start.elapsed() < wait => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                _ => return Err(e),
            }
        }
        Ok(Self {
            dir: dir.to_path_buf(),
            file,
        })
    }

    /// The records still worth keeping: their window runs (it has the entry, or is
    /// opening it), or the snapshot they point to is still there (so an entry listed
    /// elsewhere can follow it). A damaged file reads as empty.
    fn records(&self) -> Vec<Record> {
        let mut text = String::new();
        let mut file = &self.file;
        if file.seek(io::SeekFrom::Start(0)).is_err()
            || file
                .take(MAX_CLAIMS_BYTES)
                .read_to_string(&mut text)
                .is_err()
        {
            return Vec::new();
        }
        let records: Vec<Record> = serde_json::from_str(&text).unwrap_or_default();
        records
            .into_iter()
            .filter(|r| valid_id(&r.from) && valid_id(&r.to))
            .filter(|r| r.owner_alive() || files::autorecover_paths(&self.dir, &r.to).1.is_file())
            .collect()
    }

    /// Replace the records; `false` when they could not be written.
    fn store(&mut self, records: &[Record]) -> bool {
        let Ok(text) = serde_json::to_vec_pretty(records) else {
            return false;
        };
        let r = self
            .file
            .set_len(0)
            .and_then(|()| self.file.seek(io::SeekFrom::Start(0)))
            .and_then(|_| self.file.write_all(&text));
        if let Err(e) = &r {
            log::warn!(
                "could not update {}: {e}",
                self.dir.join(CLAIMS_FILE).display()
            );
        }
        r.is_ok()
    }
}

impl Drop for ClaimLock {
    fn drop(&mut self) {
        // SAFETY: as in `acquire` (closing the file would release it too).
        unsafe { libc::flock(self.file.as_raw_fd(), libc::LOCK_UN) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::temp_dir;
    use eframe::egui::Pos2;
    use std::time::Instant;

    /// A pid that is never alive (above `pid_max`).
    const DEAD: u32 = i32::MAX as u32 - 17;

    fn crashed(dir: &Path, id: &str, text: &[u8]) -> RecoverItem {
        let meta = RecoverMeta {
            original_path: Some(PathBuf::from("/docs/Report.docx")),
            saved_at: "2026-10-22T08:00:00Z".into(),
            pid: DEAD,
            title: "Report".into(),
        };
        files::write_autorecover(dir, id, text, &meta).unwrap();
        files::find_recoverable(dir)
            .into_iter()
            .find(|i| i.json.file_stem().is_some_and(|s| s == id))
            .expect("offered")
    }

    fn json_names(dir: &Path) -> Vec<String> {
        names_ending(dir, ".json")
    }

    fn names_ending(dir: &Path, tail: &str) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.ends_with(tail))
            .collect();
        names.sort();
        names
    }

    /// Make the window a sidecar, a text-format record or every claim names a dead one,
    /// as it is once that window has ended.
    fn as_if_ended(path: &Path) {
        let mut v: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let end = |o: &mut serde_json::Map<String, serde_json::Value>| {
            o.insert("pid".into(), serde_json::json!(DEAD));
            o.remove("boot_id");
            o.remove("pid_start");
        };
        match &mut v {
            serde_json::Value::Array(records) => {
                records
                    .iter_mut()
                    .filter_map(serde_json::Value::as_object_mut)
                    .for_each(end);
            }
            serde_json::Value::Object(o) => end(o),
            _ => panic!("{}", path.display()),
        }
        std::fs::write(path, serde_json::to_vec(&v).unwrap()).unwrap();
    }

    /// Make every claim name window `pid`.
    fn set_claimer(dir: &Path, pid: u32) {
        let path = dir.join(CLAIMS_FILE);
        let mut records: Vec<Record> =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        for r in &mut records {
            r.pid = pid;
            r.stamp = ProcessStamp::of(pid);
        }
        std::fs::write(&path, serde_json::to_vec(&records).unwrap()).unwrap();
    }

    fn what(c: &Claim) -> String {
        match c {
            Claim::Mine(_) => "mine".into(),
            Claim::OpenElsewhere { pid } => format!("elsewhere {pid}"),
            Claim::Gone => "gone".into(),
            Claim::Busy => "busy".into(),
        }
    }

    fn froms_and_tos(dir: &Path) -> Vec<(String, String)> {
        let lock = ClaimLock::acquire(dir, LOCK_WAIT).unwrap();
        let mut v: Vec<(String, String)> =
            lock.records().into_iter().map(|r| (r.from, r.to)).collect();
        v.sort();
        v
    }

    fn commit(p: Pending) -> Claimed {
        match p.commit() {
            Ok(c) => c,
            Err(e) => panic!("not moved: {e:?}"),
        }
    }

    #[test]
    fn a_claim_moves_the_snapshot_to_a_fresh_id_owned_by_this_window() {
        let dir = temp_dir("recovery-claim");
        let item = crashed(&dir, "crashed-1", b"PK-snapshot");
        let Claim::Mine(pending) = claim(&item, None) else {
            panic!("not claimed");
        };
        assert_eq!(std::fs::read(pending.docx()).unwrap(), b"PK-snapshot");
        assert!(pending.text_format().is_none(), "not a text file");
        let claimed = commit(pending);
        assert_ne!(claimed.id, "crashed-1", "a fresh AutoRecover id");
        assert!(
            !item.docx.exists() && !item.json.exists(),
            "the old pair is gone"
        );
        assert_eq!(std::fs::read(&claimed.docx).unwrap(), b"PK-snapshot");
        let meta: RecoverMeta =
            serde_json::from_slice(&std::fs::read(&claimed.json).unwrap()).unwrap();
        assert_eq!(meta.pid, std::process::id());
        assert_eq!(meta.title, "Report");
        assert_eq!(
            meta.original_path.as_deref(),
            Some(Path::new("/docs/Report.docx"))
        );
        // Not offered while this window runs.
        assert!(files::find_recoverable(&dir).is_empty());
        assert_eq!(json_names(&dir), vec![format!("{}.json", claimed.id)]);
    }

    /// Two windows listed the same entry; the second Open must not get it too.
    #[test]
    fn an_entry_opened_in_one_window_is_not_opened_again_in_another() {
        let dir = temp_dir("recovery-twice");
        let item = crashed(&dir, "crashed-2", b"PK");
        let Claim::Mine(pending) = claim(&item, None) else {
            panic!("first claim");
        };
        let mine = commit(pending);
        // The claim record names this process, which already has it (its pane dropped
        // the entry when it opened it).
        assert!(matches!(claim(&item, None), Claim::Gone));
        // A record naming another live process: that window has it.
        let records = vec![Record {
            from: "crashed-2".into(),
            to: mine.id.clone(),
            pid: 1,
            stamp: ProcessStamp::of(1),
        }];
        std::fs::write(dir.join(CLAIMS_FILE), serde_json::to_vec(&records).unwrap()).unwrap();
        assert!(files::pid_alive(1));
        match claim(&item, None) {
            Claim::OpenElsewhere { pid } => assert_eq!(pid, 1),
            _ => panic!("pid 1 has it"),
        }
        assert_eq!(
            Claim::OpenElsewhere { pid: 1 }.notice("Report"),
            "Report is already open in another window."
        );
        // Still exactly one pair, the claimer's.
        assert_eq!(json_names(&dir), vec![format!("{}.json", mine.id)]);
    }

    /// A window that opened the entry and then crashed too: its own snapshot is offered,
    /// and an older listing of the first entry follows it.
    #[test]
    fn a_claim_follows_the_entry_to_a_window_that_ended_since() {
        let dir = temp_dir("recovery-follow");
        let item = crashed(&dir, "crashed-3", b"PK-first");
        let records = vec![Record {
            from: "crashed-3".into(),
            to: "second-window".into(),
            pid: DEAD,
            stamp: ProcessStamp::default(),
        }];
        // As the second window left things: its pair under its own id, the old one gone.
        crashed(&dir, "second-window", b"PK-second");
        files::remove_autorecover(&item.docx, &item.json);
        std::fs::write(dir.join(CLAIMS_FILE), serde_json::to_vec(&records).unwrap()).unwrap();
        let Claim::Mine(pending) = claim(&item, None) else {
            panic!("not followed");
        };
        assert_eq!(std::fs::read(pending.docx()).unwrap(), b"PK-second");
        let claimed = commit(pending);
        assert_eq!(std::fs::read(&claimed.docx).unwrap(), b"PK-second");
        assert_eq!(json_names(&dir), vec![format!("{}.json", claimed.id)]);
        // Both earlier ids now lead to this window.
        assert_eq!(
            froms_and_tos(&dir),
            vec![
                ("crashed-3".to_owned(), claimed.id.clone()),
                ("second-window".to_owned(), claimed.id.clone()),
            ]
        );
    }

    #[test]
    fn a_deleted_entry_is_gone() {
        let dir = temp_dir("recovery-gone");
        let item = crashed(&dir, "crashed-4", b"PK");
        files::remove_autorecover(&item.docx, &item.json);
        assert!(matches!(claim(&item, None), Claim::Gone));
        assert_eq!(
            Claim::Gone.notice(""),
            "Document was opened or deleted in another window."
        );
    }

    /// Nothing moves until the document has been read: a snapshot that does not open stays
    /// offered as it was, and the claim file says what it said before.
    #[test]
    fn a_dropped_claim_leaves_the_entry_as_it_was() {
        let dir = temp_dir("recovery-drop");
        let item = crashed(&dir, "crashed-5", b"not a docx");
        let Claim::Mine(pending) = claim(&item, None) else {
            panic!("claim");
        };
        assert_eq!(froms_and_tos(&dir).len(), 1, "claimed while it is read");
        drop(pending);
        assert_eq!(files::find_recoverable(&dir), vec![item.clone()]);
        assert_eq!(froms_and_tos(&dir), vec![], "the claim was withdrawn");
        assert!(matches!(claim(&item, None), Claim::Mine(_)));

        // A followed entry: the record that led to it is put back as it was.
        let dir = temp_dir("recovery-drop-follow");
        let first = crashed(&dir, "first", b"PK");
        crashed(&dir, "later", b"not a docx either");
        files::remove_autorecover(&first.docx, &first.json);
        let before = vec![Record {
            from: "first".into(),
            to: "later".into(),
            pid: DEAD,
            stamp: ProcessStamp::default(),
        }];
        std::fs::write(dir.join(CLAIMS_FILE), serde_json::to_vec(&before).unwrap()).unwrap();
        let Claim::Mine(pending) = claim(&first, None) else {
            panic!("followed");
        };
        drop(pending);
        let lock = ClaimLock::acquire(&dir, LOCK_WAIT).unwrap();
        assert_eq!(lock.records(), before);
    }

    /// The claim used to hold the lock while the window read the whole document; a second
    /// window clicking Open then waited 5 s on its UI thread, went ahead without the lock
    /// and opened the entry too. Now the second window is told at once that the first one
    /// has it, while the first still reads it, and the first then moves it.
    #[test]
    fn a_window_still_reading_the_snapshot_already_has_it() {
        const CHILD: &str = "AXENTRA_WORD_RECOVERY_HOLD_CHILD";
        if let Ok(json) = std::env::var(CHILD) {
            let json = PathBuf::from(json);
            let item = RecoverItem {
                docx: json.with_extension("docx"),
                json: json.clone(),
                meta: RecoverMeta::default(),
            };
            let Claim::Mine(pending) = claim(&item, None) else {
                put(&json.with_file_name("held"), "not claimed");
                return;
            };
            put(&json.with_file_name("held"), "claimed");
            // "Reading the document" until the parent has tried too.
            wait_for_file(&json.with_file_name("read"));
            let got = match pending.commit() {
                Ok(c) => format!("mine {}", c.id),
                Err(e) => format!("not moved {e:?}"),
            };
            put(&json.with_file_name("committed"), &got);
            wait_for_file(&json.with_file_name("done"));
            return;
        }
        let dir = temp_dir("recovery-hold");
        let item = crashed(&dir, "crashed-7", b"PK");
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "recovery::tests::a_window_still_reading_the_snapshot_already_has_it",
                "--exact",
                "--test-threads=1",
            ])
            .env(CHILD, &item.json)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("child test process");
        wait_for_file(&dir.join("held"));
        assert_eq!(std::fs::read(dir.join("held")).unwrap(), b"claimed");
        let t = Instant::now();
        let second = what(&claim(&item, None));
        let waited = t.elapsed();
        std::fs::write(dir.join("read"), b"").unwrap();
        wait_for_file(&dir.join("committed"));
        let committed = std::fs::read_to_string(dir.join("committed")).unwrap();
        std::fs::write(dir.join("done"), b"").unwrap();
        let _ = child.wait();
        assert_eq!(second, format!("elsewhere {}", child.id()));
        assert!(waited < Duration::from_secs(1), "waited {waited:?}");
        let id = committed
            .strip_prefix("mine ")
            .unwrap_or_else(|| panic!("{committed}"));
        assert_eq!(json_names(&dir), vec![format!("{id}.json")]);
    }

    /// A window that keeps the claim file locked (it hangs) makes a claim give up after a
    /// while without claiming anything, rather than go ahead without the lock.
    #[test]
    fn a_claim_file_locked_too_long_claims_nothing() {
        let dir = temp_dir("recovery-busy");
        let item = crashed(&dir, "crashed-8", b"PK");
        let held = ClaimLock::acquire(&dir, LOCK_WAIT).unwrap();
        let t = Instant::now();
        let got = claim_within(&item, None, Duration::from_millis(150));
        assert!(matches!(got, Claim::Busy), "{}", what(&got));
        assert!(t.elapsed() < Duration::from_secs(2));
        assert_eq!(
            Claim::Busy.notice("Report"),
            "Couldn't open Report yet. Try again in a moment."
        );
        assert_eq!(files::find_recoverable(&dir), vec![item.clone()]);
        drop(held);
        let Claim::Mine(p) = claim(&item, None) else {
            panic!("free again");
        };
        commit(p);
    }

    /// A host whose Document Recovery pane lists the snapshots in `ar`.
    fn pane_host(dir: &Path, ar: &Path) -> crate::engine::EditorHost {
        let mut cfg = crate::engine::HostConfig::headless(dir.join("run"));
        cfg.recovery_dir = Some(ar.to_path_buf());
        cfg.autorecover_folder = Some(ar.to_path_buf());
        crate::engine::EditorHost::new(cfg)
    }

    /// A crashed window's snapshot of a real document titled `title`, saved in the same
    /// second as the others (as at logout).
    fn crashed_doc(ar: &Path, id: &str, title: &str) -> RecoverItem {
        let bytes = aw_docx::write_docx(&aw_model::testing::doc_with_paragraphs(&[title])).unwrap();
        let meta = RecoverMeta {
            original_path: None,
            saved_at: "2026-10-22T07:30:37Z".into(),
            pid: DEAD,
            title: title.into(),
        };
        files::write_autorecover(ar, id, &bytes, &meta).unwrap();
        let (docx, json) = files::autorecover_paths(ar, id);
        RecoverItem { docx, json, meta }
    }

    fn titles(host: &crate::engine::EditorHost) -> Vec<String> {
        host.recovery.iter().map(|i| i.meta.title.clone()).collect()
    }

    fn note(host: &crate::engine::EditorHost) -> Option<String> {
        host.message.as_ref().map(|(m, _)| m.clone())
    }

    /// The pane's Open on its entry `i`: what its row says then.
    fn open_at(host: &mut crate::engine::EditorHost, i: usize) -> Option<Mark> {
        let item = host.recovery[i].clone();
        open_entry(host, &item)
    }

    /// The pane's Delete on its entry `i`: what its row says then.
    fn delete_at(host: &mut crate::engine::EditorHost, i: usize) -> Option<Mark> {
        let item = host.recovery[i].clone();
        delete_entry(host, &item)
    }

    /// The window says so and keeps the entry in its Document Recovery pane, exactly where
    /// it was: it used to go back below every entry saved in the same second, so the Open
    /// button under the pointer then opened a different document.
    #[test]
    fn a_busy_claim_keeps_the_entry_in_the_pane() {
        use crate::host::DocumentHost as _;
        let dir = temp_dir("recovery-busy-host");
        let ar = dir.join("autorecover");
        std::fs::create_dir_all(&ar).unwrap();
        for (id, title) in [("p1", "P1"), ("v", "V"), ("x", "X"), ("z", "Z")] {
            crashed_doc(&ar, id, title);
        }
        let mut host = pane_host(&dir, &ar);
        let listed = host.recovery.clone();
        assert_eq!(listed.len(), 4);
        for i in [0, 1, 3] {
            let held = ClaimLock::acquire(&ar, LOCK_WAIT).unwrap();
            assert_eq!(open_at(&mut host, i), None, "it can be opened again");
            drop(held);
            assert_eq!(host.recovery, listed, "entry {i} moved");
            assert!(host.recovery_open);
            let busy = Claim::Busy.notice(&listed[i].meta.title);
            assert_eq!(note(&host), Some(busy));
            assert!(!host.title().contains("(Recovered)"));
        }
        // The same button again, once the lock is free: the same document opens, and its
        // row stays where it is.
        assert_eq!(open_at(&mut host, 1), Some(Mark::Opened));
        assert_eq!(
            host.title(),
            format!("{} (Recovered)", listed[1].meta.title)
        );
        assert_eq!(host.recovery, listed);
    }

    /// A document that cannot be read stays listed too (it can still be deleted), and the
    /// claim is withdrawn.
    #[test]
    fn an_entry_that_cannot_be_read_stays_in_the_pane() {
        let dir = temp_dir("recovery-unreadable");
        let ar = dir.join("autorecover");
        std::fs::create_dir_all(&ar).unwrap();
        crashed_doc(&ar, "good", "Good");
        crashed(&ar, "bad", b"not a docx");
        let mut host = pane_host(&dir, &ar);
        let listed = host.recovery.clone();
        let bad = listed
            .iter()
            .position(|i| i.json.ends_with("bad.json"))
            .unwrap();
        assert_eq!(open_at(&mut host, bad), None);
        assert_eq!(host.recovery, listed);
        assert!(
            note(&host).is_some_and(|n| n.starts_with("Couldn't open Report: ")),
            "{:?}",
            note(&host)
        );
        assert_eq!(froms_and_tos(&ar), vec![]);
        assert_eq!(delete_at(&mut host, bad), Some(Mark::Deleted));
        assert_eq!(host.recovery, listed, "the row stays, marked");
        assert_eq!(files::find_recoverable(&ar).len(), 1);
    }

    /// A window of an earlier version, which knows nothing of claims, took the snapshot
    /// over in place (or deleted it) while this one read it: it is not opened twice.
    #[test]
    fn a_snapshot_taken_meanwhile_by_a_window_that_does_not_claim_is_not_moved() {
        let dir = temp_dir("recovery-lost");
        let item = crashed(&dir, "crashed-9", b"PK");
        let Claim::Mine(p) = claim(&item, None) else {
            panic!("claim");
        };
        files::adopt_autorecover(
            &item.json,
            &RecoverMeta {
                pid: 1,
                ..item.meta.clone()
            },
        )
        .unwrap();
        match p.commit() {
            Err(e @ NotMoved::OpenElsewhere { pid: 1 }) => assert_eq!(
                e.notice("Report"),
                "Report is already open in another window."
            ),
            _ => panic!("moved from under the other window"),
        }
        assert_eq!(json_names(&dir), vec!["crashed-9.json".to_owned()]);
        assert_eq!(std::fs::read(&item.docx).unwrap(), b"PK");
        assert_eq!(froms_and_tos(&dir), vec![], "the claim was withdrawn");

        let item = crashed(&dir, "crashed-10", b"PK");
        let Claim::Mine(p) = claim(&item, None) else {
            panic!("claim");
        };
        files::remove_autorecover(&item.docx, &item.json);
        assert!(matches!(p.commit(), Err(NotMoved::Gone)));
    }

    /// A snapshot that cannot be moved (here: a folder that became read-only) still opens,
    /// under the window's own id; other windows are told this one has it, and it stays
    /// where it was for the next start.
    #[test]
    fn a_snapshot_that_cannot_move_stays_claimed_while_the_window_runs() {
        use std::os::unix::fs::PermissionsExt as _;
        // SAFETY: geteuid has no preconditions.
        if unsafe { libc::geteuid() } == 0 {
            eprintln!("skipped: root writes into read-only folders");
            return;
        }
        let dir = temp_dir("recovery-read-only");
        let item = crashed(&dir, "crashed-13", b"PK");
        let Claim::Mine(p) = claim(&item, None) else {
            panic!("claim");
        };
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        let got = p.commit();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(matches!(got, Err(NotMoved::Failed(_))), "{got:?}");
        assert_eq!(json_names(&dir), vec!["crashed-13.json".to_owned()]);
        assert_eq!(files::find_recoverable(&dir), vec![item.clone()]);
        set_claimer(&dir, 1);
        assert_eq!(what(&claim(&item, None)), "elsewhere 1");
    }

    /// A text file's format is kept beside its snapshot. It used to be read after the
    /// snapshot had moved, and any listing in another window in between (a window
    /// starting) removed it as a record without a snapshot: the document came back as
    /// UTF-8 with LF line ends.
    #[test]
    fn a_text_format_moves_with_its_snapshot() {
        let dir = temp_dir("recovery-textformat");
        let item = crashed(&dir, "crashed-11", b"PK");
        let fmt = files::detect_text_format(b"caf\xe9 line\r\nsecond line\r\n");
        assert_eq!(fmt.line_end, files::LineEnd::CrLf);
        let record = files::write_text_record(&dir, "crashed-11", &fmt).unwrap();
        as_if_ended(&record);
        let Claim::Mine(p) = claim(&item, None) else {
            panic!("claim");
        };
        assert_eq!(p.text_format(), Some(&fmt));
        // Another window starts while this one reads the snapshot (it lists the entry,
        // and is told this window has it), and again after.
        assert_eq!(files::find_recoverable(&dir).len(), 1);
        assert!(
            matches!(claim(&item, None), Claim::Gone),
            "this window has it"
        );
        let claimed = commit(p);
        assert!(files::find_recoverable(&dir).is_empty());
        assert_eq!(files::read_text_record(&dir, &claimed.id), Some(fmt));
        assert_eq!(
            names_ending(&dir, ".textformat"),
            vec![format!("{}.textformat", claimed.id)]
        );
    }

    /// The same through the window: Document Recovery opens a crashed window's text file
    /// while other windows keep listing the folder.
    #[test]
    fn a_recovered_text_file_keeps_its_format_while_other_windows_list_the_folder() {
        use crate::host::DocumentHost as _;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        let dir = temp_dir("recovery-textformat-host");
        let ar = dir.join("autorecover");
        let snapshot =
            aw_docx::write_docx(&aw_model::testing::doc_with_paragraphs(&["caf\u{e9} EDIT"]))
                .unwrap();
        let fmt = files::detect_text_format(b"caf\xe9 line\r\n");
        std::fs::create_dir_all(&ar).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let lister = {
            let (stop, ar) = (stop.clone(), ar.clone());
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    let _ = files::find_recoverable(&ar);
                }
            })
        };
        let mut lost = Vec::new();
        for n in 0..10 {
            let id = format!("crashed-text-{n}");
            let meta = RecoverMeta {
                original_path: Some(dir.join("rec.txt")),
                saved_at: "2026-10-22T08:00:00Z".into(),
                pid: DEAD,
                title: "rec".into(),
            };
            files::write_autorecover(&ar, &id, &snapshot, &meta).unwrap();
            as_if_ended(&files::write_text_record(&ar, &id, &fmt).unwrap());
            let (docx, json) = files::autorecover_paths(&ar, &id);
            let item = RecoverItem { docx, json, meta };
            let mut cfg = crate::engine::HostConfig::headless(dir.join("run"));
            cfg.recovery_dir = Some(ar.clone());
            cfg.autorecover_folder = Some(ar.clone());
            let mut host = crate::engine::EditorHost::new(cfg);
            host.recover(&item).unwrap();
            assert_eq!(host.title(), "rec (Recovered)");
            if host.file_format() != crate::command::SaveFormat::Txt {
                lost.push(n);
            }
        }
        stop.store(true, Ordering::Relaxed);
        lister.join().unwrap();
        assert!(lost.is_empty(), "text format lost in recoveries {lost:?}");
    }

    /// An entry that moved twice (opened in window A, which ended; followed from an older
    /// listing by window B, which ended too) and is then opened from B's snapshot: every
    /// older listing still leads to the window that has it. The records of the first moves
    /// used to be dropped, so those listings said the document was no longer there.
    #[test]
    fn every_older_listing_finds_the_window_after_the_entry_moved_twice() {
        let dir = temp_dir("recovery-two-moves");
        let x0 = crashed(&dir, "x0", b"PK");
        let end_all = |dir: &Path| {
            for n in json_names(dir) {
                as_if_ended(&dir.join(n));
            }
            as_if_ended(&dir.join(CLAIMS_FILE));
        };
        // Window A opens x0 and ends.
        let Claim::Mine(p) = claim(&x0, None) else {
            panic!("A")
        };
        let xa = commit(p);
        end_all(&dir);
        // Window B, still listing x0, follows it to A's snapshot, and ends.
        let Claim::Mine(p) = claim(&x0, None) else {
            panic!("B")
        };
        let xb = commit(p);
        end_all(&dir);
        // Window C started after B ended: it lists B's snapshot and opens it.
        let xb_item = files::find_recoverable(&dir).pop().expect("B's snapshot");
        assert_eq!(xb_item.json, xb.json);
        let Claim::Mine(p) = claim(&xb_item, None) else {
            panic!("C")
        };
        let xc = commit(p);
        let mut expected = vec![
            (xa.id.clone(), xc.id.clone()),
            (xb.id.clone(), xc.id.clone()),
            ("x0".to_owned(), xc.id.clone()),
        ];
        expected.sort();
        assert_eq!(froms_and_tos(&dir), expected);
        // C is another running window (pid 1) for the windows that still list them.
        set_claimer(&dir, 1);
        let xa_item = RecoverItem {
            docx: xa.docx.clone(),
            json: xa.json.clone(),
            meta: RecoverMeta::default(),
        };
        for listed in [&x0, &xa_item, &xb_item] {
            assert_eq!(what(&claim(listed, None)), "elsewhere 1", "{listed:?}");
        }
    }

    /// The notes fit the status bar beside the page and word counts (about 70 characters
    /// at 1280 pixels): the point comes first and a long title is cut.
    #[test]
    fn recovery_notes_are_short_enough_for_the_status_bar() {
        let long = "Quarterly report for the regional sales team (final draft)";
        assert_eq!(short_title(long), "Quarterly report for th\u{2026}");
        assert_eq!(short_title(long).chars().count(), NOTE_TITLE_CHARS);
        assert_eq!(short_title("  Notes "), "Notes");
        assert_eq!(short_title(""), "Document");
        let exactly = "x".repeat(NOTE_TITLE_CHARS);
        assert_eq!(short_title(&exactly), exactly);
        let e = || io::Error::from(io::ErrorKind::PermissionDenied);
        let notes = [
            Claim::OpenElsewhere { pid: 1 }.notice(long),
            Claim::Gone.notice(long),
            Claim::Busy.notice(long),
            Deleted::OpenElsewhere { pid: 1 }.notice(long).unwrap(),
            Deleted::Busy.notice(long).unwrap(),
        ];
        for n in &notes {
            assert!(n.chars().count() <= 70, "{n} ({} chars)", n.chars().count());
            assert!(n.contains("Quarterly report for th\u{2026}"), "{n}");
        }
        assert_eq!(
            Claim::Busy.notice("P1-legacy-pid1"),
            "Couldn't open P1-legacy-pid1 yet. Try again in a moment."
        );
        assert_eq!(
            Claim::Gone.notice("Document1"),
            "Document1 was opened or deleted in another window."
        );
        assert_eq!(
            Deleted::OpenElsewhere { pid: 1 }
                .notice("Document2")
                .unwrap(),
            "Not deleted: Document2 is open in another window."
        );
        assert!(Deleted::Failed(e()).notice("Document2").is_some());
        assert_eq!(Deleted::Done.notice("Document2"), None);
        assert_eq!(Deleted::Gone.notice("Document2"), None);
    }

    /// Delete in a pane that still lists an entry another window opened since used to
    /// remove the files listed at start (gone by then): nothing was deleted, nothing was
    /// said, and the next start offered the document again. Delete follows the claims as
    /// Open does.
    #[test]
    fn delete_in_a_stale_pane_follows_the_claims() {
        let dir = temp_dir("recovery-stale-delete");
        let ar = dir.join("autorecover");
        std::fs::create_dir_all(&ar).unwrap();
        crashed_doc(&ar, "b0", "Document2");
        crashed_doc(&ar, "other", "Document9");
        // Window E lists both.
        let mut e = pane_host(&dir, &ar);
        let b0_at = e
            .recovery
            .iter()
            .position(|i| i.json.ends_with("b0.json"))
            .unwrap();
        let b0 = e.recovery[b0_at].clone();
        // Window F opens Document2 (moving it to F's id) and is ended by SIGTERM, which
        // writes its last snapshot there.
        let Claim::Mine(p) = claim(&b0, None) else {
            panic!("F")
        };
        let f1 = commit(p);
        as_if_ended(&f1.json);
        as_if_ended(&ar.join(CLAIMS_FILE));
        // E clicks Delete on Document2: F's snapshot (what Open would open) goes.
        assert_eq!(delete_at(&mut e, b0_at), Some(Mark::Deleted));
        assert_eq!(note(&e), None, "deleted, as asked");
        assert_eq!(e.recovery.len(), 2, "its row stays, marked");
        assert!(!f1.docx.exists() && !f1.json.exists());
        // Window G, started after, offers only the other document.
        let g = pane_host(&dir, &ar);
        assert_eq!(titles(&g), vec!["Document9".to_owned()]);
        assert_eq!(froms_and_tos(&ar), vec![], "no record leads anywhere now");

        // Opened in a window that still runs: not deleted, and the pane says so.
        let other_at = e
            .recovery
            .iter()
            .position(|i| i.json.ends_with("other.json"))
            .unwrap();
        let other = e.recovery[other_at].clone();
        let Claim::Mine(p) = claim(&other, None) else {
            panic!("H")
        };
        let h1 = commit(p);
        set_claimer(&ar, 1);
        files::adopt_autorecover(
            &h1.json,
            &RecoverMeta {
                pid: 1,
                ..other.meta.clone()
            },
        )
        .unwrap();
        assert_eq!(delete_at(&mut e, other_at), Some(Mark::OpenedElsewhere));
        assert_eq!(
            note(&e).as_deref(),
            Some("Not deleted: Document9 is open in another window.")
        );
        assert_eq!(e.recovery.len(), 2, "its row stays, marked");
        assert!(
            h1.docx.is_file() && h1.json.is_file(),
            "H's snapshot is kept"
        );
    }

    /// Delete while another window holds the claim lock deletes nothing and leaves the
    /// entry as it was, to delete again; one deleted elsewhere is marked so.
    #[test]
    fn delete_waits_for_the_claim_lock_and_keeps_the_entry_in_place() {
        let dir = temp_dir("recovery-delete-busy");
        let ar = dir.join("autorecover");
        std::fs::create_dir_all(&ar).unwrap();
        for (id, title) in [("a", "A"), ("b", "B"), ("c", "C")] {
            crashed_doc(&ar, id, title);
        }
        let mut host = pane_host(&dir, &ar);
        let listed = host.recovery.clone();
        let held = ClaimLock::acquire(&ar, LOCK_WAIT).unwrap();
        let t = Instant::now();
        assert!(matches!(
            delete_within(&listed[0], Duration::from_millis(100)),
            Deleted::Busy
        ));
        assert!(t.elapsed() < Duration::from_secs(1));
        assert_eq!(delete_at(&mut host, 1), None, "it can be deleted again");
        drop(held);
        assert_eq!(host.recovery, listed, "nothing moved");
        assert_eq!(
            note(&host),
            Some(format!(
                "Couldn't delete {} yet. Try again in a moment.",
                listed[1].meta.title
            ))
        );
        assert_eq!(files::find_recoverable(&ar).len(), 3, "nothing deleted");
        // Deleted in another window meanwhile.
        files::remove_autorecover(&listed[2].docx, &listed[2].json);
        host.message = None;
        assert_eq!(delete_at(&mut host, 2), Some(Mark::DeletedElsewhere));
        assert_eq!(note(&host), None);
        // And a plain Delete. The rows stay.
        assert_eq!(delete_at(&mut host, 0), Some(Mark::Deleted));
        assert_eq!(host.recovery, listed);
        assert_eq!(files::find_recoverable(&ar), listed[1..2].to_vec());
    }

    /// Other windows' panes mark an entry once a window claims it (while it still reads
    /// it, too) or deletes it, in its row, and show the later snapshot of one that moved to
    /// a window that has ended since, to open again. No row moves, and this window's own
    /// marks stay.
    #[test]
    fn panes_mark_entries_opened_or_deleted_in_other_windows() {
        use Mark::{Deleted, DeletedElsewhere, OpenedElsewhere};
        let dir = temp_dir("recovery-prune");
        let ar = dir.join("autorecover");
        std::fs::create_dir_all(&ar).unwrap();
        for (id, title) in [("a", "A"), ("b", "B"), ("c", "C"), ("d", "D"), ("e", "E")] {
            crashed_doc(&ar, id, title);
        }
        let mut host = pane_host(&dir, &ar);
        let listed = host.recovery.clone();
        let (mut last, mut marks) = (None, Vec::new());
        assert!(
            !refresh_if_changed(&mut host, &mut last, &mut marks),
            "nothing changed"
        );
        assert!(last.is_some());
        assert_eq!(marks, vec![None; 5]);
        // Another window (pid 1) claims the second entry: still reading it.
        let Claim::Mine(p) = claim(&listed[1], None) else {
            panic!("claim")
        };
        set_claimer(&ar, 1);
        assert!(refresh_if_changed(&mut host, &mut last, &mut marks));
        assert_eq!(host.recovery, listed, "no row moved");
        let mut want = vec![None, Some(OpenedElsewhere), None, None, None];
        assert_eq!(marks, want);
        std::mem::forget(p); // that window keeps its claim
        // The claim lock held: the rows stay as they are and the next draw checks again.
        let held = ClaimLock::acquire(&ar, LOCK_WAIT).unwrap();
        files::remove_autorecover(&listed[3].docx, &listed[3].json);
        assert_eq!(refresh(&mut host, &mut marks), None);
        assert!(!refresh_if_changed(&mut host, &mut last, &mut marks));
        assert_eq!(marks, want);
        drop(held);
        // Deleted elsewhere: marked so on the next draw.
        assert!(refresh_if_changed(&mut host, &mut last, &mut marks));
        want[3] = Some(DeletedElsewhere);
        assert_eq!(marks, want);
        // Deleted here: no later check changes that.
        marks[4] = delete_at(&mut host, 4);
        want[4] = Some(Deleted);
        assert_eq!(marks, want);
        assert_eq!(refresh(&mut host, &mut marks), Some(false));
        assert_eq!(marks, want);
        // The window that has the second one saves it and closes: it was opened there.
        let records: Vec<Record> =
            serde_json::from_slice(&std::fs::read(ar.join(CLAIMS_FILE)).unwrap()).unwrap();
        let ended: Vec<Record> = records
            .into_iter()
            .map(|mut r| {
                r.pid = DEAD;
                r.stamp = ProcessStamp::default();
                r
            })
            .collect();
        std::fs::write(ar.join(CLAIMS_FILE), serde_json::to_vec(&ended).unwrap()).unwrap();
        files::remove_autorecover(&listed[1].docx, &listed[1].json);
        assert_eq!(refresh(&mut host, &mut marks), Some(false));
        assert_eq!(marks, want, "still opened in another window");
        // The first entry is opened in a window that ends: its snapshot takes the row.
        let Claim::Mine(p) = claim(&listed[0], None) else {
            panic!("claim")
        };
        let moved = commit(p);
        as_if_ended(&moved.json);
        let claims: Vec<Record> =
            serde_json::from_slice(&std::fs::read(ar.join(CLAIMS_FILE)).unwrap()).unwrap();
        let mine: Vec<Record> = claims
            .into_iter()
            .map(|mut r| {
                if r.to == moved.id {
                    r.pid = DEAD;
                    r.stamp = ProcessStamp::default();
                }
                r
            })
            .collect();
        std::fs::write(ar.join(CLAIMS_FILE), serde_json::to_vec(&mine).unwrap()).unwrap();
        assert_eq!(refresh(&mut host, &mut marks), Some(true));
        assert_eq!(host.recovery[0].json, moved.json);
        assert_eq!(host.recovery[1..], listed[1..]);
        assert_eq!(marks, want, "it can be opened again");
        assert_eq!(refresh(&mut host, &mut marks), Some(false));
    }

    /// The Document Recovery pane alone in an egui window, driven by pointer and key
    /// events on a clock the test sets.
    struct PaneShell {
        ctx: egui::Context,
        host: crate::engine::EditorHost,
        time: f64,
        pointer: Pos2,
        /// When the last frame asked to be drawn again.
        repaint_after: Duration,
    }

    impl PaneShell {
        fn new(host: crate::engine::EditorHost) -> Self {
            let ctx = egui::Context::default();
            crate::fonts::install(&ctx);
            let mut s = Self {
                ctx,
                host,
                time: 10.0,
                pointer: Pos2::new(700.0, 600.0),
                repaint_after: Duration::MAX,
            };
            s.frame(vec![]);
            s.frame(vec![]);
            s
        }

        fn frame(&mut self, events: Vec<egui::Event>) {
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900.0, 700.0))),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let host = &mut self.host;
            let mut full = self.ctx.run_ui(raw, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    if host.recovery_open && !host.recovery.is_empty() {
                        let rect = Rect::from_min_size(egui::pos2(0.0, 40.0), vec2(300.0, 640.0));
                        pane(host, ui, rect);
                    }
                });
            });
            full.textures_delta.clear();
            self.repaint_after = full
                .viewport_output
                .get(&egui::ViewportId::ROOT)
                .map_or(Duration::MAX, |v| v.repaint_delay);
            self.time += 1.0 / 60.0;
        }

        /// Let `secs` pass, with a frame at the end.
        fn wait(&mut self, secs: f64) {
            self.time += secs;
            self.frame(vec![]);
        }

        fn memory(&self) -> PaneMemory {
            self.ctx
                .data(|d| d.get_temp(egui::Id::new(PANE_MEMORY)))
                .expect("the pane was drawn")
        }

        fn row(&self, title: &str) -> Row {
            self.memory()
                .rows
                .into_iter()
                .find(|r| r.item.meta.title == title)
                .unwrap_or_else(|| panic!("{title} is not listed"))
        }

        /// The middle of `title`'s Open or Delete, as last drawn.
        fn button(&self, title: &str, act: Act) -> Pos2 {
            let row = self.row(title);
            let r = if act == Act::Open {
                row.open
            } else {
                row.delete
            };
            r.center()
        }

        fn move_to(&mut self, at: Pos2) {
            self.pointer = at;
            self.frame(vec![egui::Event::PointerMoved(at)]);
        }

        fn button_event(&self, pressed: bool) -> egui::Event {
            egui::Event::PointerButton {
                pos: self.pointer,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            }
        }

        fn press(&mut self) {
            let e = self.button_event(true);
            self.frame(vec![e]);
        }

        fn release(&mut self) {
            let e = self.button_event(false);
            self.frame(vec![e]);
        }

        /// A click where the pointer is, down and up within one frame (as xdotool's).
        fn click(&mut self) {
            let (down, up) = (self.button_event(true), self.button_event(false));
            self.frame(vec![down, up]);
        }

        fn key(&mut self, key: egui::Key) {
            self.frame(vec![egui::Event::Key {
                key,
                physical_key: Some(key),
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }]);
            self.frame(vec![]);
        }

        fn focused(&self) -> Option<egui::Id> {
            self.ctx.memory(|m| m.focused())
        }
    }

    /// Three crashed windows' snapshots, saved in one second, listed in a pristine window;
    /// their titles in the pane's order.
    fn three_entries(name: &str) -> (PathBuf, PaneShell, Vec<String>) {
        let dir = temp_dir(name);
        let ar = dir.join("autorecover");
        std::fs::create_dir_all(&ar).unwrap();
        for (id, title) in [("aaa", "Alpha"), ("bbb", "Bravo"), ("ccc", "Charlie")] {
            crashed_doc(&ar, id, title);
        }
        let shell = PaneShell::new(pane_host(&dir, &ar));
        let order = titles(&shell.host);
        assert_eq!(order.len(), 3);
        (ar, shell, order)
    }

    fn on_disk(ar: &Path) -> Vec<String> {
        let mut t: Vec<String> = files::find_recoverable(ar)
            .into_iter()
            .map(|i| i.meta.title)
            .collect();
        t.sort();
        t
    }

    fn sorted(v: &[&String]) -> Vec<String> {
        let mut v: Vec<String> = v.iter().map(|s| (*s).clone()).collect();
        v.sort();
        v
    }

    /// Another window deleted the first entry while the pointer rested on the second's
    /// Delete; the list was brought up to date in the frame the button went down, and
    /// the release then deleted the third entry, which had moved into the second row.
    #[test]
    fn a_click_acts_on_the_entry_it_was_pressed_on_when_the_list_changes_under_it() {
        let (ar, mut s, order) = three_entries("recovery-pane-press");
        let at = s.button(&order[1], Act::Delete);
        s.move_to(at);
        s.wait(1.0);
        let first = s.host.recovery[0].clone();
        files::remove_autorecover(&first.docx, &first.json);
        s.press();
        s.wait(0.15);
        s.release();
        s.wait(0.1);
        assert_eq!(
            on_disk(&ar),
            sorted(&[&order[2]]),
            "the wrong one was deleted"
        );
        s.wait(1.0);
        assert_eq!(titles(&s.host), order, "no row moved");
        assert_eq!(
            s.memory().marks,
            vec![Some(Mark::DeletedElsewhere), Some(Mark::Deleted), None]
        );
    }

    /// A window that had not drawn since another window opened its first entry: the
    /// pointer comes in over that entry's Open and clicks at once. The second entry used to
    /// move up into that row as the pointer came in. Now the row says where the entry
    /// went, nothing moves into its place, and its buttons do nothing, however late.
    #[test]
    fn a_row_opened_in_another_window_says_so_and_its_buttons_do_nothing() {
        use crate::host::DocumentHost as _;
        let (ar, mut s, order) = three_entries("recovery-pane-stale");
        s.wait(3.0);
        let (open, delete) = (s.button(&order[0], Act::Open), s.button(&order[0], Act::Delete));
        let first = s.host.recovery[0].clone();
        let Claim::Mine(p) = claim(&first, None) else {
            panic!("claim")
        };
        commit(p);
        set_claimer(&ar, 1);
        s.time += 0.15;
        s.move_to(open);
        assert_eq!(
            s.memory().marks,
            vec![Some(Mark::OpenedElsewhere), None, None],
            "brought up to date as the pointer came in"
        );
        assert_eq!(titles(&s.host), order, "no row moved");
        assert_eq!(Mark::OpenedElsewhere.label(), "Opened in another window");
        s.wait(0.1);
        s.click();
        s.move_to(delete);
        s.wait(1.0);
        s.click();
        s.move_to(open);
        s.wait(1.0);
        s.click();
        s.wait(0.1);
        assert!(
            !s.host.title().contains("(Recovered)"),
            "{}",
            s.host.title()
        );
        assert_eq!(note(&s.host), None, "nothing was asked");
        assert_eq!(on_disk(&ar), sorted(&[&order[1], &order[2]]));
    }

    /// A double-click on Delete deleted the entry and then the one that moved up into its
    /// row. The row stays, marked, so more clicks there do nothing, however late.
    #[test]
    fn a_double_click_on_delete_deletes_one_entry() {
        use crate::host::DocumentHost as _;
        let (ar, mut s, order) = three_entries("recovery-pane-double");
        let at = s.button(&order[1], Act::Delete);
        s.move_to(at);
        s.wait(1.0);
        // A double-click, then two more clicks without a pause.
        for pause in [0.15, 0.2, 0.2] {
            s.click();
            s.wait(pause);
        }
        s.click();
        s.wait(0.1);
        assert_eq!(on_disk(&ar), sorted(&[&order[0], &order[2]]));
        assert_eq!(titles(&s.host), order, "no row moved");
        assert_eq!(s.memory().marks, vec![None, Some(Mark::Deleted), None]);
        assert_eq!(note(&s.host), None);
        assert_eq!(s.button(&order[1], Act::Delete), at);
        s.wait(1.0);
        s.click();
        s.wait(0.1);
        assert_eq!(on_disk(&ar), sorted(&[&order[0], &order[2]]));

        // A double-click on Open opens the entry, and the second click asks nothing.
        let (ar, mut s, order) = three_entries("recovery-pane-double-open");
        let at = s.button(&order[0], Act::Open);
        s.move_to(at);
        s.wait(1.0);
        s.click();
        s.wait(0.15);
        s.click();
        s.wait(0.1);
        assert_eq!(s.host.title(), format!("{} (Recovered)", order[0]));
        assert_eq!(note(&s.host), None);
        assert_eq!(on_disk(&ar), sorted(&[&order[1], &order[2]]));
    }

    /// The round-6 repro (shift_trial.py, shift_delete.py): another window opens the first
    /// entry, this window's pointer comes in over the second row's button 0.15 s later and
    /// clicks after a pause. The list used to be brought up to date as the pointer came
    /// in, so the third entry moved up into the second row, and a click later than half a
    /// second opened or deleted that one: Delete removed the wrong document for good. Rows
    /// stay where they are, so the click acts on the entry drawn there, however late.
    #[test]
    fn a_late_click_after_another_window_opened_an_entry_acts_on_its_own_row() {
        use crate::host::DocumentHost as _;
        for act in [Act::Delete, Act::Open] {
            for tenths in [3, 8, 15] {
                let delay = f64::from(tenths) / 10.0;
                let (ar, mut s, order) = three_entries(&format!("recovery-late-{act:?}-{tenths}"));
                s.wait(3.0);
                let drawn: Vec<(Rect, Rect)> =
                    s.memory().rows.iter().map(|r| (r.open, r.delete)).collect();
                // Where the pointer heads for, as the window showed it.
                let at = s.button(&order[1], act);
                let first = s.host.recovery[0].clone();
                let Claim::Mine(p) = claim(&first, None) else {
                    panic!("claim")
                };
                commit(p);
                set_claimer(&ar, 1);
                // No frame until the pointer comes in.
                s.time += 0.15;
                s.move_to(at);
                s.wait(delay);
                s.click();
                s.wait(0.1);
                let now: Vec<(Rect, Rect)> =
                    s.memory().rows.iter().map(|r| (r.open, r.delete)).collect();
                assert_eq!(now, drawn, "a row moved");
                assert_eq!(s.memory().marks[0], Some(Mark::OpenedElsewhere));
                if act == Act::Open {
                    assert_eq!(
                        s.host.title(),
                        format!("{} (Recovered)", order[1]),
                        "clicked after {delay} s"
                    );
                    assert_eq!(on_disk(&ar), sorted(&[&order[2]]));
                } else {
                    assert_eq!(
                        on_disk(&ar),
                        sorted(&[&order[2]]),
                        "clicked after {delay} s: the wrong document was deleted"
                    );
                }
            }
        }
    }

    /// A pane that is shown is drawn again twice a second, and each draw looks at the
    /// claim file and the folder (two `stat` calls), so another window's Open or Delete
    /// shows in its row before the pointer gets there. It used to wait 2 s.
    #[test]
    fn a_shown_pane_looks_at_other_windows_twice_a_second() {
        let (_ar, mut s, _order) = three_entries("recovery-pane-poll");
        s.wait(3.0);
        s.wait(0.5);
        assert!(
            s.repaint_after <= Duration::from_millis(500),
            "drawn again after {:?}",
            s.repaint_after
        );
        // Another window deletes the last entry; the next of those draws marks it.
        let last = s.host.recovery[2].clone();
        files::remove_autorecover(&last.docx, &last.json);
        s.wait(0.5);
        assert_eq!(
            s.memory().marks,
            vec![None, None, Some(Mark::DeletedElsewhere)]
        );
        assert!(s.repaint_after <= Duration::from_millis(500));
    }

    /// Rows go only when the pane is opened again: Close drops the entries opened or
    /// deleted here or elsewhere, and keeps the ones still to be had.
    #[test]
    fn closing_the_pane_keeps_only_the_entries_still_to_be_had() {
        let (ar, mut s, order) = three_entries("recovery-pane-close");
        let at = s.button(&order[2], Act::Delete);
        s.move_to(at);
        s.wait(1.0);
        s.click();
        let first = s.host.recovery[0].clone();
        let Claim::Mine(p) = claim(&first, None) else {
            panic!("claim")
        };
        commit(p);
        set_claimer(&ar, 1);
        s.wait(1.0);
        assert_eq!(
            s.memory().marks,
            vec![Some(Mark::OpenedElsewhere), None, Some(Mark::Deleted)]
        );
        assert_eq!(titles(&s.host), order);
        s.move_to(s.memory().close.expect("drawn").center());
        s.wait(0.5);
        s.click();
        assert!(!s.host.recovery_open);
        assert_eq!(titles(&s.host), vec![order[1].clone()]);
    }

    /// Every Tab stop of the pane shows the keyboard (its × used to show nothing); a Delete
    /// from the keyboard moves on to the next entry's Delete (Word moves to the next file),
    /// else the one before, else Close.
    #[test]
    fn the_pane_shows_the_keyboard_on_every_stop_and_delete_moves_on() {
        let (ar, mut s, order) = three_entries("recovery-pane-keys");
        let mut stops = Vec::new();
        for _ in 0..12 {
            s.key(egui::Key::Tab);
            let f = s.focused().expect("a Tab stop");
            assert_eq!(
                crate::ui_kit::focus_shown(&s.ctx),
                Some(f),
                "Tab stop {} shows nothing",
                stops.len()
            );
            if stops.contains(&f) {
                break;
            }
            stops.push(f);
        }
        // ×, Open and Delete of each entry, Close.
        assert_eq!(stops.len(), 8, "{stops:?}");
        let delete = s.row(&order[1]).ids[1];
        while s.focused() != Some(delete) {
            s.key(egui::Key::Tab);
        }
        s.key(egui::Key::Space);
        s.frame(vec![]);
        assert_eq!(on_disk(&ar), sorted(&[&order[0], &order[2]]));
        assert_eq!(s.focused(), Some(s.row(&order[2]).ids[1]));
        assert_eq!(crate::ui_kit::focus_shown(&s.ctx), s.focused());
        // The last one: the keyboard goes back to the Delete still enabled.
        s.key(egui::Key::Space);
        s.frame(vec![]);
        assert_eq!(on_disk(&ar), sorted(&[&order[0]]));
        assert_eq!(s.focused(), Some(s.row(&order[0]).ids[1]));
        // None left: on to Close, which closes the pane.
        s.key(egui::Key::Space);
        s.frame(vec![]);
        assert_eq!(on_disk(&ar), Vec::<String>::new());
        assert!(s.focused().is_some());
        assert_eq!(crate::ui_kit::focus_shown(&s.ctx), s.focused());
        s.key(egui::Key::Space);
        assert!(!s.host.recovery_open);
        assert!(s.host.recovery.is_empty());
    }

    /// Write a file another process waits for, whole (it appears with its contents).
    fn put(path: &Path, text: &str) {
        let tmp = path.with_extension("part");
        std::fs::write(&tmp, text).unwrap();
        std::fs::rename(&tmp, path).unwrap();
    }

    fn wait_for_file(path: &Path) {
        let t = Instant::now();
        while !path.exists() {
            assert!(t.elapsed() < Duration::from_secs(60), "{}", path.display());
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Two windows racing for one entry: exactly one gets it, and the others are told
    /// which window has it. Children re-run this test binary; once all of them run, each
    /// claims the entry and reports what it got, then stays alive (a live claimer) until
    /// the parent has read every result.
    #[test]
    fn concurrent_claims_give_the_entry_to_one_window() {
        const CHILD: &str = "AXENTRA_WORD_RECOVERY_CLAIM_CHILD";
        if let Ok(json) = std::env::var(CHILD) {
            let json = PathBuf::from(json);
            wait_for_file(&json.with_file_name("go"));
            let item = RecoverItem {
                docx: json.with_extension("docx"),
                json: json.clone(),
                meta: RecoverMeta::default(),
            };
            let got = match claim(&item, None) {
                Claim::Mine(p) => {
                    // Take a moment, as reading a document does.
                    std::thread::sleep(Duration::from_millis(50));
                    p.commit()
                        .map(|c| format!("mine {}", c.id))
                        .unwrap_or_default()
                }
                other => what(&other),
            };
            put(
                &json.with_file_name(format!("result-{}", std::process::id())),
                &got,
            );
            wait_for_file(&json.with_file_name("done"));
            return;
        }
        let dir = temp_dir("recovery-race");
        let item = crashed(&dir, "crashed-6", b"PK");
        let mut children: Vec<_> = (0..4)
            .map(|_| {
                std::process::Command::new(std::env::current_exe().unwrap())
                    .args([
                        "recovery::tests::concurrent_claims_give_the_entry_to_one_window",
                        "--exact",
                        "--test-threads=1",
                    ])
                    .env(CHILD, &item.json)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()
                    .expect("child test process")
            })
            .collect();
        let pids: Vec<u32> = children.iter().map(std::process::Child::id).collect();
        std::fs::write(dir.join("go"), b"").unwrap();
        let t = Instant::now();
        let results = loop {
            let results: Vec<String> = pids
                .iter()
                .filter_map(|p| std::fs::read_to_string(dir.join(format!("result-{p}"))).ok())
                .collect();
            if results.len() == pids.len() {
                break results;
            }
            if t.elapsed() > Duration::from_secs(60) {
                for c in &mut children {
                    let _ = c.kill();
                    let _ = c.wait();
                }
                panic!("children: {results:?}");
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        std::fs::write(dir.join("done"), b"").unwrap();
        for mut c in children {
            let _ = c.wait();
        }
        let mine: Vec<&String> = results.iter().filter(|r| r.starts_with("mine ")).collect();
        assert_eq!(mine.len(), 1, "{results:?}");
        let owner = pids[results.iter().position(|r| r.starts_with("mine ")).unwrap()];
        for r in &results {
            assert!(
                r.starts_with("mine ") || *r == format!("elsewhere {owner}"),
                "{results:?}"
            );
        }
        let id = mine[0].trim_start_matches("mine ");
        assert_eq!(json_names(&dir), vec![format!("{id}.json")]);
    }
}
