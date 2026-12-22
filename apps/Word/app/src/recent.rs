//! Recent documents: `$XDG_DATA_HOME/axentra/word/recent.json`, at most 50 entries.
//!
//! Every window is its own process (ARCHITECTURE.md), so each change re-reads the file,
//! applies itself and replaces the file atomically: two windows opening files at the same
//! time both end up in the list, and an entry one window removes stays removed.

use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::paths;

/// Maximum number of entries kept (pinned entries count too).
pub const MAX_ENTRIES: usize = 50;

/// One recent document.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecentEntry {
    /// Absolute path.
    pub path: PathBuf,
    /// Seconds since the Unix epoch of the last open or save.
    pub last_opened: u64,
    /// Pinned entries stay at the top and are never trimmed.
    #[serde(default)]
    pub pinned: bool,
}

impl RecentEntry {
    /// File name shown in the list ("Report.docx").
    pub fn file_name(&self) -> String {
        self.path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| self.path.display().to_string())
    }

    /// Folder shown under the name, with the home folder abbreviated to `~`.
    pub fn folder_display(&self, home: &Path) -> String {
        let folder = self.path.parent().unwrap_or(Path::new("/"));
        match folder.strip_prefix(home) {
            Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
            Ok(rest) => format!("~/{}", rest.display()),
            Err(_) => folder.display().to_string(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct RecentFile {
    #[serde(default)]
    entries: Vec<RecentEntry>,
}

/// The Recent list, kept sorted: pinned first, then newest first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecentList {
    entries: Vec<RecentEntry>,
}

impl RecentList {
    /// Load from disk; a missing or unreadable file gives an empty list.
    pub fn load(path: &Path) -> Self {
        let mut list = Self {
            entries: read_entries(path),
        };
        list.normalize();
        list
    }

    /// The entries, pinned first then newest first.
    pub fn entries(&self) -> &[RecentEntry] {
        &self.entries
    }

    /// Whether the list is empty.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Record that `doc` was opened or saved now and persist (merging with the file).
    pub fn touch(&mut self, file: &Path, doc: &Path) -> io::Result<()> {
        self.touch_at(file, doc, now_secs())
    }

    /// [`Self::touch`] with an explicit timestamp (for tests).
    pub fn touch_at(&mut self, file: &Path, doc: &Path, when: u64) -> io::Result<()> {
        let doc = absolute(doc);
        self.update(file, |entries| {
            let pinned = entries
                .iter()
                .find(|e| e.path == doc)
                .is_some_and(|e| e.pinned);
            entries.retain(|e| e.path != doc);
            entries.push(RecentEntry {
                path: doc.clone(),
                last_opened: when,
                pinned,
            });
        })
    }

    /// Pin or unpin an entry and persist.
    pub fn set_pinned(&mut self, file: &Path, doc: &Path, pinned: bool) -> io::Result<()> {
        self.update(file, |entries| {
            for e in entries.iter_mut().filter(|e| e.path == doc) {
                e.pinned = pinned;
            }
        })
    }

    /// "Remove from list" and persist.
    pub fn remove(&mut self, file: &Path, doc: &Path) -> io::Result<()> {
        self.update(file, |entries| entries.retain(|e| e.path != doc))
    }

    /// "Clear unpinned items" and persist.
    pub fn clear_unpinned(&mut self, file: &Path) -> io::Result<()> {
        self.update(file, |entries| entries.retain(|e| e.pinned))
    }

    /// Re-read the file (other windows may have changed it since), so the Backstage lists
    /// show what every window has opened. A missing or unreadable file keeps what we hold.
    pub fn reload(&mut self, file: &Path) {
        if let Some(entries) = try_read_entries(file) {
            self.entries = entries;
            self.normalize();
        }
    }

    /// Re-read the file, apply `change`, and write atomically.
    ///
    /// The file is the shared truth: every window writes its changes through immediately,
    /// so what this window holds is only a cache. Merging the cache back in would
    /// resurrect entries another window removed ("Remove from list", "Clear unpinned
    /// items"). The cache is used only when the file is missing or unreadable.
    fn update(
        &mut self,
        file: &Path,
        change: impl FnOnce(&mut Vec<RecentEntry>),
    ) -> io::Result<()> {
        let mut merged = try_read_entries(file).unwrap_or_else(|| self.entries.clone());
        change(&mut merged);
        self.entries = merged;
        self.normalize();
        let mut json = serde_json::to_vec_pretty(&RecentFile {
            entries: self.entries.clone(),
        })
        .map_err(io::Error::other)?;
        json.push(b'\n');
        paths::write_atomic(file, &json)
    }

    fn normalize(&mut self) {
        self.entries.retain(|e| e.path.is_absolute());
        self.entries.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then(b.last_opened.cmp(&a.last_opened))
        });
        let mut seen = std::collections::HashSet::new();
        self.entries.retain(|e| seen.insert(e.path.clone()));
        if self.entries.len() > MAX_ENTRIES {
            let pinned = self.entries.iter().filter(|e| e.pinned).count();
            let keep = MAX_ENTRIES.max(pinned);
            self.entries.truncate(keep);
        }
    }
}

fn read_entries(path: &Path) -> Vec<RecentEntry> {
    try_read_entries(path).unwrap_or_default()
}

/// The entries on disk, or `None` when the file is missing or unreadable.
fn try_read_entries(path: &Path) -> Option<Vec<RecentEntry>> {
    let bytes = std::fs::read(path).ok()?;
    match serde_json::from_slice::<RecentFile>(&bytes) {
        Ok(file) => Some(file.entries),
        Err(e) => {
            log::warn!("ignoring unreadable recent list {}: {e}", path.display());
            None
        }
    }
}

fn absolute(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    }
}

/// Seconds since the Unix epoch.
pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Backstage Open groups recent files under these headings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RecentGroup {
    Pinned,
    Today,
    Yesterday,
    ThisWeek,
    LastWeek,
    Older,
}

impl RecentGroup {
    /// Heading text.
    pub fn label(self) -> &'static str {
        match self {
            Self::Pinned => "Pinned",
            Self::Today => "Today",
            Self::Yesterday => "Yesterday",
            Self::ThisWeek => "This Week",
            Self::LastWeek => "Last Week",
            Self::Older => "Older",
        }
    }

    /// Classify a timestamp relative to `now` (both Unix seconds, local calendar).
    pub fn classify(entry: &RecentEntry, now: u64) -> Self {
        if entry.pinned {
            return Self::Pinned;
        }
        let today = LocalDate::from_unix(now);
        let then = LocalDate::from_unix(entry.last_opened);
        let days = today.day_number - then.day_number;
        // Weeks start on Sunday, as in the en-US Word UI.
        let start_of_week = today.day_number - i64::from(today.weekday);
        match days {
            i64::MIN..=0 => Self::Today,
            1 => Self::Yesterday,
            _ if then.day_number >= start_of_week => Self::ThisWeek,
            _ if then.day_number >= start_of_week - 7 => Self::LastWeek,
            _ => Self::Older,
        }
    }
}

/// A local calendar date.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalDate {
    pub year: i32,
    /// 1..=12
    pub month: u32,
    /// 1..=31
    pub day: u32,
    /// 0 = Sunday.
    pub weekday: u32,
    pub hour: u32,
    pub minute: u32,
    /// Days since 1970-01-01 in local time (for differences).
    pub day_number: i64,
}

impl LocalDate {
    /// Convert Unix seconds to the local calendar (libc `localtime_r`, so `TZ` applies).
    pub fn from_unix(secs: u64) -> Self {
        let t = libc::time_t::try_from(secs).unwrap_or(libc::time_t::MAX);
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        // SAFETY: both pointers are valid for the duration of the call.
        let ok = !unsafe { libc::localtime_r(&t, &mut tm) }.is_null();
        if !ok {
            return Self::from_utc(secs);
        }
        let year = tm.tm_year + 1900;
        let month = (tm.tm_mon + 1) as u32;
        let day = tm.tm_mday as u32;
        Self {
            year,
            month,
            day,
            weekday: tm.tm_wday as u32,
            hour: tm.tm_hour as u32,
            minute: tm.tm_min as u32,
            day_number: days_from_civil(year, month, day),
        }
    }

    fn from_utc(secs: u64) -> Self {
        let days = (secs / 86_400) as i64;
        let (year, month, day) = civil_from_days(days);
        let rem = secs % 86_400;
        Self {
            year,
            month,
            day,
            weekday: ((days + 4).rem_euclid(7)) as u32,
            hour: (rem / 3600) as u32,
            minute: ((rem % 3600) / 60) as u32,
            day_number: days,
        }
    }

    /// "8:15 AM".
    pub fn time_12h(&self) -> String {
        let (h, suffix) = match self.hour {
            0 => (12, "AM"),
            1..=11 => (self.hour, "AM"),
            12 => (12, "PM"),
            _ => (self.hour - 12, "PM"),
        };
        format!("{h}:{:02} {suffix}", self.minute)
    }

    /// "10/21/2026" (en-US short date).
    pub fn short_date(&self) -> String {
        format!("{}/{}/{}", self.month, self.day, self.year)
    }
}

/// The "Date modified" text Word shows: "Today at 8:15 AM", "Yesterday at 3:42 PM", else
/// "10/18/2026 2:31 PM".
pub fn describe_time(secs: u64, now: u64) -> String {
    let then = LocalDate::from_unix(secs);
    let today = LocalDate::from_unix(now);
    match today.day_number - then.day_number {
        0 => format!("Today at {}", then.time_12h()),
        1 => format!("Yesterday at {}", then.time_12h()),
        _ => format!("{} {}", then.short_date(), then.time_12h()),
    }
}

/// Unix seconds of a W3CDTF UTC time such as `2026-10-21T21:32:32Z` (fractions are
/// ignored; a missing `Z` is read as UTC too).
pub fn parse_utc(s: &str) -> Option<u64> {
    let s = s.trim().trim_end_matches('Z');
    let (date, time) = s.split_once(['T', ' ']).unwrap_or((s, "00:00:00"));
    let mut d = date.splitn(3, '-').map(|p| p.parse::<u32>().ok());
    let (y, m, day) = (d.next()??, d.next()??, d.next()??);
    let time = time.split('.').next().unwrap_or("");
    let mut t = time.splitn(3, ':').map(|p| p.parse::<u32>().ok());
    let (h, min) = (t.next()??, t.next()??);
    let sec = t.next().flatten().unwrap_or(0);
    if !(1..=12).contains(&m) || !(1..=31).contains(&day) || h > 23 || min > 59 || sec > 60 {
        return None;
    }
    let days = days_from_civil(i32::try_from(y).ok()?, m, day);
    let secs = days * 86_400 + i64::from(h * 3600 + min * 60 + sec);
    u64::try_from(secs).ok()
}

/// A stored UTC time in the user's local time, as Word shows it ("Today at 4:32 PM",
/// "10/18/2026 2:31 PM"); the stored text when it does not parse.
pub fn describe_utc(s: &str) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    parse_utc(s).map_or_else(|| s.to_owned(), |secs| describe_time(secs, now))
}

/// Days since 1970-01-01 for a proleptic Gregorian date (Howard Hinnant's algorithm).
pub fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = i64::from(y) - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(m);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    ((y + i64::from(m <= 2)) as i32, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::temp_dir;

    #[test]
    fn touch_orders_newest_first_and_persists() {
        let dir = temp_dir("recent-touch");
        let file = dir.join("recent.json");
        let mut list = RecentList::load(&file);
        list.touch_at(&file, Path::new("/docs/a.docx"), 100)
            .unwrap();
        list.touch_at(&file, Path::new("/docs/b.docx"), 200)
            .unwrap();
        list.touch_at(&file, Path::new("/docs/a.docx"), 300)
            .unwrap();
        let names: Vec<_> = list.entries().iter().map(RecentEntry::file_name).collect();
        assert_eq!(names, ["a.docx", "b.docx"]);
        let reloaded = RecentList::load(&file);
        assert_eq!(reloaded, list);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn concurrent_windows_merge() {
        let dir = temp_dir("recent-merge");
        let file = dir.join("recent.json");
        let mut one = RecentList::load(&file);
        let mut two = RecentList::load(&file);
        one.touch_at(&file, Path::new("/docs/one.docx"), 10)
            .unwrap();
        two.touch_at(&file, Path::new("/docs/two.docx"), 20)
            .unwrap();
        let names: Vec<_> = RecentList::load(&file)
            .entries()
            .iter()
            .map(RecentEntry::file_name)
            .collect();
        assert_eq!(names, ["two.docx", "one.docx"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn removals_in_one_window_are_not_undone_by_another() {
        let dir = temp_dir("recent-remove");
        let file = dir.join("recent.json");
        let mut one = RecentList::load(&file);
        one.touch_at(&file, Path::new("/docs/old.docx"), 10)
            .unwrap();
        one.touch_at(&file, Path::new("/docs/keep.docx"), 11)
            .unwrap();
        // Window two starts while both entries exist.
        let mut two = RecentList::load(&file);
        assert_eq!(two.entries().len(), 2);
        one.remove(&file, Path::new("/docs/old.docx")).unwrap();
        // Two's next change must not bring old.docx back.
        two.touch_at(&file, Path::new("/docs/new.docx"), 20)
            .unwrap();
        let names: Vec<_> = RecentList::load(&file)
            .entries()
            .iter()
            .map(RecentEntry::file_name)
            .collect();
        assert_eq!(names, ["new.docx", "keep.docx"]);
        // Clearing in one window sticks too, and reload() shows it in the other.
        two.clear_unpinned(&file).unwrap();
        one.reload(&file);
        assert!(one.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unreadable_file_keeps_the_cached_list_and_is_repaired() {
        let dir = temp_dir("recent-repair");
        let file = dir.join("recent.json");
        let mut list = RecentList::load(&file);
        list.touch_at(&file, Path::new("/docs/a.docx"), 1).unwrap();
        std::fs::write(&file, b"{broken").unwrap();
        list.reload(&file);
        assert_eq!(list.entries().len(), 1, "reload keeps the cache");
        list.touch_at(&file, Path::new("/docs/b.docx"), 2).unwrap();
        assert_eq!(RecentList::load(&file).entries().len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pinned_entries_stay_on_top_and_survive_trimming() {
        let dir = temp_dir("recent-pin");
        let file = dir.join("recent.json");
        let mut list = RecentList::load(&file);
        list.touch_at(&file, Path::new("/docs/keep.docx"), 1)
            .unwrap();
        list.set_pinned(&file, Path::new("/docs/keep.docx"), true)
            .unwrap();
        for i in 0..60 {
            list.touch_at(&file, &PathBuf::from(format!("/docs/{i}.docx")), 100 + i)
                .unwrap();
        }
        assert_eq!(list.entries().len(), MAX_ENTRIES);
        assert_eq!(list.entries()[0].file_name(), "keep.docx");
        assert!(list.entries()[0].pinned);
        // Re-opening a pinned file keeps it pinned.
        list.touch_at(&file, Path::new("/docs/keep.docx"), 1000)
            .unwrap();
        assert!(list.entries()[0].pinned);
        list.clear_unpinned(&file).unwrap();
        assert_eq!(list.entries().len(), 1);
        list.remove(&file, Path::new("/docs/keep.docx")).unwrap();
        assert!(list.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_file_is_treated_as_empty() {
        let dir = temp_dir("recent-corrupt");
        let file = dir.join("recent.json");
        std::fs::write(&file, b"[[[").unwrap();
        assert!(RecentList::load(&file).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn utc_times_parse() {
        assert_eq!(parse_utc("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_utc("2026-10-21T21:32:32Z"), Some(1_792_618_352));
        assert_eq!(parse_utc("2026-10-21T21:32:32.250Z"), Some(1_792_618_352));
        assert_eq!(parse_utc("2026-10-21 21:32:32"), Some(1_792_618_352));
        assert_eq!(parse_utc("2026-13-01T00:00:00Z"), None);
        assert_eq!(parse_utc("yesterday"), None);
        // Shown in local time, never as the raw UTC text.
        assert_ne!(describe_utc("2026-10-21T21:32:32Z"), "2026-10-21T21:32:32Z");
        assert_eq!(describe_utc("garbage"), "garbage");
    }

    #[test]
    fn civil_round_trip() {
        for &(y, m, d) in &[(1970, 1, 1), (2000, 2, 29), (2026, 10, 21), (1969, 12, 31)] {
            let n = days_from_civil(y, m, d);
            assert_eq!(civil_from_days(n), (y, m, d));
        }
        assert_eq!(days_from_civil(1970, 1, 2), 1);
    }

    #[test]
    fn grouping_uses_calendar_days() {
        let now = LocalDate::from_unix(1_800_000_000);
        let base = 1_800_000_000u64;
        let entry = |secs: u64| RecentEntry {
            path: "/x".into(),
            last_opened: secs,
            pinned: false,
        };
        assert_eq!(
            RecentGroup::classify(&entry(base), base),
            RecentGroup::Today
        );
        assert_eq!(
            RecentGroup::classify(&entry(base - 86_400), base),
            RecentGroup::Yesterday
        );
        assert_eq!(
            RecentGroup::classify(&entry(base - 60 * 86_400), base),
            RecentGroup::Older
        );
        let mut pinned = entry(0);
        pinned.pinned = true;
        assert_eq!(RecentGroup::classify(&pinned, base), RecentGroup::Pinned);
        assert!(now.month >= 1 && now.month <= 12);
    }

    #[test]
    fn twelve_hour_clock() {
        let mut d = LocalDate::from_unix(0);
        d.hour = 0;
        d.minute = 5;
        assert_eq!(d.time_12h(), "12:05 AM");
        d.hour = 13;
        assert_eq!(d.time_12h(), "1:05 PM");
        d.hour = 12;
        assert_eq!(d.time_12h(), "12:05 PM");
    }

    #[test]
    fn folder_display_abbreviates_home() {
        let e = RecentEntry {
            path: "/home/u/Documents/a.docx".into(),
            last_opened: 0,
            pinned: false,
        };
        assert_eq!(e.folder_display(Path::new("/home/u")), "~/Documents");
        let e = RecentEntry {
            path: "/srv/a.docx".into(),
            last_opened: 0,
            pinned: false,
        };
        assert_eq!(e.folder_display(Path::new("/home/u")), "/srv");
    }
}
