//! What the page needs to know about this machine, and the few places the terminal writes
//! outside its own settings: the default-terminal choice and the compositor blur hint.
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{json, Value as J};

pub const DESKTOP_ID: &str = "axentra-terminal.desktop";
pub const BLUR_UUID: &str = "axentra-terminal-blur@mecmwithshawn.github.io";

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

/// AXENTRA_TERMINAL_HOME moves everything the app writes (tests use a private one).
fn test_home() -> Option<PathBuf> {
    std::env::var_os("AXENTRA_TERMINAL_HOME").map(PathBuf::from)
}

fn xdg(var: &str, fallback: &str) -> PathBuf {
    std::env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home().join(fallback))
}

pub fn config_dir() -> PathBuf {
    test_home().map(|h| h.join("config")).unwrap_or_else(|| xdg("XDG_CONFIG_HOME", ".config").join("axentra-terminal"))
}

pub fn data_dir() -> PathBuf {
    test_home().map(|h| h.join("data")).unwrap_or_else(|| xdg("XDG_DATA_HOME", ".local/share").join("axentra-terminal"))
}

fn state_dir() -> PathBuf {
    test_home().map(|h| h.join("state")).unwrap_or_else(|| xdg("XDG_STATE_HOME", ".local/state").join("axentra-terminal"))
}

/// ~/.config itself (where xdg-terminals.list lives).
fn user_config_root() -> PathBuf {
    test_home().map(|h| h.join("xdg-config")).unwrap_or_else(|| xdg("XDG_CONFIG_HOME", ".config"))
}

pub fn settings_path() -> PathBuf {
    config_dir().join("settings.json")
}

pub fn read_settings() -> (J, Option<String>) {
    match std::fs::read_to_string(settings_path()) {
        Err(_) => (J::Null, None),
        Ok(text) => match serde_json::from_str::<J>(&strip_comments(&text)) {
            Ok(v) => (v, None),
            Err(e) => (J::Null, Some(format!("settings.json: {e}"))),
        },
    }
}

/// settings.json may carry // and /* */ comments, as Windows Terminal's does.
fn strip_comments(s: &str) -> String {
    let (mut out, mut chars) = (String::with_capacity(s.len()), s.chars().peekable());
    let mut in_str = false;
    while let Some(c) = chars.next() {
        if in_str {
            out.push(c);
            if c == '\\' {
                if let Some(n) = chars.next() {
                    out.push(n);
                }
            } else if c == '"' {
                in_str = false;
            }
            continue;
        }
        match (c, chars.peek()) {
            ('"', _) => {
                in_str = true;
                out.push(c);
            }
            ('/', Some('/')) => {
                for n in chars.by_ref() {
                    if n == '\n' {
                        out.push('\n');
                        break;
                    }
                }
            }
            ('/', Some('*')) => {
                chars.next();
                let mut prev = ' ';
                for n in chars.by_ref() {
                    if prev == '*' && n == '/' {
                        break;
                    }
                    prev = n;
                }
            }
            _ => out.push(c),
        }
    }
    out
}

/// Serializes this process's writes: each IPC request runs on its own thread, so two saves can
/// arrive at once.
static WRITE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Replaces `path` with `bytes` so readers find the old file or the new one, never a mix. The
/// bytes go to a new temp file beside it (O_CREAT|O_EXCL, mode 0600, random name), which is
/// fsynced and renamed over `path`; then the directory is fsynced so the rename survives a crash.
/// Every writer has its own temp file, so other processes (other windows) can't overwrite or
/// rename each other's data: the last rename wins, with a whole file.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let _serial = WRITE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    replace_file(path, bytes)
}

fn replace_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind, Write};
    use std::os::unix::fs::OpenOptionsExt;
    let name = path.file_name().ok_or_else(|| Error::new(ErrorKind::InvalidInput, "no file name"))?;
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let mut collisions = 0;
    let (tmp, mut file) = loop {
        let mut tmp_name = std::ffi::OsString::from(".");
        tmp_name.push(name);
        tmp_name.push(format!(".{:016x}.tmp", random_u64()));
        let tmp = dir.join(tmp_name);
        match std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp) {
            Ok(file) => break (tmp, file),
            Err(e) if e.kind() == ErrorKind::AlreadyExists && collisions < 16 => collisions += 1,
            Err(e) => return Err(e),
        }
    };
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(e) = written.and_then(|()| std::fs::rename(&tmp, path)) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    // Some filesystems can't fsync a directory (EINVAL); the file itself is already on disk.
    match std::fs::File::open(dir).and_then(|d| d.sync_all()) {
        Err(e) if e.raw_os_error() == Some(libc::EINVAL) => Ok(()),
        done => done,
    }
}

/// A temp-file suffix from the kernel's random source; if that fails, the time, pid and a
/// counter (O_EXCL keeps names unique either way).
fn random_u64() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    let mut b = [0u8; 8];
    // SAFETY: getrandom writes at most b.len() bytes into b.
    if unsafe { libc::getrandom(b.as_mut_ptr().cast(), b.len(), 0) } == b.len() as isize {
        return u64::from_ne_bytes(b);
    }
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos() as u64);
    nanos ^ (u64::from(std::process::id()) << 32) ^ COUNTER.fetch_add(1, Ordering::Relaxed).wrapping_mul(0x9E37_79B9_7F4A_7C15)
}

pub fn save_settings(v: &J) -> Result<(), String> {
    let mut text = serde_json::to_string_pretty(v).map_err(|e| e.to_string())?;
    text.push('\n');
    write_atomic(&settings_path(), text.as_bytes()).map_err(|e| e.to_string())
}

pub fn settings_mtime() -> u128 {
    std::fs::metadata(settings_path())
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

fn which(name: &str) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    // Launched from the desktop, PATH may lack the user's own bin folders.
    dirs.extend([home().join(".local/bin"), home().join("bin"), PathBuf::from("/opt/microsoft/powershell/7"), PathBuf::from("/snap/bin")]);
    dirs.into_iter().map(|d| d.join(name)).find(|p| {
        use std::os::unix::fs::PermissionsExt;
        p.metadata().map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0).unwrap_or(false)
    })
}

fn login_shell() -> Option<String> {
    // SAFETY: getpwuid returns a pointer into static storage, read at once.
    unsafe {
        let pw = libc::getpwuid(libc::getuid());
        if pw.is_null() || (*pw).pw_shell.is_null() {
            return None;
        }
        Some(std::ffi::CStr::from_ptr((*pw).pw_shell).to_string_lossy().into_owned())
    }
}

/// Profiles generated from what's installed, in Windows Terminal's spirit: each login shell in
/// /etc/shells, PowerShell, and the hosts in ~/.ssh/config.
pub fn detected_profiles() -> Vec<J> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let shells = std::fs::read_to_string("/etc/shells").unwrap_or_default();
    let login = login_shell();
    let named = [
        ("bash", "Bash", "bash"),
        ("zsh", "Zsh", "zsh"),
        ("fish", "Fish", "fish"),
        ("nu", "Nushell", "nu"),
        ("tcsh", "Tcsh", "generic"),
        ("ksh", "Ksh", "generic"),
        ("xonsh", "Xonsh", "generic"),
    ];
    let mut paths: Vec<String> = login.iter().cloned().collect();
    paths.extend(shells.lines().map(str::trim).filter(|l| l.starts_with('/')).map(String::from));
    for path in paths {
        let base = Path::new(&path).file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
        let Some((_, name, icon)) = named.iter().find(|(b, _, _)| *b == base) else { continue };
        if !Path::new(&path).exists() || !seen.insert(base.clone()) {
            continue;
        }
        out.push(json!({ "id": format!("auto.{base}"), "name": name, "commandline": base, "icon": icon, "source": "auto",
                         "login": login.as_deref().is_some_and(|l| Path::new(l).file_name() == Path::new(&path).file_name()) }));
    }
    if let Some(p) = which("pwsh").or_else(|| which("pwsh-preview")) {
        out.push(json!({ "id": "auto.pwsh", "name": "PowerShell", "commandline": p.display().to_string(), "icon": "pwsh", "source": "auto",
                         "colorScheme": "Campbell Powershell" }));
    }
    if let Some(p) = which("python3") {
        out.push(json!({ "id": "auto.python", "name": "Python", "commandline": p.display().to_string(), "icon": "python", "source": "auto", "hidden": true }));
    }
    for host in ssh_hosts() {
        out.push(json!({ "id": format!("auto.ssh.{host}"), "name": format!("SSH: {host}"), "commandline": format!("ssh {host}"),
                         "icon": "ssh", "source": "auto" }));
    }
    out
}

fn ssh_hosts() -> Vec<String> {
    let text = std::fs::read_to_string(home().join(".ssh/config")).unwrap_or_default();
    let mut hosts = Vec::new();
    for line in text.lines() {
        let mut words = line.split_whitespace();
        if words.next().is_some_and(|w| w.eq_ignore_ascii_case("host")) {
            for h in words {
                if !h.contains(['*', '?', '!']) && !hosts.contains(&h.to_string()) {
                    hosts.push(h.to_string());
                }
            }
        }
    }
    hosts
}

pub fn mono_fonts() -> Vec<String> {
    let out = Command::new("fc-list").args([":spacing=mono", "family"]).output().map(|o| o.stdout).unwrap_or_default();
    let mut fams: Vec<String> = String::from_utf8_lossy(&out)
        .lines()
        .filter_map(|l| l.split(',').next())
        .map(|f| f.trim().to_string())
        .filter(|f| !f.is_empty() && !f.contains("Emoji") && !f.contains("SignWriting"))
        .collect();
    fams.sort_by_key(|f| f.to_lowercase());
    fams.dedup();
    fams
}

fn gsettings_get(schema: &str, key: &str) -> Option<String> {
    let o = Command::new("gsettings").args(["get", schema, key]).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).trim().trim_matches('\'').to_string())
}

/// The desktop background, for the Mica material.
pub fn wallpaper() -> Option<PathBuf> {
    let dark = gsettings_get("org.gnome.desktop.interface", "color-scheme").is_some_and(|s| s.contains("dark"));
    let keys: &[&str] = if dark { &["picture-uri-dark", "picture-uri"] } else { &["picture-uri", "picture-uri-dark"] };
    keys.iter().find_map(|k| {
        let uri = gsettings_get("org.gnome.desktop.background", k)?;
        let path = PathBuf::from(percent_decode(uri.strip_prefix("file://")?));
        path.is_file().then_some(path)
    })
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn system_dark() -> bool {
    gsettings_get("org.gnome.desktop.interface", "color-scheme").is_some_and(|s| s.contains("dark"))
}

// ------------------------------------------------------------------ default terminal

fn terminals_list() -> PathBuf {
    user_config_root().join("xdg-terminals.list")
}

pub fn default_terminal_status() -> J {
    let alt = std::fs::canonicalize("/etc/alternatives/x-terminal-emulator").ok().map(|p| p.display().to_string());
    let list = std::fs::read_to_string(terminals_list()).unwrap_or_default();
    let first = list.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#')).map(String::from);
    let exec = if test_home().is_some() { None } else { gsettings_get("org.gnome.desktop.default-applications.terminal", "exec") };
    let ours = |s: &Option<String>| s.as_deref().is_some_and(|s| s.contains("axentra-terminal") || s.contains("AxentraTerminal"));
    json!({
        "alternative": alt,
        "alternativeIsOurs": ours(&alt),
        "xdgFirst": first,
        "xdgIsOurs": ours(&first),
        "gnomeExec": exec,
        "isDefault": ours(&first) && (ours(&alt) || exec.as_deref() == Some("axentra-terminal")),
    })
}

/// Makes Axentra Terminal (or GNOME Terminal) the user's terminal: xdg-terminals.list for apps
/// that launch "Terminal=true" entries, and GNOME's terminal key for Ctrl+Alt+T. The
/// system-wide x-terminal-emulator alternative is the package's, set when it's installed.
pub fn set_default_terminal(on: bool) -> J {
    let path = terminals_list();
    let old = std::fs::read_to_string(&path).unwrap_or_default();
    let backup = state_dir().join("xdg-terminals.list.before-axentra");
    if on && !backup.exists() {
        let _ = std::fs::create_dir_all(state_dir());
        let _ = std::fs::write(&backup, &old);
    }
    let mut lines: Vec<String> = old.lines().map(String::from).filter(|l| l.trim() != DESKTOP_ID).collect();
    if on {
        lines.insert(0, DESKTOP_ID.into());
    } else if !lines.iter().any(|l| !l.trim().is_empty() && !l.starts_with('#')) {
        lines.push("org.gnome.Terminal.desktop".into());
    }
    let mut text = lines.join("\n");
    text.push('\n');
    let wrote = write_atomic(&path, text.as_bytes()).is_ok();
    if test_home().is_none() {
        let exec = if on { "axentra-terminal" } else { "x-terminal-emulator" };
        let _ = Command::new("gsettings").args(["set", "org.gnome.desktop.default-applications.terminal", "exec", exec]).status();
        let _ = Command::new("gsettings").args(["set", "org.gnome.desktop.default-applications.terminal", "exec-arg", "-e"]).status();
    }
    let mut st = default_terminal_status();
    st["ok"] = json!(wrote);
    st
}

// ------------------------------------------------------------------ compositor blur

/// The GNOME Shell helper blurs what's behind Axentra Terminal windows (true acrylic). It
/// reads this file; the page rewrites it when the active profile's acrylic setting changes.
pub fn set_blur(blur: bool, radius: u32) -> bool {
    let body = json!({ "blur": blur, "radius": radius.clamp(4, 120) });
    write_atomic(&config_dir().join("compositor.json"), body.to_string().as_bytes()).is_ok()
}

pub fn blur_status() -> J {
    let dirs = [
        home().join(".local/share/gnome-shell/extensions").join(BLUR_UUID),
        PathBuf::from("/usr/share/gnome-shell/extensions").join(BLUR_UUID),
    ];
    let installed = dirs.iter().any(|d| d.join("metadata.json").is_file());
    let enabled = gsettings_get("org.gnome.shell", "enabled-extensions").is_some_and(|s| s.contains(BLUR_UUID));
    let session = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    // "ACTIVE" (or 1) once GNOME Shell has the extension running.
    let state = Command::new("gnome-extensions")
        .args(["info", BLUR_UUID])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .and_then(|s| s.lines().find_map(|l| l.trim().strip_prefix("State:").map(|v| v.trim().to_string())));
    json!({ "installed": installed, "enabled": enabled, "state": state, "gnome": session.contains("GNOME") })
}

pub fn enable_blur_extension() -> J {
    if test_home().is_none() {
        let _ = Command::new("gnome-extensions").args(["enable", BLUR_UUID]).status();
        // Not yet known to a running Wayland shell: add it to the list for the next sign-in.
        if !blur_status()["enabled"].as_bool().unwrap_or(false) {
            if let Some(cur) = gsettings_get("org.gnome.shell", "enabled-extensions") {
                let mut list: Vec<String> =
                    cur.trim_start_matches("@as ").trim_matches(['[', ']']).split(',').map(|s| s.trim().trim_matches('\'').to_string()).filter(|s| !s.is_empty()).collect();
                list.push(BLUR_UUID.into());
                let v = format!("[{}]", list.iter().map(|s| format!("'{s}'")).collect::<Vec<_>>().join(", "));
                let _ = Command::new("gsettings").args(["set", "org.gnome.shell", "enabled-extensions", &v]).status();
            }
        }
    }
    blur_status()
}

// ------------------------------------------------------------------ opening things

pub fn open_external(target: &str) -> bool {
    let ok = target.starts_with("http://") || target.starts_with("https://") || target.starts_with("mailto:") || target.starts_with("file://")
        || target.starts_with('/');
    ok && Command::new("gio").arg("open").arg(target).spawn().is_ok()
}

/// Splits a profile's command line the way a shell would for plain words and quotes. Anything
/// needing a real shell (pipes, $vars, globs) runs through `sh -c`.
pub fn split_commandline(s: &str) -> Vec<String> {
    let s = s.trim();
    if s.chars().any(|c| "|&;<>()$`*?[]{}~".contains(c)) {
        return vec!["/bin/sh".into(), "-c".into(), s.into()];
    }
    let (mut out, mut cur, mut quote, mut any) = (Vec::new(), String::new(), None::<char>, false);
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some('"'), '\\') => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            (Some(_), c) => cur.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                any = true;
            }
            (None, '\\') => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            }
            (None, c) if c.is_whitespace() => {
                if !cur.is_empty() || any {
                    out.push(std::mem::take(&mut cur));
                }
                any = false;
            }
            (None, c) => cur.push(c),
        }
    }
    if !cur.is_empty() || any {
        out.push(cur);
    }
    out
}

pub fn expand_dir(d: &str) -> String {
    if d == "~" || d == "%USERPROFILE%" {
        return home().display().to_string();
    }
    if let Some(rest) = d.strip_prefix("~/") {
        return home().join(rest).display().to_string();
    }
    d.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commandlines_split_like_a_shell() {
        assert_eq!(split_commandline("pwsh -NoLogo"), ["pwsh", "-NoLogo"]);
        assert_eq!(split_commandline(r#"ssh "my host" -p 22"#), ["ssh", "my host", "-p", "22"]);
        assert_eq!(split_commandline("bash -c 'echo hi'"), ["bash", "-c", "echo hi"]);
        assert_eq!(split_commandline("htop | less"), ["/bin/sh", "-c", "htop | less"]);
        assert_eq!(split_commandline(r#"a "" b"#), ["a", "", "b"]);
    }

    #[test]
    fn settings_comments_are_ignored() {
        let v: J = serde_json::from_str(&strip_comments("{ // hi\n \"a\": \"//x\", /* c */ \"b\": 1 }")).unwrap();
        assert_eq!(v["a"], "//x");
        assert_eq!(v["b"], 1);
    }

    #[test]
    fn wallpaper_uris_decode() {
        assert_eq!(percent_decode("/home/u/My%20Pics/a.jpg"), "/home/u/My Pics/a.jpg");
        assert_eq!(percent_decode("/a%2"), "/a%2");
    }

    /// Saves from threads of this process (serialized by the lock) and from writers that skip it,
    /// as other windows' processes do (own temp files), all succeed and land whole: every read is
    /// one writer's complete file, and no temp file is left behind.
    #[test]
    fn concurrent_saves_never_mix_or_fail() {
        use std::os::unix::fs::PermissionsExt;
        use std::sync::atomic::{AtomicBool, Ordering};
        let dir = std::env::temp_dir().join(format!("axt-atomic-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("settings.json");
        write_atomic(&path, b"start").unwrap();
        // Writer w writes its own letter, 64 KiB plus the round number.
        let payload = |w: usize, round: usize| vec![b'a' + w as u8; (64 << 10) + round];
        let whole = |b: &[u8]| b == b"start" || (b.len() >= 64 << 10 && b.len() < (64 << 10) + 100 && b.iter().all(|&c| c == b[0]));
        let done = AtomicBool::new(false);
        std::thread::scope(|s| {
            let reader = s.spawn(|| {
                let mut reads = 0;
                while !done.load(Ordering::SeqCst) {
                    let b = std::fs::read(&path).expect("settings.json is always there");
                    assert!(whole(&b), "mixed or partial file: {} bytes", b.len());
                    reads += 1;
                }
                reads
            });
            let writers: Vec<_> = (0..8)
                .map(|w| {
                    let path = &path;
                    s.spawn(move || {
                        for round in 0..100 {
                            let r = if w % 2 == 0 { write_atomic(path, &payload(w, round)) } else { replace_file(path, &payload(w, round)) };
                            r.expect("save failed");
                        }
                    })
                })
                .collect();
            for t in writers {
                t.join().unwrap();
            }
            done.store(true, Ordering::SeqCst);
            assert!(reader.join().unwrap() > 0);
        });
        assert!(whole(&std::fs::read(&path).unwrap()));
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left, [std::ffi::OsString::from("settings.json")]);
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
