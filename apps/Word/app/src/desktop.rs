//! Desktop integration: light/dark preference, caret and double-click timing, proofing
//! languages, printers, opening links, and spawning new windows.
//!
//! Every external program is run with separate arguments, never through a shell (suite
//! rule from Axentra Command).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use crate::host::CaretBlink;

/// What the desktop prefers: `Some(true)` dark, `Some(false)` light, `None` no preference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SystemScheme(pub Option<bool>);

/// The number in `gdbus call ... ReadOne` output such as `(<uint32 1>,)` or
/// `(<<uint32 1>>,)` (version-1 portals).
pub fn parse_portal_u32(out: &str) -> Option<u32> {
    let digits: String = out
        .split("uint32")
        .nth(1)?
        .trim_start()
        .chars()
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().ok()
}

/// Portal `color-scheme`: 0 = no preference, 1 = prefer dark, 2 = prefer light; anything
/// else counts as no preference.
pub fn parse_portal(out: &str) -> Option<SystemScheme> {
    Some(SystemScheme(match parse_portal_u32(out)? {
        1 => Some(true),
        2 => Some(false),
        _ => None,
    }))
}

/// `gsettings get org.gnome.desktop.interface color-scheme`.
pub fn parse_gnome(out: &str) -> Option<SystemScheme> {
    match out.trim().trim_matches('\'') {
        "prefer-dark" => Some(SystemScheme(Some(true))),
        "prefer-light" => Some(SystemScheme(Some(false))),
        "default" => Some(SystemScheme(None)),
        _ => None,
    }
}

/// A gsettings boolean.
pub fn parse_bool(out: &str) -> Option<bool> {
    match out.trim() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

/// A gsettings integer (`int32 1200` or `1200`).
pub fn parse_int(out: &str) -> Option<i64> {
    out.trim().rsplit(' ').next()?.parse().ok()
}

/// Run a program and return its stdout when it exits successfully.
pub fn run(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn gsetting(schema: &str, key: &str) -> Option<String> {
    run("gsettings", &["get", schema, key])
}

fn portal(key: &str) -> Option<String> {
    run(
        "gdbus",
        &[
            "call",
            "--session",
            "--timeout",
            "1",
            "--dest",
            "org.freedesktop.portal.Desktop",
            "--object-path",
            "/org/freedesktop/portal/desktop",
            "--method",
            "org.freedesktop.portal.Settings.ReadOne",
            "org.freedesktop.appearance",
            key,
        ],
    )
}

/// Ask the desktop which scheme it prefers: the XDG portal, then GNOME's key, then a GTK
/// theme name ending in "-dark" (research/suite-conventions.md §8.6).
pub fn system_scheme() -> SystemScheme {
    if let Some(s) = portal("color-scheme").as_deref().and_then(parse_portal) {
        return s;
    }
    if let Some(s) = gsetting("org.gnome.desktop.interface", "color-scheme")
        .as_deref()
        .and_then(parse_gnome)
    {
        return s;
    }
    let gtk = std::env::var("GTK_THEME")
        .unwrap_or_default()
        .to_lowercase();
    SystemScheme((gtk.ends_with("-dark") || gtk.ends_with(":dark")).then_some(true))
}

/// End `cmd`'s process together with this one: the kernel sends it SIGTERM when the thread
/// that started it ends (`PR_SET_PDEATHSIG`). That covers a window ended by a signal, a
/// crash or a lost display, where no `Drop` runs. Start such children from the UI thread,
/// which lives as long as the window.
pub fn tie_to_parent(cmd: &mut Command) -> &mut Command {
    use std::os::unix::process::CommandExt as _;
    let parent = std::process::id() as libc::pid_t;
    // SAFETY: the hook runs between fork and exec and only makes async-signal-safe system
    // calls (prctl, getppid).
    unsafe {
        cmd.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            // The parent may have gone before the prctl took effect.
            if libc::getppid() != parent {
                return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
            }
            Ok(())
        })
    }
}

/// Watches GNOME's `color-scheme` key and reports changes, so "Use system setting" follows
/// the desktop live. The `gsettings monitor` child is killed when this is dropped, and
/// ends with the window's process however that ends ([`tie_to_parent`]).
pub struct SchemeMonitor {
    child: Option<std::process::Child>,
    rx: mpsc::Receiver<SystemScheme>,
}

impl SchemeMonitor {
    /// Start watching (from the UI thread); `wake` is called after each change (to request
    /// a repaint).
    pub fn start(wake: impl Fn() + Send + 'static) -> Option<Self> {
        let mut child = tie_to_parent(
            Command::new("gsettings")
                .args(["monitor", "org.gnome.desktop.interface", "color-scheme"])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::null()),
        )
        .spawn()
        .ok()?;
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        };
        let (tx, rx) = mpsc::channel();
        let reader = std::thread::Builder::new()
            .name("scheme-monitor".into())
            .spawn(move || {
                use std::io::BufRead as _;
                for line in std::io::BufReader::new(stdout)
                    .lines()
                    .map_while(Result::ok)
                {
                    // "color-scheme: 'prefer-dark'"
                    let value = line.split_once(':').map_or(line.as_str(), |(_, v)| v);
                    if let Some(scheme) = parse_gnome(value) {
                        if tx.send(scheme).is_err() {
                            break;
                        }
                        wake();
                    }
                }
            });
        if reader.is_err() {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        Some(Self {
            child: Some(child),
            rx,
        })
    }

    /// The latest change since the last call, if any.
    pub fn poll(&self) -> Option<SystemScheme> {
        self.rx.try_iter().last()
    }
}

impl Drop for SchemeMonitor {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// GNOME caret blink settings (`cursor-blink`, `cursor-blink-time`, `cursor-blink-timeout`).
pub fn caret_blink() -> CaretBlink {
    let schema = "org.gnome.desktop.interface";
    let mut blink = CaretBlink::default();
    if let Some(enabled) = gsetting(schema, "cursor-blink")
        .as_deref()
        .and_then(parse_bool)
    {
        blink.enabled = enabled;
    }
    if let Some(ms) = gsetting(schema, "cursor-blink-time")
        .as_deref()
        .and_then(parse_int)
        && (100..=10_000).contains(&ms)
    {
        blink.period = Duration::from_millis(ms as u64);
    }
    if let Some(s) = gsetting(schema, "cursor-blink-timeout")
        .as_deref()
        .and_then(parse_int)
        && (1..=3600).contains(&s)
    {
        blink.timeout = Duration::from_secs(s as u64);
    }
    blink
}

/// GNOME double-click interval (`org.gnome.desktop.peripherals.mouse double-click`).
pub fn double_click() -> Duration {
    gsetting("org.gnome.desktop.peripherals.mouse", "double-click")
        .as_deref()
        .and_then(parse_int)
        .filter(|ms| (100..=2000).contains(ms))
        .map_or(Duration::from_millis(400), |ms| {
            Duration::from_millis(ms as u64)
        })
}

/// Display name of a Hunspell dictionary tag (`en_US` → "English (United States)").
pub fn language_display_name(tag: &str) -> String {
    let normalized = tag.replace('-', "_");
    let (lang, region) = normalized
        .split_once('_')
        .unwrap_or((normalized.as_str(), ""));
    let language = match lang.to_ascii_lowercase().as_str() {
        "en" => "English",
        "fr" => "French",
        "de" => "German",
        "es" => "Spanish",
        "it" => "Italian",
        "pt" => "Portuguese",
        "nl" => "Dutch",
        "sv" => "Swedish",
        "da" => "Danish",
        "nb" | "no" => "Norwegian",
        "fi" => "Finnish",
        "pl" => "Polish",
        "cs" => "Czech",
        "ru" => "Russian",
        "uk" => "Ukrainian",
        "el" => "Greek",
        "tr" => "Turkish",
        "hu" => "Hungarian",
        "ro" => "Romanian",
        "ja" => "Japanese",
        "zh" => "Chinese",
        "ko" => "Korean",
        "ar" => "Arabic",
        "he" => "Hebrew",
        _ => return tag.to_owned(),
    };
    let country = match region.to_ascii_uppercase().as_str() {
        "" => return language.to_owned(),
        "US" => "United States",
        "GB" => "United Kingdom",
        "AU" => "Australia",
        "CA" => "Canada",
        "IE" => "Ireland",
        "NZ" => "New Zealand",
        "ZA" => "South Africa",
        "IN" => "India",
        "FR" => "France",
        "DE" => "Germany",
        "AT" => "Austria",
        "CH" => "Switzerland",
        "ES" => "Spain",
        "MX" => "Mexico",
        "IT" => "Italy",
        "PT" => "Portugal",
        "BR" => "Brazil",
        "NL" => "Netherlands",
        "BE" => "Belgium",
        other => return format!("{language} ({other})"),
    };
    format!("{language} ({country})")
}

/// Hunspell dictionaries installed in the system folders (names such as `en_US`).
pub fn installed_dictionaries() -> Vec<String> {
    let mut names: Vec<String> = ["/usr/share/hunspell", "/usr/share/myspell/dicts"]
        .iter()
        .filter_map(|dir| std::fs::read_dir(dir).ok())
        .flatten()
        .filter_map(Result::ok)
        .filter_map(|e| {
            let path = e.path();
            (path.extension()? == "dic" && path.with_extension("aff").is_file())
                .then(|| path.file_stem()?.to_str().map(str::to_owned))
                .flatten()
        })
        .collect();
    names.sort();
    names.dedup();
    names
}

/// A CUPS destination.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Printer {
    pub name: String,
    pub is_default: bool,
}

/// Parse `lpstat -e` (one destination per line) and `lpstat -d`
/// ("system default destination: NAME").
pub fn parse_printers(destinations: &str, default: &str) -> Vec<Printer> {
    let default_name = default.lines().find_map(|l| {
        l.split_once("destination:")
            .map(|(_, n)| n.trim().to_owned())
    });
    destinations
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|name| Printer {
            name: name.to_owned(),
            is_default: default_name.as_deref() == Some(name),
        })
        .collect()
}

/// How a time-limited run of a program ended ([`run_with_timeout`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunOutcome {
    /// It exited with status 0; its standard output.
    Success(String),
    /// It could not be started, or it exited with a failure status.
    Failed,
    /// It was still running when the time ran out (it was killed).
    TimedOut,
}

/// Run a program (separate arguments, no shell) and wait at most `timeout` for it.
///
/// `lpstat` against a print server that does not answer (a `ServerName` in
/// `client.conf` or `$CUPS_SERVER` for a host that is off the network) waits about 30 s
/// per call; nothing on the UI thread may wait that long.
pub fn run_with_timeout(cmd: &str, args: &[&str], timeout: Duration) -> RunOutcome {
    use std::io::Read as _;
    let mut child = match Command::new(cmd)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(c) => c,
        Err(_) => return RunOutcome::Failed,
    };
    // Read the output on its own thread so a chatty program can't fill the pipe and stall.
    let (tx, rx) = mpsc::channel();
    if let Some(mut out) = child.stdout.take() {
        let reader = std::thread::Builder::new()
            .name("run-output".into())
            .spawn(move || {
                let mut buf = Vec::new();
                let _ = out.read_to_end(&mut buf);
                let _ = tx.send(buf);
            });
        if reader.is_err() {
            let _ = child.kill();
            reap(child);
            return RunOutcome::Failed;
        }
    }
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                // A grandchild may still hold the pipe open: don't wait for it for long.
                let out = rx
                    .recv_timeout(Duration::from_millis(500))
                    .unwrap_or_default();
                return if status.success() {
                    RunOutcome::Success(String::from_utf8_lossy(&out).into_owned())
                } else {
                    RunOutcome::Failed
                };
            }
            Ok(None) if std::time::Instant::now() >= deadline => {
                let _ = child.kill();
                reap(child);
                return RunOutcome::TimedOut;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(_) => {
                let _ = child.kill();
                reap(child);
                return RunOutcome::Failed;
            }
        }
    }
}

/// How long one `lpstat` call may take before the print system counts as not answering.
pub const PRINTER_QUERY_TIMEOUT: Duration = Duration::from_secs(3);

/// The print system (CUPS) did not answer in time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PrintSystemNotAnswering;

/// Installed printers through `lpstat` (runs `lpstat` with the given arguments). A missing `lpstat`
/// lists none; one that does not answer is an error, so callers can say so instead of
/// "no printers" (and `lpstat -d` is not asked after `lpstat -e` timed out).
pub fn query_printers_with(
    lpstat: impl Fn(&[&str]) -> RunOutcome,
) -> Result<Vec<Printer>, PrintSystemNotAnswering> {
    let destinations = match lpstat(&["-e"]) {
        RunOutcome::Success(s) => s,
        RunOutcome::Failed => String::new(),
        RunOutcome::TimedOut => return Err(PrintSystemNotAnswering),
    };
    if destinations.trim().is_empty() {
        return Ok(Vec::new());
    }
    let default = match lpstat(&["-d"]) {
        RunOutcome::Success(s) => s,
        RunOutcome::Failed => String::new(),
        RunOutcome::TimedOut => return Err(PrintSystemNotAnswering),
    };
    Ok(parse_printers(&destinations, &default))
}

/// Installed printers, each `lpstat` call limited to `timeout`.
pub fn query_printers(timeout: Duration) -> Result<Vec<Printer>, PrintSystemNotAnswering> {
    query_printers_with(|args| run_with_timeout("lpstat", args, timeout))
}

/// Installed printers (blocks up to a few seconds; call from a worker thread). A print
/// system that does not answer lists none.
pub fn list_printers() -> Vec<Printer> {
    query_printers(PRINTER_QUERY_TIMEOUT).unwrap_or_default()
}

/// Open a URL or file with the desktop's handler (`xdg-open`), without a shell.
///
/// A target starting with `-` would be read by `xdg-open` as an option (`--help` ...), so
/// it is refused; callers pass absolute paths or URLs with a scheme.
pub fn open_uri(target: &str) -> std::io::Result<()> {
    if target.is_empty() || target.starts_with('-') {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("not a file or link that can be opened: {target:?}"),
        ));
    }
    let child = Command::new("xdg-open")
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    reap(child);
    Ok(())
}

/// Open the folder containing `path` in the file manager.
pub fn open_containing_folder(path: &Path) -> std::io::Result<()> {
    let folder = path.parent().unwrap_or(Path::new("/"));
    open_uri(&folder.to_string_lossy())
}

/// Start another Axentra Word window (a new process; ARCHITECTURE.md "one process per
/// document window") with explicit arguments.
pub fn spawn_window(args: &[std::ffi::OsString]) -> std::io::Result<()> {
    let exe = window_executable(
        std::env::current_exe(),
        std::env::args_os().next().map(PathBuf::from),
        &|p| p.is_file(),
    )?;
    let child = Command::new(exe).args(args).stdin(Stdio::null()).spawn()?;
    reap(child);
    Ok(())
}

/// The program to start for a new window. After a package upgrade replaced the running
/// file, Linux reports `/opt/axentra/word/AxentraWord (deleted)`: the new program is at
/// the same path without the suffix. Falls back to the install path, then to `argv[0]`.
fn window_executable(
    current: std::io::Result<PathBuf>,
    argv0: Option<PathBuf>,
    exists: &dyn Fn(&Path) -> bool,
) -> std::io::Result<PathBuf> {
    const DELETED: &str = " (deleted)";
    let mut candidates = Vec::new();
    let mut error = None;
    match current {
        Ok(p) => {
            if let Some(stem) = p.to_str().and_then(|s| s.strip_suffix(DELETED)) {
                candidates.push(PathBuf::from(stem));
            }
            candidates.push(p);
        }
        Err(e) => error = Some(e),
    }
    candidates.push(Path::new(crate::identity::INSTALL_DIR).join(crate::identity::BINARY));
    if let Some(a) = argv0.filter(|a| a.components().count() > 1) {
        candidates.push(absolute_path(&a));
    }
    candidates.into_iter().find(|p| exists(p)).ok_or_else(|| {
        error.unwrap_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!(
                    "{} was not found (was it uninstalled or moved?)",
                    crate::identity::BINARY
                ),
            )
        })
    })
}

/// Wait for a child on a background thread so it never lingers as a zombie.
fn reap(mut child: std::process::Child) {
    let _ = std::thread::Builder::new()
        .name("reap-child".into())
        .spawn(move || {
            let _ = child.wait();
        });
}

/// The Fluent-style greeting on Backstage Home.
pub fn greeting(hour: u32) -> &'static str {
    match hour {
        5..=11 => "Good morning",
        12..=17 => "Good afternoon",
        _ => "Good evening",
    }
}

/// Whether the file chooser can reach the desktop portal over the session bus. When it
/// can't, rfd falls back to zenity, which ignores the starting folder and takes the file
/// name from `--filename` against its working directory.
pub fn file_portal_reachable() -> bool {
    session_bus_socket(
        std::env::var("DBUS_SESSION_BUS_ADDRESS").ok().as_deref(),
        std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .as_deref(),
    )
    .is_some_and(|socket| socket.exists())
}

/// The session bus socket an address names (`unix:path=...`), or the default one in the
/// runtime directory when no address is set. Abstract and TCP addresses count as
/// reachable (`None` is only returned when there is no bus to try).
fn session_bus_socket(address: Option<&str>, runtime: Option<&Path>) -> Option<PathBuf> {
    match address {
        Some(a) => {
            for part in a.split(';') {
                let Some(rest) = part.strip_prefix("unix:") else {
                    // tcp:, launchd: ...: let rfd try.
                    return Some(PathBuf::from("/"));
                };
                for kv in rest.split(',') {
                    if let Some(p) = kv.strip_prefix("path=") {
                        return Some(PathBuf::from(p));
                    }
                    if kv.starts_with("abstract=") {
                        return Some(PathBuf::from("/"));
                    }
                }
            }
            None
        }
        None => runtime.map(|r| r.join("bus")),
    }
}

/// What to give the file chooser as the file name so it starts in `dir` with `name`
/// filled in: the name, or for the zenity fallback (no portal) the full path, which is
/// the only way zenity takes a folder. `name` empty: the folder only (Open).
pub fn chooser_file_name(dir: &Path, name: &str, portal: bool) -> Option<String> {
    match (portal, name.is_empty()) {
        (true, true) => None,
        (true, false) => Some(name.to_owned()),
        (false, true) => Some(format!("{}/", dir.display())),
        (false, false) => Some(dir.join(name).display().to_string()),
    }
}

/// A file path made absolute against the current directory.
pub fn absolute_path(path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map(|cwd| cwd.join(path))
            .unwrap_or_else(|_| path.to_path_buf())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zenity_gets_the_folder_through_the_file_name() {
        let docs = Path::new("/home/u/Documents");
        assert_eq!(
            chooser_file_name(docs, "Document1.docx", true).as_deref(),
            Some("Document1.docx")
        );
        assert_eq!(
            chooser_file_name(docs, "Document1.docx", false).as_deref(),
            Some("/home/u/Documents/Document1.docx")
        );
        assert_eq!(chooser_file_name(docs, "", true), None);
        assert_eq!(
            chooser_file_name(docs, "", false).as_deref(),
            Some("/home/u/Documents/")
        );
        let run = Path::new("/run/user/1000");
        assert_eq!(
            session_bus_socket(Some("unix:path=/nonexistent"), Some(run)),
            Some(PathBuf::from("/nonexistent"))
        );
        assert_eq!(
            session_bus_socket(None, Some(run)),
            Some(PathBuf::from("/run/user/1000/bus"))
        );
        assert_eq!(session_bus_socket(None, None), None);
        assert!(session_bus_socket(Some("unix:abstract=/tmp/dbus-x,guid=1"), None).is_some());
    }

    #[test]
    fn new_windows_start_after_the_program_was_replaced() {
        let installed = Path::new("/opt/axentra/word/AxentraWord");
        let deleted = PathBuf::from("/opt/axentra/word/AxentraWord (deleted)");
        // dpkg renamed the new file over the running one.
        let on_disk = |p: &Path| p == installed;
        assert_eq!(
            window_executable(Ok(deleted.clone()), None, &on_disk).unwrap(),
            installed
        );
        // A build tree: the running file is still there.
        let dev = PathBuf::from("/tmp/x/target/release/AxentraWord");
        let dev_exists = |p: &Path| p == dev;
        assert_eq!(
            window_executable(Ok(dev.clone()), None, &dev_exists).unwrap(),
            dev
        );
        // Moved away without a replacement: the install path, else argv[0].
        let argv0 = PathBuf::from("/usr/bin/axentra-word");
        let only_argv0 = |p: &Path| p == argv0;
        assert_eq!(
            window_executable(Ok(deleted.clone()), Some(argv0.clone()), &only_argv0).unwrap(),
            argv0
        );
        // A bare argv[0] ("axentra-word") is not a path to try.
        let nothing = |_: &Path| false;
        let bare = Some(PathBuf::from("axentra-word"));
        assert!(window_executable(Ok(deleted), bare, &nothing).is_err());
        assert!(window_executable(Err(std::io::Error::other("no /proc")), None, &on_disk).is_ok());
    }

    #[test]
    fn portal_replies() {
        assert_eq!(
            parse_portal("(<uint32 1>,)\n"),
            Some(SystemScheme(Some(true)))
        );
        assert_eq!(
            parse_portal("(<<uint32 2>>,)"),
            Some(SystemScheme(Some(false)))
        );
        assert_eq!(parse_portal("(<uint32 0>,)"), Some(SystemScheme(None)));
        assert_eq!(parse_portal("(<uint32 7>,)"), Some(SystemScheme(None)));
        assert_eq!(parse_portal("Error: GDBus.Error"), None);
    }

    #[test]
    fn gnome_replies() {
        assert_eq!(
            parse_gnome("'prefer-dark'\n"),
            Some(SystemScheme(Some(true)))
        );
        assert_eq!(
            parse_gnome(" 'prefer-light'"),
            Some(SystemScheme(Some(false)))
        );
        assert_eq!(parse_gnome("'default'"), Some(SystemScheme(None)));
        assert_eq!(parse_gnome("No such key"), None);
    }

    #[test]
    fn gsettings_scalars() {
        assert_eq!(parse_bool("true\n"), Some(true));
        assert_eq!(parse_bool("'x'"), None);
        assert_eq!(parse_int("1200\n"), Some(1200));
        assert_eq!(parse_int("int32 10"), Some(10));
        assert_eq!(parse_int("uint32 400"), Some(400));
        assert_eq!(parse_int("nope"), None);
    }

    /// A window ended by a signal or a lost display runs no `Drop`: its `gsettings monitor`
    /// must still go (it used to be left running for the rest of the session).
    #[test]
    fn tied_children_end_with_the_thread_that_started_them() {
        use std::os::unix::process::ExitStatusExt as _;
        // A stand-in child (test code: not one of crate::programs::RUNTIME_PROGRAMS).
        let mut child = std::thread::spawn(move || {
            tie_to_parent(Command::new("sleep").arg("30").stdin(Stdio::null()))
                .spawn()
                .expect("sleep")
        })
        .join()
        .unwrap();
        let t = std::time::Instant::now();
        let status = loop {
            if let Some(s) = child.try_wait().unwrap() {
                break s;
            }
            if t.elapsed() > Duration::from_secs(10) {
                let _ = child.kill();
                let _ = child.wait();
                panic!("the child outlived the thread that started it");
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        assert_eq!(status.signal(), Some(libc::SIGTERM));
    }

    #[test]
    fn language_names() {
        assert_eq!(language_display_name("en_US"), "English (United States)");
        assert_eq!(language_display_name("en-GB"), "English (United Kingdom)");
        assert_eq!(language_display_name("de"), "German");
        assert_eq!(language_display_name("fr_LU"), "French (LU)");
        assert_eq!(language_display_name("xx_YY"), "xx_YY");
    }

    #[test]
    fn printer_parsing() {
        assert!(parse_printers("", "no system default destination\n").is_empty());
        let p = parse_printers("Office\nPDF\n", "system default destination: PDF\n");
        assert_eq!(
            p,
            vec![
                Printer {
                    name: "Office".into(),
                    is_default: false
                },
                Printer {
                    name: "PDF".into(),
                    is_default: true
                }
            ]
        );
    }

    /// QA: Print with a CUPS server that did not answer froze the window for a minute
    /// (two `lpstat` calls of ~30 s each) and then said "No printers are installed".
    #[test]
    fn a_print_system_that_does_not_answer_is_reported_not_listed_as_empty() {
        use std::cell::RefCell;
        let asked = RefCell::new(Vec::new());
        let r = query_printers_with(|args| {
            asked.borrow_mut().push(args.join(" "));
            RunOutcome::TimedOut
        });
        assert_eq!(r, Err(PrintSystemNotAnswering));
        // `lpstat -d` is not asked once `-e` timed out.
        assert_eq!(*asked.borrow(), vec!["-e".to_owned()]);

        let r = query_printers_with(|args| match args {
            ["-e"] => RunOutcome::Success("Office\n".into()),
            _ => RunOutcome::TimedOut,
        });
        assert_eq!(r, Err(PrintSystemNotAnswering));

        // No lpstat (CUPS not installed) or no destinations: an empty list, no error.
        assert_eq!(query_printers_with(|_| RunOutcome::Failed), Ok(Vec::new()));
        let r = query_printers_with(|args| match args {
            ["-e"] => RunOutcome::Success(String::new()),
            _ => panic!("-d asked without destinations"),
        });
        assert_eq!(r, Ok(Vec::new()));
        let r = query_printers_with(|args| match args {
            ["-e"] => RunOutcome::Success("Office\nPDF\n".into()),
            _ => RunOutcome::Success("system default destination: Office\n".into()),
        })
        .unwrap();
        assert!(r[0].is_default && r[0].name == "Office" && !r[1].is_default);
    }

    #[test]
    fn programs_run_with_a_time_limit() {
        let t = std::time::Instant::now();
        assert_eq!(
            run_with_timeout("sleep", &["10"], Duration::from_millis(200)),
            RunOutcome::TimedOut
        );
        assert!(t.elapsed() < Duration::from_secs(5), "{:?}", t.elapsed());
        assert_eq!(
            run_with_timeout("printf", &["a\\nb"], Duration::from_secs(10)),
            RunOutcome::Success("a\nb".into())
        );
        assert_eq!(
            run_with_timeout("false", &[], Duration::from_secs(10)),
            RunOutcome::Failed
        );
        assert_eq!(
            run_with_timeout(
                "/nonexistent/axentra-word-no-such-program",
                &[],
                Duration::from_secs(1)
            ),
            RunOutcome::Failed
        );
        // Output larger than a pipe buffer does not stall the child.
        match run_with_timeout(
            "head",
            &["-c", "200000", "/dev/zero"],
            Duration::from_secs(10),
        ) {
            RunOutcome::Success(s) => assert_eq!(s.len(), 200_000),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn option_like_targets_are_not_passed_to_xdg_open() {
        for bad in ["", "-h", "--help", "--version"] {
            let err = open_uri(bad).expect_err(bad);
            assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
        }
    }

    #[test]
    fn greetings() {
        assert_eq!(greeting(8), "Good morning");
        assert_eq!(greeting(13), "Good afternoon");
        assert_eq!(greeting(22), "Good evening");
        assert_eq!(greeting(2), "Good evening");
    }
}
