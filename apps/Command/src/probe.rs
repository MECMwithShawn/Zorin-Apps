//! What's true about each app right now: installed version, running, service, source
//! version and git state, a newer installer in dist/, public docs version, and the
//! "needs attention" notes derived from those.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::registry::AppDef;
use crate::win;

// ---------------------------------------------------------------- versions

/// A version split the Debian way, `[epoch:]upstream[-revision]`; `epoch` and `revision`
/// are None when the version doesn't name them. A leading "v" before a digit is dropped
/// (tags such as "v0.5.2").
struct Version<'a> {
    epoch: Option<u64>,
    upstream: &'a str,
    revision: Option<&'a str>,
}

fn parse_version(v: &str) -> Version<'_> {
    let v = v.trim();
    let v = v.strip_prefix(['v', 'V']).filter(|r| r.starts_with(|c: char| c.is_ascii_digit())).unwrap_or(v);
    // dpkg: the epoch ends at the first ':', the revision starts after the last '-'.
    let (epoch, rest) = match v.split_once(':') {
        Some((e, rest)) if !e.is_empty() && e.bytes().all(|b| b.is_ascii_digit()) => (e.parse().ok(), rest),
        _ => (None, v),
    };
    let (upstream, revision) = match rest.rsplit_once('-') {
        Some((u, r)) => (u, Some(r)),
        None => (rest, None),
    };
    Version { epoch, upstream, revision }
}

/// dpkg's verrevcmp: alternate non-digit and digit runs. Non-digits compare by
/// `order` (letters before other characters, '~' before everything, even the end of the
/// string); digit runs compare as numbers.
fn cmp_part(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering::*;
    fn order(c: Option<u8>) -> i32 {
        match c {
            None => 0,
            Some(c) if c.is_ascii_digit() => 0,
            Some(c) if c.is_ascii_alphabetic() => c as i32,
            Some(b'~') => -1,
            Some(c) => c as i32 + 256,
        }
    }
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let (mut i, mut j) = (0, 0);
    let digit = |s: &[u8], k: usize| s.get(k).is_some_and(u8::is_ascii_digit);
    let other = |s: &[u8], k: usize| s.get(k).is_some_and(|c| !c.is_ascii_digit());
    while i < a.len() || j < b.len() {
        while other(a, i) || other(b, j) {
            let (x, y) = (order(a.get(i).copied()), order(b.get(j).copied()));
            if x != y {
                return x.cmp(&y);
            }
            i += 1;
            j += 1;
        }
        while a.get(i) == Some(&b'0') {
            i += 1;
        }
        while b.get(j) == Some(&b'0') {
            j += 1;
        }
        let mut first_diff = Equal;
        while digit(a, i) && digit(b, j) {
            if first_diff == Equal {
                first_diff = a[i].cmp(&b[j]);
            }
            i += 1;
            j += 1;
        }
        if digit(a, i) {
            return Greater;
        }
        if digit(b, j) {
            return Less;
        }
        if first_diff != Equal {
            return first_diff;
        }
    }
    Equal
}

/// Debian version order, as `dpkg --compare-versions`: epoch, then upstream version, then
/// revision ("0.3.8~rust-preview.12" < "0.3.8" < "0.3.8-1" < "0.3.8-2" < "1:0.1-1").
/// A missing epoch is 0 and a missing revision sorts like "0". Plain dotted versions
/// ("0.10.0" > "0.9.3") compare number by number.
pub fn cmp_versions(a: &str, b: &str) -> std::cmp::Ordering {
    cmp_parsed(&parse_version(a), &parse_version(b))
}

fn cmp_parsed(a: &Version, b: &Version) -> std::cmp::Ordering {
    a.epoch.unwrap_or(0).cmp(&b.epoch.unwrap_or(0))
        .then_with(|| cmp_part(a.upstream, b.upstream))
        .then_with(|| cmp_part(a.revision.unwrap_or(""), b.revision.unwrap_or("")))
}

fn newer(a: &str, b: &str) -> bool {
    cmp_versions(a, b) == std::cmp::Ordering::Greater
}

/// Whether an offered version (a GitHub release: its .deb's Debian version, or the tag's
/// version for other assets; a .deb in dist/) is newer than the installed version it is
/// compared with (`update_base`): the one comparison behind every update offer, the details
/// panel, Horizon's app list and the tray.
///
/// Neither names an epoch (tags never do, and .deb file names leave it out), so an offer
/// without one takes the installed version's. A tag without a Debian revision
/// ("horizon-v0.6.3") sorts below every revision of the same upstream version, so it is
/// only offered when its upstream version is newer than the installed upstream (0.6.3-2 is
/// not behind 0.6.3; 0.6.3-3 is ahead of 0.6.3-2). A release whose .deb is named
/// axentra-horizon_0.6.3-3_amd64.deb offers 0.6.3-3 (`store::pick`).
pub fn newer_than_installed(offered: &str, installed: &str) -> bool {
    let installed = parse_version(installed);
    let mut offered = parse_version(offered);
    offered.epoch = offered.epoch.or(installed.epoch);
    cmp_parsed(&offered, &installed) == std::cmp::Ordering::Greater
}

/// Whether a .deb's control-file Version is the version its file name gives. File names
/// leave the epoch out, so the name's version takes the control file's epoch.
pub fn same_package_version(file_name_version: &str, control_version: &str) -> bool {
    let control = parse_version(control_version);
    let mut named = parse_version(file_name_version);
    named.epoch = named.epoch.or(control.epoch);
    cmp_parsed(&named, &control) == std::cmp::Ordering::Equal
}

/// The version in a project file, by file type.
pub fn source_version(file: &Path) -> Option<String> {
    let text = std::fs::read_to_string(file).ok()?;
    let text = text.trim_start_matches('\u{feff}');
    let name = file.file_name()?.to_string_lossy().to_lowercase();
    if name.ends_with(".json") {
        return serde_json::from_str::<Value>(text).ok()?.get("version")?.as_str().map(str::to_string);
    }
    if name.ends_with(".csproj") || name.ends_with(".props") || name.ends_with(".xml") {
        let s = text.find("<Version>")? + "<Version>".len();
        let e = text[s..].find('<')? + s;
        return Some(text[s..e].trim().to_string());
    }
    // TOML (Cargo.toml, pyproject.toml): the first `version = "x"` line.
    for line in text.lines() {
        let l = line.trim();
        if let Some(rest) = l.strip_prefix("version") {
            let rest = rest.trim_start();
            if let Some(v) = rest.strip_prefix('=') {
                let v = v.trim().trim_matches('"').trim_matches('\'');
                if !v.is_empty() && v.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                    return Some(v.to_string());
                }
            }
        }
    }
    None
}

// ---------------------------------------------------------------- git (cached)

static GIT_CACHE: Mutex<Option<HashMap<PathBuf, (Instant, Value)>>> = Mutex::new(None);
const GIT_TTL: Duration = Duration::from_secs(20);

pub fn forget_git_cache() {
    *GIT_CACHE.lock().unwrap() = None;
}

fn git_info(dir: &Path) -> Value {
    {
        let g = GIT_CACHE.lock().unwrap();
        if let Some((t, v)) = g.as_ref().and_then(|m| m.get(dir)) {
            if t.elapsed() < GIT_TTL {
                return v.clone();
            }
        }
    }
    let v = git_info_uncached(dir);
    GIT_CACHE.lock().unwrap().get_or_insert_with(HashMap::new).insert(dir.to_path_buf(), (Instant::now(), v.clone()));
    v
}

fn git_info_uncached(dir: &Path) -> Value {
    let d = dir.display().to_string();
    let git = |args: &[&str]| {
        let mut a = vec!["-C", d.as_str()];
        a.extend_from_slice(args);
        win::run_quiet("git", &a)
    };
    let Some(top) = git(&["rev-parse", "--show-toplevel"]) else { return Value::Null };
    let branch = git(&["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_default();
    let last = git(&["log", "-1", "--format=%h%x1f%cs%x1f%s"]).unwrap_or_default();
    let mut lp = last.splitn(3, '\u{1f}');
    let (commit, date, subject) = (lp.next().unwrap_or(""), lp.next().unwrap_or(""), lp.next().unwrap_or(""));
    // Only changes under this app's folder count (PDF lives inside the REA repo).
    let status = git(&["status", "--porcelain", "--", "."]).unwrap_or_default();
    let dirty = status.lines().filter(|l| !l.trim().is_empty()).count();
    let remotes = git(&["remote"]).unwrap_or_default();
    let upstream = git(&["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"]);
    let (mut ahead, mut behind) = (Value::Null, Value::Null);
    if upstream.is_some() {
        if let Some(c) = git(&["rev-list", "--left-right", "--count", "@{u}...HEAD"]) {
            let mut it = c.split_whitespace().map(|x| x.parse::<u64>().unwrap_or(0));
            behind = json!(it.next().unwrap_or(0));
            ahead = json!(it.next().unwrap_or(0));
        }
    }
    json!({
        "root": top.replace('/', "\\"),
        "branch": branch,
        "commit": commit,
        "date": date,
        "subject": subject,
        "dirty": dirty,
        "has_remote": !remotes.trim().is_empty(),
        "upstream": upstream,
        "ahead": ahead,
        "behind": behind,
    })
}

// ---------------------------------------------------------------- Edge extensions

/// Edge profiles that load the unpacked extension at `ext_dir`: [{profile, name, enabled}].
fn edge_extension(ext_dir: &Path, extension_id: Option<&str>) -> Vec<Value> {
    #[cfg(windows)]
    let roots = std::env::var_os("LOCALAPPDATA").map(|p|vec![("Edge",PathBuf::from(p).join(r"Microsoft\Edge\User Data"))]).unwrap_or_default();
    #[cfg(target_os="linux")]
    let roots = [("Edge","microsoft-edge"),("Brave","BraveSoftware/Brave-Browser"),("Chrome","google-chrome"),("Chromium","chromium")].into_iter().map(|(name,p)|(name,crate::win::config_home().join(p))).collect::<Vec<_>>();
    roots.into_iter().flat_map(|(browser,root)| browser_extensions(ext_dir,extension_id,&root,browser)).collect()
}
fn browser_extensions(ext_dir: &Path, extension_id: Option<&str>, user_data: &Path, browser: &str) -> Vec<Value> {
    let names: HashMap<String, String> = std::fs::read(user_data.join("Local State"))
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| v.pointer("/profile/info_cache").and_then(|c| c.as_object()).cloned())
        .map(|m| m.into_iter().map(|(k, v)| (k, v["name"].as_str().unwrap_or("").to_string())).collect())
        .unwrap_or_default();
    let want = norm(&ext_dir.display().to_string());
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(&user_data) else { return out };
    for e in rd.flatten() {
        let dir_name = e.file_name().to_string_lossy().to_string();
        if !(dir_name == "Default" || dir_name.starts_with("Profile ")) {
            continue;
        }
        for file in ["Secure Preferences", "Preferences"] {
            let Some(prefs) = std::fs::read(e.path().join(file)).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) else { continue };
            let Some(exts) = prefs.pointer("/extensions/settings").and_then(|v| v.as_object()) else { continue };
            let hit = exts.iter().find(|(id, v)| extension_id==Some(id.as_str()) || v["path"].as_str().is_some_and(|p| norm(p) == want));
            if let Some((id, v)) = hit {
                let reasons = &v["disable_reasons"];
                let disabled = match reasons {
                    Value::Array(a) => !a.is_empty(),
                    Value::Number(n) => n.as_u64().unwrap_or(0) != 0,
                    _ => false,
                } || v["state"].as_i64() == Some(0);
                out.push(json!({
                    "browser": browser,
                    "profile": dir_name,
                    "name": names.get(&dir_name).cloned().unwrap_or_else(|| dir_name.clone()),
                    "extension_id": id,
                    "enabled": !disabled,
                    "version": v["manifest"]["version"],
                }));
                break;
            }
        }
    }
    out
}

fn norm(p: &str) -> String {
    if cfg!(windows) { p.replace('/', "\\").trim_end_matches('\\').to_lowercase() } else { p.trim_end_matches('/').to_owned() }
}

// ---------------------------------------------------------------- dist & docs

fn valid_build_version(version: &str, deb: bool) -> bool {
    if !version.starts_with(|c: char| c.is_ascii_digit()) { return false; }
    #[cfg(target_os = "linux")]
    if deb {
        return version.len() <= 128
            && version.chars().all(|c| c.is_ascii_alphanumeric() || ".+~:-".contains(c))
            && std::process::Command::new("/usr/bin/dpkg")
                .args(["--validate-version", version])
                .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())
                .status().is_ok_and(|s| s.success());
    }
    let _ = deb;
    version.chars().all(|c| c.is_ascii_digit() || c == '.')
}

/// The installed version a .deb update is compared with: the installed package's own version.
/// Browsers report an extension's manifest version, which lacks the Debian revision (dpkg ranks
/// "0.6.3-1" above "0.6.3") and stays old until the browser reloads an upgraded package.
fn update_base<'a>(installed_version: Option<&'a str>, package_version: Option<&'a str>, deb: bool) -> Option<&'a str> {
    if deb { package_version.or(installed_version) } else { installed_version }
}

/// Whether a local build is newer than the installed version it is compared with.
fn update_ahead(candidate: &str, base: Option<&str>, installed: bool) -> bool {
    match base {
        Some(iv) => newer_than_installed(candidate, iv),
        None => !installed,
    }
}

/// Newest "<prefix><version><suffix>" file in the folder.
fn newest_build(dir: &Path, prefix: &str, suffix: &str) -> Option<(String, PathBuf)> {
    let mut best: Option<(String, PathBuf)> = None;
    let deb = suffix.ends_with(".deb");
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        if !e.path().is_file() { continue; }
        let name = e.file_name().to_string_lossy().to_string();
        let (Some(rest), true) = (name.strip_prefix(prefix), name.ends_with(suffix) && name.len() > prefix.len() + suffix.len()) else { continue };
        let ver = &rest[..rest.len() - suffix.len()];
        if !valid_build_version(ver, deb) {
            continue;
        }
        if best.as_ref().map_or(true, |(b, _)| newer(ver, b)) {
            best = Some((ver.to_string(), e.path()));
        }
    }
    best
}

/// Highest releases/<version>.md under the docs folder.
fn docs_version(docs: &Path) -> Option<String> {
    let mut best: Option<String> = None;
    for e in std::fs::read_dir(docs.join("releases")).ok()?.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if let Some(v) = name.strip_suffix(".md") {
            if v.chars().next().is_some_and(|c| c.is_ascii_digit()) && best.as_ref().map_or(true, |b| newer(v, b)) {
                best = Some(v.to_string());
            }
        }
    }
    best
}

// ---------------------------------------------------------------- tray-status.json

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Badge {
    pub danger: u64,
    pub review: u64,
    pub tooltip: Option<String>,
}

pub fn status_file(a: &AppDef) -> Option<PathBuf> {
    if let Some(f) = &a.status_file {
        return Some(a.path(f));
    }
    let short: String = a.name.trim().trim_start_matches("Axentra").chars().filter(|c| !c.is_whitespace()).collect();
    if short.is_empty() {
        return None;
    }
    #[cfg(target_os="linux")]
    return Some(crate::win::data_home().join(short.to_lowercase()).join("tray-status.json"));
    #[cfg(windows)]
    let local = std::env::var_os("LOCALAPPDATA")?;
    #[cfg(windows)]
    Some(PathBuf::from(local).join("Axentra").join(short).join("tray-status.json"))
}

/// The app's own counts (docs/TRAY-HOST.md). Ignored when older than a day and the app
/// isn't running, so a closed app doesn't leave a badge up forever.
pub fn badge(a: &AppDef, running: bool) -> Option<Badge> {
    let f = status_file(a)?;
    let v: Value = serde_json::from_slice(&std::fs::read(f).ok()?).ok()?;
    let updated = v["updated"].as_i64().unwrap_or(0);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    if !running && now - updated > 24 * 3600 {
        return None;
    }
    let b = Badge {
        danger: v["danger"].as_u64().unwrap_or(0),
        review: v["review"].as_u64().unwrap_or(0),
        tooltip: v["tooltip"].as_str().map(|s| s.chars().take(80).collect()).filter(|s: &String| !s.trim().is_empty()),
    };
    Some(b)
}

// ---------------------------------------------------------------- light checks (tray loop)

/// The installed version only, cheaply (uninstall entry or exe version; unpacked extensions
/// report their folder's manifest). For the background update check.
pub fn installed_version(a: &AppDef) -> Option<String> {
    let entry = a.install.uninstall_key.as_deref().and_then(win::uninstall_by_key)
        .or_else(|| a.install.display_name.as_deref().and_then(win::uninstall_by_name));
    if let Some(v) = entry.as_ref().and_then(|e| e.version.clone()) {
        return Some(v);
    }
    if let Some(exe) = a.install.exe.as_ref().map(|p| a.installed_exe(p)).filter(|p| p.is_file()) {
        return win::file_version(&exe).or(Some("0".into()));
    }
    if entry.is_some() {
        return Some("0".into());
    }
    let ext = a.install.extension_path.as_ref().map(|p| a.path(p))?;
    (!edge_extension(&ext,a.install.extension_id.as_deref()).is_empty()).then(|| source_version(&ext.join("manifest.json")).unwrap_or_else(|| "0".into()))
}

/// A newer installer release on GitHub than what's installed: Some(version). Compared like
/// the details panel's `release_ahead` (the installed package's version, `newer_than_installed`).
pub fn update_available(a: &AppDef) -> Option<String> {
    let iv = installed_version(a)?;
    let r = crate::store::latest(a)?;
    (r.installer && r.sha256.is_some() && newer_than_installed(&r.version, &iv)).then_some(r.version)
}

// ---------------------------------------------------------------- the status

pub fn status_all(apps: &[AppDef]) -> Vec<Value> {
    let procs = win::processes();
    std::thread::scope(|s| {
        let handles: Vec<_> = apps.iter().map(|a| s.spawn(|| status(a, &procs))).collect();
        handles.into_iter().map(|h| h.join().unwrap_or(Value::Null)).collect()
    })
}

/// Changes whenever the manifest's icon file changes, so the page asks for it again
/// instead of reusing the image it already holds for the same address.
fn icon_stamp(a: &AppDef) -> Option<String> {
    let meta = std::fs::metadata(a.path(a.icon.as_ref()?)).ok()?;
    let modified = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    // A file replaced with the same size and modified time (cp -p, package upgrades) still
    // has a new inode and change time on Unix.
    #[cfg(unix)]
    let replaced = {
        use std::os::unix::fs::MetadataExt;
        format!("-{:x}-{:x}.{:x}", meta.ino(), meta.ctime(), meta.ctime_nsec())
    };
    #[cfg(not(unix))]
    let replaced = String::new();
    Some(format!("{:x}-{:x}{replaced}", modified.as_nanos(), meta.len()))
}

pub fn status(a: &AppDef, procs: &HashMap<String, usize>) -> Value {
    let mut notes: Vec<Value> = Vec::new();
    let mut note = |level: &str, text: String, action: Option<&str>| {
        notes.push(json!({ "level": level, "text": text, "action": action }));
    };

    // Source first: {source} in other paths needs it.
    let src_dir = a.source_dir();
    let src_exists = src_dir.as_ref().is_some_and(|d| d.is_dir());
    let src_version = match (&src_dir, a.source.as_ref().and_then(|s| s.version_file.as_ref())) {
        (Some(d), Some(f)) if src_exists => source_version(&d.join(f.replace('/', std::path::MAIN_SEPARATOR_STR))),
        _ => None,
    };
    let git = if src_exists { git_info(src_dir.as_ref().unwrap()) } else { Value::Null };

    // Installed?
    let mut installed = false;
    let mut inst_version: Option<String> = None;
    // The installed package's version, kept even when a browser reports the extension's own version.
    let mut package_version: Option<String> = None;
    let mut inst_dir: Option<String> = None;
    let mut scope: Option<&str> = None;
    let mut extension = Value::Null;
    if let Some(key) = &a.install.uninstall_key {
        if let Some(e) = win::uninstall_by_key(key) {
            installed = true;
            package_version = e.version.clone();
            inst_version = e.version;
            inst_dir = e.location;
            scope = Some(e.scope);
        }
    }
    if !installed {
        if let Some(pat) = &a.install.display_name {
            if let Some(e) = win::uninstall_by_name(pat) {
                installed = true;
                package_version = e.version.clone();
                inst_version = e.version;
                inst_dir = e.location;
                scope = Some(e.scope);
            }
        }
    }
    let exe = a.install.exe.as_ref().map(|p| a.installed_exe(p));
    if let Some(exe) = exe.as_ref().filter(|p| p.is_file()) {
        if !installed {
            installed = true;
            scope = Some("copied");
        }
        if inst_version.is_none() {
            inst_version = win::file_version(exe);
        }
        if inst_dir.is_none() {
            inst_dir = exe.parent().map(|p| p.display().to_string());
        }
    } else if installed && exe.is_some() && a.install.uninstall_key.is_some() {
        note("warn", "Listed as installed, but the program file is missing. Reinstall it.".into(), None);
    }
    if let Some(ext) = &a.install.extension_path {
        let dir = a.path(ext);
        let profiles = edge_extension(&dir,a.install.extension_id.as_deref());
        if !profiles.is_empty() {
            installed = true;
            scope = Some(if a.install.extension_id.is_some() { "browser" } else { "unpacked" });
            inst_dir = Some(dir.display().to_string());
            // Unpacked: Edge runs whatever is on disk.
            inst_version = profiles.iter().find_map(|p|p["version"].as_str().map(str::to_owned)).or(inst_version).or_else(|| source_version(&dir.join("manifest.json")));
            for p in profiles.iter().filter(|p| p["enabled"] == false) {
                note("warn", format!("Turned off in browser profile “{}”. Enable it on the browser’s extensions page.", p["name"].as_str().unwrap_or("")), Some("link:0"));
            }
        }
        if profiles.is_empty() && installed && a.install.extension_id.is_some() {
            note("action", "Package installed. Restart your browser to load Horizon, then open a new tab. If prompted, keep Horizon as your new-tab page.".into(), Some("extension_setup"));
            inst_dir=Some(dir.display().to_string());
        }
        extension = json!(profiles);
    }
    let inst_dir = inst_dir.map(|d| d.trim_end_matches('\\').to_string());

    // Running / service.
    let running = win::any_running(procs, &a.process);
    let service = a.service.as_ref().map(|s| json!({ "name": s, "state": win::service_state(s) }));
    if let Some(svc) = &service {
        if installed && svc["state"] != "running" {
            note("warn", format!("The {} service is {}.", svc["name"].as_str().unwrap_or(""), svc["state"].as_str().unwrap_or("")), None);
        }
    }

    // A newer installer than what's installed?
    let mut update = Value::Null;
    if let Some(d) = &a.dist {
        if let Some((ver, file)) = newest_build(&a.path(&d.path), &d.prefix, &d.suffix) {
            let is_installer = file.extension().is_some_and(|x| x.eq_ignore_ascii_case("exe") || x.eq_ignore_ascii_case("msi") || x.eq_ignore_ascii_case("deb"));
            let deb = file.extension().is_some_and(|x| x == "deb");
            let base = update_base(inst_version.as_deref(), package_version.as_deref(), deb);
            let ahead = update_ahead(&ver, base, installed);
            update = json!({ "version": ver, "file": file.display().to_string(), "installer": is_installer, "ahead": ahead });
            if ahead && is_installer {
                if installed {
                    note("action", format!("{ver} is built and ready to install (you have {}).", base.unwrap_or("an older version")), Some("update"));
                } else {
                    note("action", format!("Not installed. The {ver} installer is ready."), Some("update"));
                }
            }
        }
    }
    // Published on GitHub? (Not installed apps show as "Get more apps" cards instead of a note.)
    let release = crate::store::latest(a);
    // The details drawer offers the release on this flag, so it agrees with the note below.
    let mut release_ahead = false;
    if let Some(r) = &release {
        if let Some(iv) = update_base(inst_version.as_deref(), package_version.as_deref(), r.asset.ends_with(".deb")) {
            release_ahead = newer_than_installed(&r.version, iv);
            if installed && release_ahead && r.installer && update["ahead"] != true {
                note("action", format!("{} is out on GitHub (you have {iv}).", r.version), Some("get"));
            }
        }
    }
    let download = crate::store::download_state(&a.id);
    if let (Some(sv), Some(iv)) = (&src_version, &inst_version) {
        let built = update["version"].as_str();
        if newer_than_installed(sv, iv) && built.map_or(true, |b| newer(sv, b)) && scope != Some("unpacked") {
            note("info", format!("Source is at {sv}, newer than the installed {iv}, and not built yet."), None);
        }
    }

    // Git hygiene.
    if git.is_object() {
        let dirty = git["dirty"].as_u64().unwrap_or(0);
        if dirty > 0 {
            note("info", format!("{dirty} uncommitted change{} on {}.", if dirty == 1 { "" } else { "s" }, git["branch"].as_str().unwrap_or("?")), Some("source"));
        }
        if let Some(n) = git["ahead"].as_u64().filter(|n| *n > 0) {
            note("info", format!("{n} commit{} not pushed.", if n == 1 { "" } else { "s" }), Some("source"));
        }
    } else if src_exists {
        note("info", "Source folder isn't under git.".into(), Some("source"));
    }

    // Public docs.
    let docs_dir = a.docs.as_ref().map(|d| a.path(d)).filter(|d| d.is_dir());
    let docs_ver = docs_dir.as_ref().and_then(|d| docs_version(d));
    let current = src_version.clone().or_else(|| inst_version.clone());
    if let (Some(dv), Some(cv)) = (&docs_ver, &current) {
        // Release notes are named by upstream version: package 0.1.17-3 is described by 0.1.17.md.
        if newer(parse_version(cv).upstream, dv) {
            note("info", format!("Public docs describe {dv}; the app is at {cv}."), Some("docs"));
        }
    } else if a.docs.is_some() && docs_dir.is_none() {
        note("info", "No public docs folder yet.".into(), None);
    }

    let has_build = src_exists && src_dir.as_ref().is_some_and(|d| d.join(if cfg!(windows) { "build.ps1" } else { "Cargo.toml" }).is_file());
    // A leftover status file from an uninstalled app doesn't count.
    let badge = if installed { badge(a, running > 0) } else { None };
    // Does the app also start at sign-in by itself (its own Run entry)?
    let own_startup = a.launch.as_ref().and_then(|l| l.exe.as_ref())
        .and_then(|e| Path::new(&e.replace('/', "\\")).file_name().map(|n| n.to_string_lossy().to_string()))
        .filter(|n| n.to_lowercase().ends_with(".exe") && !n.eq_ignore_ascii_case("msedge.exe"))
        .and_then(|n| win::own_startup_entry(&n));
    if let Some(b) = &badge {
        // The app's own tooltip, unless it just repeats the count.
        let extra = |n: u64| b.tooltip.as_deref().filter(|t| !t.contains(&n.to_string())).map(|t| format!(" ({t})")).unwrap_or_default();
        if b.danger > 0 {
            note("warn", format!("{} item{} flagged as dangerous{}.", b.danger, if b.danger == 1 { "" } else { "s" }, extra(b.danger)), Some("launch"));
        } else if b.review > 0 {
            note("action", format!("{} item{} to review{}.", b.review, if b.review == 1 { "" } else { "s" }, extra(b.review)), Some("launch"));
        }
    }
    json!({
        "own_startup": own_startup,
        "release": release,
        "release_ahead": release_ahead,
        "availability": crate::store::availability(a),
        "platform": std::env::consts::OS,
        "extension_ready": a.kind == "extension" && a.install.extension_path.as_ref().is_some_and(|p|a.path(p).join("manifest.json").is_file()),
        "download": download,
        "badge":badge.map(|b| json!({ "danger": b.danger, "review": b.review, "tooltip": b.tooltip })),
        "id": a.id,
        "icon_stamp": icon_stamp(a),
        "installed": installed,
        "version": inst_version,
        "package_version": package_version,
        "scope": scope,
        "install_dir": inst_dir,
        "running": running,
        "service": service,
        "extension": extension,
        "source": {
            "path": src_dir.map(|d| d.display().to_string()),
            "exists": src_exists,
            "has_build": has_build,
            "version": src_version,
            "git": git,
        },
        "update": update,
        "docs": { "path": docs_dir.map(|d| d.display().to_string()), "version": docs_ver },
        "notes": notes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering::*;

    #[test]
    fn icon_stamp_changes_when_the_icon_file_changes() {
        let root = std::env::temp_dir().join(format!("axc-icon-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("app-256.png");
        std::fs::write(&file, b"first").unwrap();
        let a: AppDef = serde_json::from_value(json!({ "id": "stamp", "name": "Stamp", "icon": file.display().to_string() })).unwrap();
        let first = icon_stamp(&a).unwrap();
        assert_eq!(icon_stamp(&a).unwrap(), first);
        std::fs::write(&file, b"second artwork").unwrap();
        assert_ne!(icon_stamp(&a).unwrap(), first);
        #[cfg(unix)]
        {
            // Replaced by a file of the same size and modified time: still a new stamp.
            let before = icon_stamp(&a).unwrap();
            let modified = std::fs::metadata(&file).unwrap().modified().unwrap();
            let next = root.join("app-256.png.new");
            std::fs::write(&next, b"SECOND ARTWORK").unwrap();
            std::fs::File::options().write(true).open(&next).unwrap().set_modified(modified).unwrap();
            std::fs::rename(&next, &file).unwrap();
            assert_ne!(icon_stamp(&a).unwrap(), before);
        }
        std::fs::remove_file(&file).unwrap();
        assert_eq!(icon_stamp(&a), None);
        let plain: AppDef = serde_json::from_value(json!({ "id": "plain", "name": "Plain" })).unwrap();
        assert_eq!(icon_stamp(&plain), None);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn debian_builds_include_revisions_and_previews_in_package_order() {
        let root = std::env::temp_dir().join(format!("axc-deb-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        for version in ["0.1.0-1", "0.1.0-2", "0.1.0~preview.4", "0.0.9-99", "bad", "0.1.1;bad"] {
            std::fs::write(root.join(format!("axentra-vault_{version}_amd64.deb")), []).unwrap();
        }
        assert_eq!(newest_build(&root, "axentra-vault_", "_amd64.deb").unwrap().0, "0.1.0-2");
        assert!(newer("0.1.0-2", "0.1.0-1"));
        assert!(!newer("0.1.0~preview.4", "0.1.0-1"));
        assert!(newer("0.1.0~preview.4", "0.1.0~preview.3"));
        assert!(!valid_build_version("0.1.0;touch", true));
        assert!(!valid_build_version("0.1.0-2", false));
        std::fs::remove_dir_all(root).unwrap();
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn packaged_extensions_compare_debian_versions_with_the_package() {
        // Brave reports Horizon's manifest "0.6.3"; dpkg has the package as "0.6.3-1".
        let base = update_base(Some("0.6.3"), Some("0.6.3-1"), true);
        assert_eq!(base, Some("0.6.3-1"));
        assert!(!update_ahead("0.6.3-1", base, true));
        assert!(update_ahead("0.6.3-2", base, true));
        assert!(update_ahead("0.6.4-1", base, true));
        assert!(!update_ahead("0.6.2-1", base, true));
        // An upgraded package the browser has not reloaded yet is not offered again, locally or from GitHub.
        let reloading = update_base(Some("0.6.3"), Some("0.6.4-1"), true);
        assert!(!update_ahead("0.6.4-1", reloading, true));
        assert!(!newer_than_installed("0.6.4", reloading.unwrap()));
        // Without a package (an unpacked extension), the browser's version is all there is.
        assert!(update_ahead("0.6.3-1", update_base(Some("0.6.3"), None, true), true));
        assert!(update_ahead("0.6.3-1", update_base(None, None, true), false));
        // Other installers keep comparing with the installed version.
        assert_eq!(update_base(Some("0.6.3"), Some("0.6.2"), false), Some("0.6.3"));
        assert!(!update_ahead("0.6.3", update_base(Some("0.6.3"), Some("0.6.2"), false), true));
    }

    #[test]
    fn github_releases_compare_with_the_installed_package() {
        // Horizon: tag "horizon-v0.6.3" is the release the installed 0.6.3-2 package came from.
        let base = update_base(Some("0.6.3"), Some("0.6.3-2"), true).unwrap();
        assert!(!newer_than_installed("0.6.3", base));
        assert!(!newer_than_installed("v0.6.3", base));
        assert!(!newer_than_installed("0.6.3-2", base));
        assert!(!newer_than_installed("0.6.2", base));
        // A revision-only release, and a real newer release.
        assert!(newer_than_installed("0.6.3-3", base));
        assert!(newer_than_installed("0.6.4", base));
        assert!(newer_than_installed("0.10.0", base));
        // PDF's Rust preview: "0.3.8~rust-preview.12" is a pre-release of 0.3.8, newer than any 0.3.7.
        let pdf = "0.3.8~rust-preview.12";
        for older in ["0.3", "0.3.0", "0.3.7", "0.3.7-9", "0.3.8~rust-preview.11", "0.3.8~", pdf] {
            assert!(!newer_than_installed(older, pdf), "{older} offered over {pdf}");
        }
        for ahead in ["0.3.8~rust-preview.13", "0.3.8~rust-preview.12-1", "0.3.8", "0.3.9", "0.4.0"] {
            assert!(newer_than_installed(ahead, pdf), "{ahead} not offered over {pdf}");
        }
        // Tags and .deb file names never carry an epoch: they keep the installed one.
        assert!(newer_than_installed("0.6.4", "1:0.6.3-1"));
        assert!(newer_than_installed("0.6.3-2", "1:0.6.3-1"));
        assert!(!newer_than_installed("0.6.3", "1:0.6.3-1"));
        assert!(!newer_than_installed("0.6.3-1", "1:0.6.3-1"));
        // An explicit epoch still counts.
        assert!(newer_than_installed("2:0.1-1", "1:0.6.3-1"));
        assert!(!newer_than_installed("0:0.7-1", "1:0.6.3-1"));
        assert!(newer_than_installed("1:0.6.3-1", "0.6.3-1"));
        // Windows installers: plain dotted versions.
        assert!(newer_than_installed("0.1.10", "0.1.9"));
        assert!(!newer_than_installed("0.1.9", "0.1.9"));
        assert!(!newer_than_installed("0.5.2", "0.5.2.1"));
    }

    /// The details panel's `release_ahead` and the tray's update list, from a cached GitHub
    /// release list, for an app whose installed copy reports "0.3.8~rust-preview.12".
    #[cfg(target_os = "linux")]
    #[test]
    fn status_reports_release_ahead_with_debian_order() {
        let root = std::env::temp_dir().join(format!("axc-release-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let exe = root.join("AxentraProbeTest");
        std::fs::write(&exe, b"").unwrap();
        std::fs::write(root.join("VERSION"), "0.3.8~rust-preview.12\n").unwrap();
        let sha = format!("sha256:{}", "a".repeat(64));
        let release = |tag: &str, asset: &str| json!({ "tag_name": tag, "draft": false, "prerelease": false,
            "html_url": "https://github.com/x/y/releases/tag/t", "published_at": "2026-10-21T00:00:00Z",
            "assets": [{ "name": asset, "size": 10, "digest": sha,
                         "browser_download_url": format!("https://github.com/x/y/releases/download/{tag}/{asset}") }] });
        let app = |repo: &str| -> AppDef {
            serde_json::from_value(json!({ "id": format!("probe-{repo}"), "name": "Axentra Probe Test Zz", "kind": "desktop",
                "install": { "exe": exe.display().to_string() },
                "release": { "repo": format!("axentra-test/{repo}"), "tag_prefix": "probe-v" } })).unwrap()
        };
        let procs = HashMap::new();
        // Only older releases: 0.3.7 and 0.3 used to be offered over the 0.3.8 preview.
        crate::store::seed_releases("axentra-test/older", json!([
            release("probe-v0.3.7", "axentra-probe-test_0.3.7-1_amd64.deb"),
            release("probe-v0.3", "axentra-probe-test_0.3-1_amd64.deb"),
        ]));
        let older = app("older");
        let s = status(&older, &procs);
        assert_eq!(s["installed"], true);
        assert_eq!(s["version"], "0.3.8~rust-preview.12");
        // A release offers its .deb's Debian version (store::pick), here 0.3.7-1.
        assert_eq!(s["release"]["version"], "0.3.7-1");
        assert_eq!(s["release_ahead"], false);
        assert!(!s["notes"].as_array().unwrap().iter().any(|n| n["action"] == "get"), "{}", s["notes"]);
        assert_eq!(installed_version(&older).as_deref(), Some("0.3.8~rust-preview.12"));
        assert_eq!(update_available(&older), None);
        // The preview's own tag is not offered either.
        crate::store::seed_releases("axentra-test/same", json!([release("probe-v0.3.8~rust-preview.12", "axentra-probe-test_preview_amd64.deb")]));
        let same = app("same");
        assert_eq!(status(&same, &procs)["release_ahead"], false);
        assert_eq!(update_available(&same), None);
        // A real newer release is offered by the panel, its note and the tray alike.
        crate::store::seed_releases("axentra-test/newer", json!([
            release("probe-v0.3.7", "axentra-probe-test_0.3.7-1_amd64.deb"),
            release("probe-v0.3.9", "axentra-probe-test_0.3.9-1_amd64.deb"),
        ]));
        let ahead = app("newer");
        let s = status(&ahead, &procs);
        assert_eq!(s["release"]["version"], "0.3.9-1");
        assert_eq!(s["release_ahead"], true);
        assert!(s["notes"].as_array().unwrap().iter().any(|n| n["action"] == "get"), "{}", s["notes"]);
        assert_eq!(update_available(&ahead).as_deref(), Some("0.3.9-1"));
        std::fs::remove_dir_all(root).unwrap();
    }

    /// Testing channel: horizon-v0.6.20 ships axentra-horizon_0.6.20-2_amd64.deb, a new Debian
    /// revision of the installed 0.6.20-1. The tag alone says 0.6.20, which ranks below 0.6.20-1;
    /// the package's version is what the panel, its note and the tray compare.
    #[cfg(target_os = "linux")]
    #[test]
    fn status_offers_a_new_debian_revision_of_the_same_upstream() {
        let root = std::env::temp_dir().join(format!("axc-revision-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let exe = root.join("AxentraProbeTest");
        std::fs::write(&exe, b"").unwrap();
        std::fs::write(root.join("VERSION"), "0.6.20-1\n").unwrap();
        let sha = format!("sha256:{}", "a".repeat(64));
        let release = |tag: &str, asset: &str, pre: bool| json!({ "tag_name": tag, "draft": false, "prerelease": pre,
            "html_url": "https://github.com/x/y/releases/tag/t", "published_at": "2026-11-28T00:00:00Z",
            "assets": [{ "name": asset, "size": 10, "digest": sha,
                         "browser_download_url": format!("https://github.com/x/y/releases/download/{tag}/{asset}") }] });
        let app = |testing: bool| -> AppDef {
            serde_json::from_value(json!({ "id": "probe-revision", "name": "Axentra Probe Test Zz", "kind": "desktop",
                "install": { "exe": exe.display().to_string() },
                "release": { "repo": "axentra-test/revision", "tag_prefix": "horizon-v", "prerelease": testing } })).unwrap()
        };
        let procs = HashMap::new();
        crate::store::seed_releases("axentra-test/revision", json!([
            release("horizon-v0.6.19", "axentra-horizon_0.6.19-2_amd64.deb", false),
            release("horizon-v0.6.20", "axentra-horizon_0.6.20-2_amd64.deb", true),
        ]));
        let testing = app(true);
        let s = status(&testing, &procs);
        assert_eq!(s["version"], "0.6.20-1");
        assert_eq!((s["release"]["version"].as_str(), s["release"]["tag"].as_str()), (Some("0.6.20-2"), Some("horizon-v0.6.20")));
        assert_eq!(s["release_ahead"], true);
        assert!(s["notes"].as_array().unwrap().iter().any(|n| n["action"] == "get" && n["text"].as_str().is_some_and(|t| t.starts_with("0.6.20-2 "))), "{}", s["notes"]);
        assert_eq!(update_available(&testing).as_deref(), Some("0.6.20-2"));
        // Off the testing channel only 0.6.19-2 is visible, and it is older.
        let stable = app(false);
        let s = status(&stable, &procs);
        assert_eq!(s["release"]["version"], "0.6.19-2");
        assert_eq!(s["release_ahead"], false);
        assert_eq!(update_available(&stable), None);
        std::fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn detects_signed_extensions_and_disabled_profiles() {
        let root=std::env::temp_dir().join(format!("axc-browser-test-{}",std::process::id()));
        let id="balofpkeeooijpiobibkihadolekgfmn";
        for (profile,disabled) in [("Default",false),("Profile 1",true)] {
            let dir=root.join(profile);std::fs::create_dir_all(&dir).unwrap();
            let reasons=if disabled {json!([1])} else {json!([])};
            let prefs=json!({"extensions":{"settings":{id:{"path":format!("{id}/0.6.1_0"),"manifest":{"version":"0.6.1"},"disable_reasons":reasons}}}});
            std::fs::write(dir.join("Secure Preferences"),serde_json::to_vec(&prefs).unwrap()).unwrap();
        }
        assert!(browser_extensions(Path::new("/opt/axentra/horizon/extension"),None,&root,"Brave").is_empty());
        let found=browser_extensions(Path::new("/opt/axentra/horizon/extension"),Some(id),&root,"Brave");
        assert_eq!(found.len(),2);
        assert_eq!(found.iter().filter(|p|p["enabled"]==true).count(),1);
        assert!(found.iter().all(|p|p["version"]=="0.6.1"&&p["extension_id"]==id));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn badges() {
        let dir = std::env::temp_dir().join(format!("axc-badge-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("tray-status.json");
        let a = AppDef { name: "Axentra Crystal Wire".into(), status_file: Some(f.display().to_string()), ..Default::default() };
        assert_eq!(badge(&a, true), None);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        std::fs::write(&f, format!(r#"{{"app":"x","danger":1,"review":3,"updated":{now},"tooltip":"hi"}}"#)).unwrap();
        assert_eq!(badge(&a, false), Some(Badge { danger: 1, review: 3, tooltip: Some("hi".into()) }));
        std::fs::write(&f, r#"{"danger":2,"review":0,"updated":5}"#).unwrap();
        assert_eq!(badge(&a, false), None, "stale and not running");
        assert_eq!(badge(&a, true).unwrap().danger, 2, "stale but running");
        let d = AppDef { name: "Axentra Crystal Wire".into(), ..Default::default() };
        assert!(status_file(&d).unwrap().ends_with(if cfg!(windows) { r"Axentra\CrystalWire\tray-status.json" } else { "axentra/crystalwire/tray-status.json" }));
        let p = AppDef { name: "AxentraPDF".into(), ..Default::default() };
        assert!(status_file(&p).unwrap().ends_with(if cfg!(windows) { r"Axentra\PDF\tray-status.json" } else { "axentra/pdf/tray-status.json" }));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn versions() {
        assert_eq!(cmp_versions("0.10.0", "0.9.9"), Greater);
        assert_eq!(cmp_versions("v0.5.2", "0.5.1"), Greater);
        assert_eq!(cmp_versions("0.3.4", "0.3.11"), Less);
        assert_eq!(cmp_versions("0.3.04", "0.3.4"), Equal);
        // Debian order: "1.0.0" is newer than "1.0", and any revision is newer than none.
        assert_eq!(cmp_versions("1.0", "1.0.0"), Less);
        assert_eq!(cmp_versions("0.5.2-beta", "0.5.2"), Greater);
        // Tilde sorts before everything, even the end of the version.
        assert_eq!(cmp_versions("0.3.8~rust-preview.12", "0.3.8"), Less);
        assert_eq!(cmp_versions("0.3.8~rust-preview.12", "0.3.7"), Greater);
        assert_eq!(cmp_versions("0.3.8~rust-preview.12", "0.3"), Greater);
        assert_eq!(cmp_versions("1.0~rc1", "1.0~rc2"), Less);
        assert_eq!(cmp_versions("1.0~~", "1.0~"), Less);
        assert_eq!(cmp_versions("1.0~", "1.0"), Less);
        assert_eq!(cmp_versions("1.0", "1.0a"), Less);
        assert_eq!(cmp_versions("1.0a", "1.0+"), Less);
        // Revisions.
        assert_eq!(cmp_versions("0.6.3-3", "0.6.3-2"), Greater);
        assert_eq!(cmp_versions("0.6.3-10", "0.6.3-9"), Greater);
        assert_eq!(cmp_versions("0.6.3", "0.6.3-0"), Equal);
        assert_eq!(cmp_versions("0.6.3", "0.6.3-1"), Less);
        assert_eq!(cmp_versions("0.6.3-1", "0.6.4"), Less);
        // Epochs outrank everything else; a missing epoch is 0.
        assert_eq!(cmp_versions("1:0.6.3-1", "0.6.4-1"), Greater);
        assert_eq!(cmp_versions("1:0.6.3-1", "1:0.6.3-2"), Less);
        assert_eq!(cmp_versions("0:1.0", "1.0"), Equal);
        assert_eq!(cmp_versions("2:0.1", "10:0.1"), Less);
    }

    /// The comparison agrees with dpkg itself on every pair.
    #[cfg(target_os = "linux")]
    #[test]
    fn versions_match_dpkg() {
        if !Path::new("/usr/bin/dpkg").is_file() {
            return;
        }
        let versions = [
            "0", "0.3", "0.3.0", "0.3.7", "0.3.7-9", "0.3.8~", "0.3.8~rust-preview.11", "0.3.8~rust-preview.12",
            "0.3.8~rust-preview.12-1", "0.3.8", "0.3.8-0", "0.3.8-1", "0.3.8+b1", "0.3.8a", "0.3.08", "0.3.10",
            "0.6.3", "0.6.3-2", "0.6.3-3", "0.6.3-10", "0.6.3.0", "0.6.3~rc1-1", "1:0.6.3-1", "1:0.6.3-2",
            "2:0.1", "0.10.0", "1.0~~", "1.0~~a", "1.0~", "1.0", "1.0a", "1.0+", "1.0.", "1.0-a~", "1.0-a",
        ];
        for (i, a) in versions.iter().enumerate() {
            for b in &versions[i..] {
                let dpkg = |op: &str| std::process::Command::new("/usr/bin/dpkg").args(["--compare-versions", a, op, b])
                    .stderr(std::process::Stdio::null()).status().unwrap().success();
                let expected = if dpkg("lt") { Less } else if dpkg("gt") { Greater } else { Equal };
                assert_eq!(cmp_versions(a, b), expected, "{a} vs {b}");
                assert_eq!(cmp_versions(b, a), expected.reverse(), "{b} vs {a}");
            }
        }
    }

    #[test]
    fn reads_project_versions() {
        let dir = std::env::temp_dir().join(format!("axc-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let w = |n: &str, t: &str| {
            let p = dir.join(n);
            std::fs::write(&p, t).unwrap();
            p
        };
        assert_eq!(source_version(&w("Cargo.toml", "[package]\nname = \"x\"\nversion.workspace = true\n")), None);
        assert_eq!(source_version(&w("Cargo2.toml", "[workspace.package]\nversion = \"0.5.2\"\n")).as_deref(), Some("0.5.2"));
        assert_eq!(source_version(&w("manifest.json", "\u{feff}{\"version\": \"0.5.0\"}")).as_deref(), Some("0.5.0"));
        assert_eq!(source_version(&w("a.csproj", "<Project><PropertyGroup><Version>0.1.0</Version></PropertyGroup></Project>")).as_deref(), Some("0.1.0"));
        assert_eq!(source_version(&w("pyproject.toml", "[project]\nname='a'\nversion = '0.3.4'\n")).as_deref(), Some("0.3.4"));
        std::fs::write(dir.join("App-0.2.0-Setup.exe"), "").unwrap();
        std::fs::write(dir.join("App-0.10.1-Setup.exe"), "").unwrap();
        std::fs::write(dir.join("App-latest-Setup.exe"), "").unwrap();
        assert_eq!(newest_build(&dir, "App-", "-Setup.exe").unwrap().0, "0.10.1");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
