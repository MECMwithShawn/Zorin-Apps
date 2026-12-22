//! Getting apps: GitHub Releases and the remote catalog.
//!
//! - Release info comes from the public GitHub API (one request per repo, cached), so no account is needed.
//! - "Install" downloads each release's package, checks it against the SHA-256 GitHub publishes
//!   for that file, then installs everything picked with one password prompt. The root helper
//!   (packaging/linux/install-apps) checks each file again. No checksum, no install.
//! - catalog.json (in the same repo) lists apps Command doesn't know about yet, so a new app
//!   shows up without a Command update. It's cached on disk for offline use.

use std::collections::HashMap;
use std::io::Read;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::probe::cmp_versions;
use crate::registry::{self, AppDef};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// Command's own app id (self-update).
pub const SELF_ID: &str = "command";
/// Catalog entries may only point at release feeds owned by this account.
pub const OWNER: &str = "MECMwithShawn";
const CATALOG_URL: &str = "https://api.github.com/repos/MECMwithShawn/Zorin-Apps/contents/catalog.json";
#[cfg(target_os = "linux")]
const INSTALL_HELPER: &str = "/opt/axentra/command/install-apps";
const RELEASES_TTL: Duration = Duration::from_secs(15 * 60);
const CATALOG_TTL: Duration = Duration::from_secs(60 * 60);
const RETRY_AFTER_ERROR: Duration = Duration::from_secs(2 * 60);

fn curl() -> Command {
    #[cfg(target_os="linux")]
    { Command::new("/usr/bin/curl") }
    #[cfg(windows)]
    {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let mut cmd=Command::new(format!(r"{root}\System32\curl.exe"));
    cmd.creation_flags(CREATE_NO_WINDOW); cmd
    }
}

fn ua() -> String {
    format!("User-Agent: AxentraCommand/{}", env!("CARGO_PKG_VERSION"))
}

/// GET a small JSON document from GitHub's API.
fn get_json(url: &str, accept: &str) -> Result<Value, String> {
    let out = curl()
        .args(["-fsSL", "--max-time", "20", "--proto", "=https", "-H", accept, "-H", &ua(), url])
        .output()
        .map_err(|e| format!("couldn't run curl: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() { format!("download failed (curl exit {})", out.status.code().unwrap_or(-1)) } else { err });
    }
    serde_json::from_slice(&out.stdout).map_err(|e| format!("unexpected reply: {e}"))
}

/// Download `url` to `part`. GitHub's download servers sometimes stall or slow to a crawl, and a
/// new connection is usually fast again. So the first tries give up quickly and each later one
/// carries on from what's already there. The last try is patient, for connections that really are slow.
fn fetch_file(url: &str, part: &Path, proto: &str) -> bool {
    const TRIES: u64 = 5;
    (0..TRIES).any(|attempt| {
        if attempt > 0 {
            std::thread::sleep(Duration::from_secs(1));
        }
        let (bytes_per_second, seconds) = if attempt + 1 < TRIES { ("100000", "8") } else { ("500", "30") };
        curl().args(["-fsSL", "--connect-timeout", "15", "--max-time", "3600", "-C", "-"])
            .args(["--speed-limit", bytes_per_second, "--speed-time", seconds])
            .args(["--proto", proto, "--proto-redir", proto, "-H", &ua(), "-o"])
            .arg(part).arg(url).status().is_ok_and(|s| s.success())
    })
}

pub fn valid_repo(repo: &str) -> bool {
    let mut parts = repo.split('/');
    let ok = |s: Option<&str>| s.is_some_and(|s| !s.is_empty() && s.len() <= 100 && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)) && s != "." && s != "..");
    ok(parts.next()) && ok(parts.next()) && parts.next().is_none()
}

// ---------------------------------------------------------------- background-refreshed caches

struct Cached {
    at: Instant,
    ok: bool,
    value: Value,
}

static RELEASES: Mutex<Option<HashMap<String, Cached>>> = Mutex::new(None);
static INFLIGHT: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Cached value for `key`; refreshes in the background when stale. Never blocks on the network.
fn cached(key: &str, ttl: Duration, fetch: fn(&str) -> Result<Value, String>) -> Option<Value> {
    let (value, stale) = {
        let g = RELEASES.lock().unwrap();
        match g.as_ref().and_then(|m| m.get(key)) {
            Some(c) => (Some(c.value.clone()).filter(|_| c.ok), c.at.elapsed() > if c.ok { ttl } else { RETRY_AFTER_ERROR }),
            None => (None, true),
        }
    };
    if stale {
        refresh(key, fetch);
    }
    value
}

fn refresh(key: &str, fetch: fn(&str) -> Result<Value, String>) {
    {
        let mut f = INFLIGHT.lock().unwrap();
        if f.iter().any(|k| k == key) {
            return;
        }
        f.push(key.to_string());
    }
    let key = key.to_string();
    std::thread::spawn(move || {
        let r = fetch(&key);
        let c = match r {
            Ok(v) => Cached { at: Instant::now(), ok: true, value: v },
            Err(e) => Cached { at: Instant::now(), ok: false, value: json!(e) },
        };
        RELEASES.lock().unwrap().get_or_insert_with(HashMap::new).insert(key.clone(), c);
        INFLIGHT.lock().unwrap().retain(|k| k != &key);
    });
}

/// Tests: a fresh release list for `repo`, as if GitHub had just answered.
#[cfg(test)]
pub fn seed_releases(repo: &str, list: Value) {
    RELEASES.lock().unwrap().get_or_insert_with(HashMap::new).insert(repo.to_string(), Cached { at: Instant::now(), ok: true, value: list });
}

/// Forget cached release lists (Refresh button).
pub fn forget() {
    if let Some(m) = RELEASES.lock().unwrap().as_mut() {
        for c in m.values_mut() {
            c.at = Instant::now() - Duration::from_secs(24 * 3600);
        }
    }
}

fn fetch_releases(repo: &str) -> Result<Value, String> {
    get_json(&format!("https://api.github.com/repos/{repo}/releases?per_page=100"), "Accept: application/vnd.github+json")
}

// ---------------------------------------------------------------- releases

#[derive(Clone, Debug, serde::Serialize)]
pub struct ReleaseInfo {
    /// What the release installs: a .deb's Debian version when its file name agrees with the
    /// tag (`offered_version`), otherwise the tag's version.
    pub version: String,
    pub tag: String,
    pub name: String,
    pub asset: String,
    pub url: String,
    /// The same file through the API, which works for a private repo.
    #[serde(skip)]
    pub size: u64,
    /// Lower-case hex SHA-256 from GitHub, if it published one.
    pub sha256: Option<String>,
    pub page: String,
    pub published: String,
    pub installer: bool,
    pub prerelease: bool,
}

/// The newest release for this app (from cache; None until the first fetch lands).
pub fn latest(a: &AppDef) -> Option<ReleaseInfo> {
    let r = a.release.as_ref()?;
    if !valid_repo(&r.repo) || r.tag_prefix.is_empty() {
        return None;
    }
    let list = cached(&r.repo, RELEASES_TTL, fetch_releases)?;
    // The testing channel (Settings) offers pre-releases on this PC.
    let mut r = r.clone();
    #[cfg(target_os="linux")]
    if a.kind != "extension" { r.asset_suffix=Some("_amd64.deb".into()); }
    r.prerelease |= registry::settings().prereleases;
    pick(&list, &r)
}

/// Report absence separately from a pending or failed lookup and a missing platform build.
pub fn availability(a: &AppDef) -> &'static str {
    let Some(r) = &a.release else { return "unconfigured" };
    let cache = RELEASES.lock().unwrap();
    let Some(entry) = cache.as_ref().and_then(|m| m.get(&r.repo)) else { return "checking" };
    if !entry.ok {
        return "unreachable";
    }
    let mut r = r.clone();
    #[cfg(target_os="linux")]
    if a.kind != "extension" { r.asset_suffix = Some("_amd64.deb".into()); }
    r.prerelease |= registry::settings().prereleases;
    classify(&entry.value, &r)
}
fn classify(list: &Value, r: &registry::Release) -> &'static str {
    if pick(list, r).is_some() { return "available" }
    let Some(items) = list.as_array() else { return "unreachable" };
    let matching = |v: &&Value| v["draft"] != true && v["tag_name"].as_str().is_some_and(|tag| tag.strip_prefix(&r.tag_prefix).is_some_and(|v|v.starts_with(|c:char|c.is_ascii_digit())));
    if items.iter().filter(matching).any(|v| r.prerelease || v["prerelease"] != true) { "platform_unavailable" }
    else if items.iter().filter(matching).next().is_some() { "testing_only" }
    else { "unpublished" }
}

/// Pure part of `latest`, for tests.
pub fn pick(list: &Value, r: &registry::Release) -> Option<ReleaseInfo> {
    let suffix = r.asset_suffix.clone().unwrap_or_else(|| "-Setup.exe".into()).to_lowercase();
    let mut best: Option<ReleaseInfo> = None;
    for rel in list.as_array()? {
        if rel["draft"] == true || (rel["prerelease"] == true && !r.prerelease) {
            continue;
        }
        let tag = rel["tag_name"].as_str().unwrap_or("");
        let Some(tag_version) = tag.strip_prefix(&r.tag_prefix) else { continue };
        if !tag_version.chars().next().is_some_and(|c| c.is_ascii_digit()) {
            continue;
        }
        let Some(asset) = rel["assets"].as_array().and_then(|a| a.iter().find(|x| x["name"].as_str().is_some_and(|n| n.to_lowercase().ends_with(&suffix)))) else { continue };
        let name = asset["name"].as_str().unwrap_or("").to_string();
        let url = asset["browser_download_url"].as_str().unwrap_or("").to_string();
        if !safe_file_name(&name) || !url.starts_with("https://github.com/") {
            continue;
        }
        // Rank by the version the package itself carries, not only the tag's.
        let version = offered_version(&name, tag_version);
        if best.as_ref().is_some_and(|b| cmp_versions(&version, &b.version) != std::cmp::Ordering::Greater) {
            continue;
        }
        let sha256 = asset["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).map(str::to_lowercase).filter(|h| h.len() == 64 && h.chars().all(|c| c.is_ascii_hexdigit()));
        let lower = name.to_lowercase();
        best = Some(ReleaseInfo {
            version,
            tag: tag.to_string(),
            name: rel["name"].as_str().unwrap_or(tag).to_string(),
            installer: lower.ends_with(".exe") || lower.ends_with(".msi") || lower.ends_with(".deb"),
            prerelease: rel["prerelease"] == true,
            asset: name,
            url,
            size: asset["size"].as_u64().unwrap_or(0),
            sha256,
            page: rel["html_url"].as_str().unwrap_or("").to_string(),
            published: rel["published_at"].as_str().unwrap_or("").chars().take(10).collect(),
        });
    }
    best
}

/// The Debian version in a .deb file name, `<package>_<version>_<arch>.deb`. Such names leave
/// the epoch out (dpkg-name does). None for any other name.
pub fn deb_file_version(asset: &str) -> Option<&str> {
    let stem = asset.len().checked_sub(4).filter(|&n| asset.get(n..).is_some_and(|x| x.eq_ignore_ascii_case(".deb"))).map(|n| &asset[..n])?;
    let mut parts = stem.split('_');
    let (Some(package), Some(version), Some(arch), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else { return None };
    let debian = version.starts_with(|c: char| c.is_ascii_digit()) && version.chars().all(|c| c.is_ascii_alphanumeric() || ".+~-".contains(c));
    (!package.is_empty() && !arch.is_empty() && debian).then_some(version)
}

/// The version a release offers. For a .deb it is the package's own Debian version, from the
/// file name, when that agrees with the tag: the tag's version itself, or the tag's upstream
/// version plus a Debian revision. So horizon-v0.6.20 with axentra-horizon_0.6.20-2_amd64.deb
/// offers 0.6.20-2, which is newer than an installed 0.6.20-1. Other assets, and a .deb named
/// for some other version, offer the tag's version.
fn offered_version(asset: &str, tag_version: &str) -> String {
    let same = |a: &str, b: &str| cmp_versions(a, b) == std::cmp::Ordering::Equal;
    deb_file_version(asset)
        .filter(|v| same(v, tag_version) || v.rsplit_once('-').is_some_and(|(upstream, _)| same(upstream, tag_version)))
        .unwrap_or(tag_version)
        .to_string()
}

/// A downloaded .deb whose file name gave the release's version must carry that version in its
/// control file, or it isn't the update that was offered. Nothing to check for other assets or
/// when the version came from the tag.
fn check_deb_version(file: &Path, info: &ReleaseInfo) -> Result<(), String> {
    let Some(named) = deb_file_version(&info.asset).filter(|v| *v == info.version) else { return Ok(()) };
    let inside = deb_control_version(file).ok_or_else(|| format!("Couldn't read the package version inside {}, so it wasn't opened.", info.asset))?;
    if crate::probe::same_package_version(named, &inside) {
        Ok(())
    } else {
        Err(format!("{} contains version {inside}, not the {named} its name says, so it wasn't opened.", info.asset))
    }
}

#[cfg(target_os = "linux")]
fn deb_control_version(file: &Path) -> Option<String> {
    let out = Command::new("/usr/bin/dpkg-deb").arg("--field").arg(file).arg("Version").stdin(std::process::Stdio::null()).output().ok()?;
    let version = String::from_utf8(out.stdout).ok()?.trim().to_string();
    (out.status.success() && !version.is_empty()).then_some(version)
}

#[cfg(not(target_os = "linux"))]
fn deb_control_version(_: &Path) -> Option<String> {
    None
}

fn safe_file_name(n: &str) -> bool {
    !n.is_empty() && n.len() <= 120 && !n.starts_with('.') && n.chars().all(|c| c.is_ascii_alphanumeric() || "-_.+".contains(c))
}

// ---------------------------------------------------------------- catalog

fn fetch_catalog(_: &str) -> Result<Value, String> {
    let v = get_json(CATALOG_URL, "Accept: application/vnd.github.raw+json")?;
    // Keep a copy for offline starts.
    let _ = std::fs::create_dir_all(registry::data_dir());
    let _ = std::fs::write(registry::data_dir().join("catalog.json"), serde_json::to_vec_pretty(&v).unwrap_or_default());
    Ok(v)
}

/// Apps from the remote catalog, sanitized: they may describe an app and where to get it,
/// but not point at your source folders or at release feeds of other accounts.
pub fn catalog_apps() -> Vec<Value> {
    if std::env::var_os("AXENTRA_COMMAND_NO_CATALOG").is_some() {
        return Vec::new();
    }
    let v = cached("catalog", CATALOG_TTL, fetch_catalog).or_else(|| {
        std::fs::read(registry::data_dir().join("catalog.json")).ok().and_then(|b| serde_json::from_slice(&b).ok())
    });
    let Some(apps) = v.as_ref().and_then(|v| v["apps"].as_array()) else { return Vec::new() };
    apps.iter().filter_map(|a| sanitize_catalog_entry(a.clone())).collect()
}

pub fn sanitize_catalog_entry(mut a: Value) -> Option<Value> {
    let o = a.as_object_mut()?;
    for k in ["source", "dist", "docs", "status_file", "origin", "file"] {
        o.remove(k);
    }
    if let Some(repo) = o.get("release").and_then(|r| r["repo"].as_str()) {
        if !valid_repo(repo) || !repo.starts_with(&format!("{OWNER}/")) {
            o.remove("release");
        }
    }
    if let Some(links) = o.get_mut("links").and_then(|l| l.as_array_mut()) {
        links.retain(|l| l["url"].as_str().is_some_and(|u| u.starts_with("https://")));
    }
    Some(a)
}

// ---------------------------------------------------------------- downloads

#[derive(Clone, serde::Serialize)]
pub struct Download {
    /// "downloading" | "verifying" | "installing" | "done" | "error"
    pub state: String,
    pub version: String,
    pub total: u64,
    pub received: u64,
    pub message: String,
    #[serde(skip)]
    pub part: Option<PathBuf>,
}

static DOWNLOADS: Mutex<Option<HashMap<String, Download>>> = Mutex::new(None);

pub fn download_state(id: &str) -> Option<Download> {
    let mut d = DOWNLOADS.lock().unwrap().as_ref()?.get(id)?.clone();
    if d.state == "downloading" {
        if let Some(p) = &d.part {
            d.received = std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        }
    }
    Some(d)
}

fn set_state(id: &str, d: Download) {
    DOWNLOADS.lock().unwrap().get_or_insert_with(HashMap::new).insert(id.to_string(), d);
}

fn downloads_dir() -> PathBuf {
    registry::data_dir().join("Downloads")
}

pub fn sha256_file(p: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(p)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Install one app (or its update).
pub fn get(a: &AppDef) -> Result<String, String> {
    get_many(vec![a.clone()])
}

fn busy(id: &str) -> bool {
    download_state(id).is_some_and(|d| matches!(d.state.as_str(), "downloading" | "verifying" | "installing"))
}

/// Download and check every picked app, then install them together: one password prompt.
/// An app whose download fails is reported on its own card and doesn't stop the others.
pub fn get_many(apps: Vec<AppDef>) -> Result<String, String> {
    if apps.is_empty() {
        return Err("Pick at least one app.".into());
    }
    let any = DOWNLOADS.lock().unwrap().as_ref().map(|m| m.keys().cloned().collect::<Vec<_>>()).unwrap_or_default();
    if any.iter().any(|id| busy(id)) {
        return Err("Wait for the current install to finish.".into());
    }
    let mut jobs = Vec::new();
    for a in &apps {
        let info = latest(a).ok_or_else(|| format!("{}: no release found on GitHub (try Refresh).", a.name))?;
        let sha = info.sha256.clone().ok_or_else(|| format!("GitHub didn't publish a SHA-256 for {}, so it won't be installed.", a.name))?;
        jobs.push((a.id.clone(), a.name.clone(), info, sha));
    }
    let dir = downloads_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    for (id, _, info, _) in &jobs {
        set_state(id, state("downloading", info, 0, String::new(), Some(dir.join(format!("{}.part", info.asset)))));
    }
    let message = match jobs.as_slice() {
        [(_, name, info, _)] => format!("Getting {name} {} from GitHub…", info.version),
        many => format!("Getting {} apps from GitHub…", many.len()),
    };
    std::thread::spawn(move || {
        let mut ready = Vec::new();
        for (id, name, info, sha) in jobs {
            match fetch_verified(&id, &info, &sha, &dir) {
                Ok(file) => {
                    set_state(&id, state("installing", &info, info.size, String::new(), None));
                    ready.push((id, name, info, sha, file));
                }
                Err(e) => set_state(&id, state("error", &info, 0, e, None)),
            }
        }
        if ready.is_empty() {
            return;
        }
        let files: Vec<(PathBuf, String)> = ready.iter().map(|(_, _, _, sha, file)| (file.clone(), sha.clone())).collect();
        let outcome = install(&files);
        for (id, name, info, _, _) in ready {
            set_state(&id, match &outcome {
                Ok(()) if id == SELF_ID => state("done", &info, info.size, format!("Installed {name} {}. Quit Command from its tray icon and open it again to use it.", info.version), None),
                Ok(()) => state("done", &info, info.size, format!("Installed {name} {}.", info.version), None),
                Err(e) => state("error", &info, 0, e.clone(), None),
            });
        }
        crate::send(crate::UserEvent::AppsChanged);
    });
    Ok(message)
}

fn state(state: &str, info: &ReleaseInfo, received: u64, message: String, part: Option<PathBuf>) -> Download {
    Download { state: state.into(), version: info.version.clone(), total: info.size, received, message, part }
}

/// Download (unless a verified copy is already here) and verify one package.
fn fetch_verified(id: &str, info: &ReleaseInfo, sha: &str, dir: &Path) -> Result<PathBuf, String> {
    let file = dir.join(&info.asset);
    let part = dir.join(format!("{}.part", info.asset));
    let have = file.is_file() && sha256_file(&file).is_ok_and(|h| h == sha);
    if !have {
        let _ = std::fs::remove_file(&part);
        let fetched = fetch_file(&info.url, &part, "=https");
        if !fetched {
            let _ = std::fs::remove_file(&part);
            return Err("The download didn't finish. Check your connection and try again.".into());
        }
        set_state(id, state("verifying", info, info.size, String::new(), None));
        match sha256_file(&part) {
            Ok(h) if h == sha => {}
            Ok(h) => {
                let _ = std::fs::remove_file(&part);
                return Err(format!("The download didn't match GitHub's checksum (got {}…, expected {}…), so it was deleted and not installed.", &h[..12], &sha[..12]));
            }
            Err(e) => return Err(format!("Couldn't check the download: {e}")),
        }
        let _ = std::fs::remove_file(&file);
        std::fs::rename(&part, &file).map_err(|e| format!("Couldn't save the download: {e}"))?;
    }
    // The update was offered on the version in the file name; the verified package must be it.
    check_deb_version(&file, info)?;
    Ok(file)
}

/// Install verified packages as root, through one polkit prompt.
#[cfg(target_os = "linux")]
fn install(files: &[(PathBuf, String)]) -> Result<(), String> {
    let mut c = Command::new("/usr/bin/pkexec");
    c.arg(INSTALL_HELPER);
    for (file, sha) in files {
        c.arg(file).arg(sha);
    }
    let out = c.stdin(std::process::Stdio::null()).output().map_err(|e| format!("Couldn't ask for your password: {e}"))?;
    install_result(out.status.code(), &String::from_utf8_lossy(&out.stderr))
}
#[cfg(not(target_os = "linux"))]
fn install(files: &[(PathBuf, String)]) -> Result<(), String> {
    files.iter().try_for_each(|(f, _)| crate::win::shell_open(&f.display().to_string(), "", "open"))
}

fn install_result(code: Option<i32>, stderr: &str) -> Result<(), String> {
    match code {
        Some(0) => Ok(()),
        Some(126) => Err("Not installed: the password prompt was closed.".into()),
        Some(127) => Err("Not installed: your account isn't allowed to install apps, or the password was wrong.".into()),
        _ => {
            let why = stderr.lines().rev().map(str::trim).find(|l| l.starts_with("E:") || l.starts_with("install-apps:")).unwrap_or("the package installer reported a problem");
            Err(format!("Not installed: {why}"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::Release;

    fn rel(tag: &str, asset: &str, digest: Option<&str>, pre: bool) -> Value {
        json!({ "tag_name": tag, "draft": false, "prerelease": pre, "html_url": "https://github.com/x/y/releases/tag/t", "published_at": "2026-10-14T00:00:00Z",
                "assets": [{ "name": asset, "size": 10, "browser_download_url": format!("https://github.com/x/y/releases/download/{tag}/{asset}"), "digest": digest }] })
    }

    #[test]
    fn picks_newest_matching_release() {
        let h = "a".repeat(64);
        let list = json!([
            rel("spaces-v0.1.2", "AxentraSpaces-0.1.2-Setup.exe", Some(&format!("sha256:{h}")), false),
            rel("spaces-v0.10.0", "AxentraSpaces-0.10.0-Setup.exe", None, false),
            rel("spaces-v0.11.0", "AxentraSpaces-0.11.0-Setup.exe", None, true),
            rel("pdf-suite-v9.0.0", "AxentraPDF-9.0.0-Setup.exe", None, false),
            rel("spaces-v0.12.0", "../evil-Setup.exe", None, false),
        ]);
        let r = Release { repo: "x/y".into(), tag_prefix: "spaces-v".into(), ..Default::default() };
        let p = pick(&list, &r).unwrap();
        assert_eq!(p.version, "0.10.0");
        assert!(p.sha256.is_none());
        let r2 = Release { prerelease: true, ..r.clone() };
        assert_eq!(pick(&list, &r2).unwrap().version, "0.11.0");
        let only = json!([rel("spaces-v0.1.2", "AxentraSpaces-0.1.2-Setup.exe", Some(&format!("sha256:{h}")), false)]);
        assert_eq!(pick(&only, &r).unwrap().sha256.as_deref(), Some(h.as_str()));
        assert!(pick(&json!([]), &r).is_none());
    }

    #[test]
    fn repos_and_catalog_are_sanitized() {
        assert!(valid_repo("MECMwithShawn/Axentra-Software"));
        assert!(!valid_repo("a/b/c"));
        assert!(!valid_repo("../x"));
        let e = sanitize_catalog_entry(json!({ "id": "x", "source": { "path": "C:/" }, "release": { "repo": "someone/else", "tag_prefix": "x-v" }, "links": [{ "label": "a", "url": "file:///c:/" }, { "label": "b", "url": "https://x" }] })).unwrap();
        assert!(e.get("source").is_none());
        assert!(e.get("release").is_none());
        assert_eq!(e["links"].as_array().unwrap().len(), 1);
        let ok = sanitize_catalog_entry(json!({ "id": "x", "release": { "repo": "MECMwithShawn/Axentra-Software", "tag_prefix": "x-v" } })).unwrap();
        assert!(ok.get("release").is_some());
    }

    #[test]
    fn distinguishes_missing_linux_assets_from_unpublished_releases() {
        let r=Release{repo:"x/y".into(), tag_prefix:"ghost-v".into(), asset_suffix:Some("_amd64.deb".into()), ..Default::default()};
        assert_eq!(classify(&json!([]), &r), "unpublished");
        assert_eq!(classify(&json!([rel("ghost-v1.0", "Ghost-Setup.exe", None, false)]), &r), "platform_unavailable");
        assert_eq!(classify(&json!([rel("ghost-v1.0", "axentra-ghost_1.0_amd64.deb", None, false)]), &r), "available");
        assert_eq!(classify(&json!([rel("ghost-v1.0", "axentra-ghost_1.0_amd64.deb", None, true)]), &r), "testing_only");
        assert_eq!(classify(&json!({"error":"rate limit"}), &r), "unreachable");
    }
    #[test]
    fn install_failures_are_explained() {
        assert_eq!(install_result(Some(0), ""), Ok(()));
        assert!(install_result(Some(126), "").unwrap_err().contains("closed"));
        assert!(install_result(Some(100), "Reading…\nE: Unmet dependencies.\n").unwrap_err().ends_with("E: Unmet dependencies."));
        assert!(install_result(None, "").is_err());
        assert!(get_many(Vec::new()).is_err());
    }
    #[test]
    fn a_crawling_download_reconnects_and_resumes() {
        use std::io::Write;
        let body: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/app.deb", listener.local_addr().unwrap());
        let sent = body.clone();
        let server = std::thread::spawn(move || {
            let read = |c: &mut std::net::TcpStream| { let mut b = [0u8; 4096]; let n = c.read(&mut b).unwrap(); String::from_utf8_lossy(&b[..n]).to_lowercase() };
            // First connection: 20 KB/s until curl hangs up.
            let (mut c, _) = listener.accept().unwrap();
            read(&mut c);
            write!(c, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", sent.len()).unwrap();
            for chunk in sent.chunks(5_000) {
                if c.write_all(chunk).is_err() { break; }
                std::thread::sleep(Duration::from_millis(250));
            }
            drop(c);
            // Second connection: only the rest is asked for.
            let (mut c, _) = listener.accept().unwrap();
            let request = read(&mut c);
            let from: usize = request.split("range: bytes=").nth(1).unwrap().split('-').next().unwrap().parse().unwrap();
            write!(c, "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {from}-{}/{}\r\nConnection: close\r\n\r\n", sent.len() - from, sent.len() - 1, sent.len()).unwrap();
            c.write_all(&sent[from..]).unwrap();
            from
        });
        let part = std::env::temp_dir().join(format!("axc-crawl-{}", std::process::id()));
        let _ = std::fs::remove_file(&part);
        assert!(fetch_file(&url, &part, "=http"));
        assert!(server.join().unwrap() > 0);
        assert!(std::fs::read(&part).unwrap() == body);
        let _ = std::fs::remove_file(part);
    }
    #[test]
    fn hashes_files() {
        let p = std::env::temp_dir().join(format!("axc-sha-{}", std::process::id()));
        std::fs::write(&p, b"abc").unwrap();
        assert_eq!(sha256_file(&p).unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let _ = std::fs::remove_file(p);
    }

    /// The testing channel's horizon-v0.6.20 ships axentra-horizon_0.6.20-2_amd64.deb: the
    /// package's revision, not the tag's bare 0.6.20, decides whether it is newer than the
    /// installed 0.6.20-1.
    #[test]
    fn offers_the_debian_version_of_the_deb_asset() {
        use crate::probe::newer_than_installed;
        let h = format!("sha256:{}", "b".repeat(64));
        let list = json!([
            rel("horizon-v0.6.19", "axentra-horizon_0.6.19-2_amd64.deb", Some(&h), false),
            rel("horizon-v0.6.20", "axentra-horizon_0.6.20-2_amd64.deb", Some(&h), true),
        ]);
        let stable = Release { repo: "x/y".into(), tag_prefix: "horizon-v".into(), asset_suffix: Some("_amd64.deb".into()), ..Default::default() };
        let testing = Release { prerelease: true, ..stable.clone() };
        let p = pick(&list, &testing).unwrap();
        assert_eq!((p.version.as_str(), p.tag.as_str(), p.prerelease), ("0.6.20-2", "horizon-v0.6.20", true));
        assert!(newer_than_installed(&p.version, "0.6.20-1"));
        assert!(!newer_than_installed(&p.version, "0.6.20-2"));
        assert!(!newer_than_installed(&p.version, "0.6.20-3"));
        // The channel choice is unchanged: the stable channel still sees only 0.6.19-2.
        let s = pick(&list, &stable).unwrap();
        assert_eq!((s.version.as_str(), s.prerelease), ("0.6.19-2", false));
        assert!(!newer_than_installed(&s.version, "0.6.20-1"));
        // Epochs: file names never carry one, so the installed package's epoch is kept.
        assert!(newer_than_installed(&p.version, "1:0.6.20-1"));
        assert!(!newer_than_installed(&p.version, "1:0.6.20-2"));
        assert!(newer_than_installed(&p.version, "2:0.6.19-1"));
        assert!(!newer_than_installed(&p.version, "2:0.6.21-1"));
        // A tilde sorts before the release it leads up to.
        assert!(newer_than_installed(&p.version, "0.6.20~rc1-1"));
        assert!(newer_than_installed(&p.version, "0.6.20-2~bpo1"));
        // Releases rank by the package version too: 0.6.20-2 beats a tag that says 0.6.20-1.
        let ranked = json!([
            rel("horizon-v0.6.20", "axentra-horizon_0.6.20-2_amd64.deb", Some(&h), false),
            rel("horizon-v0.6.20-1", "axentra-horizon_0.6.20-1_amd64.deb", Some(&h), false),
        ]);
        assert_eq!(pick(&ranked, &stable).unwrap().version, "0.6.20-2");
    }

    #[test]
    fn deb_file_names_give_the_package_version_when_they_agree_with_the_tag() {
        use crate::probe::newer_than_installed;
        assert_eq!(deb_file_version("axentra-horizon_0.6.20-2_amd64.deb"), Some("0.6.20-2"));
        assert_eq!(deb_file_version("AXENTRA-HORIZON_0.6.20-2_AMD64.DEB"), Some("0.6.20-2"));
        assert_eq!(deb_file_version("axentra-pdf-preview_0.3.8~rust-preview.12_amd64.deb"), Some("0.3.8~rust-preview.12"));
        assert_eq!(deb_file_version("axentra-probe-test_preview_amd64.deb"), None);
        assert_eq!(deb_file_version("axentra-horizon_0.6.20-2.deb"), None);
        assert_eq!(deb_file_version("a_1_b_c.deb"), None);
        assert_eq!(deb_file_version("AxentraSpaces-0.1.2-Setup.exe"), None);
        assert_eq!(deb_file_version(".deb"), None);
        assert_eq!(offered_version("axentra-horizon_0.6.20-2_amd64.deb", "0.6.20"), "0.6.20-2");
        assert_eq!(offered_version("axentra-horizon_0.6.20-2_amd64.deb", "0.6.20-2"), "0.6.20-2");
        assert_eq!(offered_version("axentra-horizon_0.6.20_amd64.deb", "0.6.20"), "0.6.20");
        // A .deb named for another version keeps the tag's, as before; so does a tilde turned
        // into a dot ("0.6.21.rc1" would sort above 0.6.21).
        assert_eq!(offered_version("axentra-horizon_0.6.19-5_amd64.deb", "0.6.20"), "0.6.20");
        assert_eq!(offered_version("axentra-horizon_0.6.21.rc1-1_amd64.deb", "0.6.21"), "0.6.21");
        assert_eq!(offered_version("AxentraSpaces-0.1.2-Setup.exe", "0.1.2"), "0.1.2");
        // Tilde: a release candidate's package is older than the release.
        let rc = offered_version("axentra-horizon_0.6.21~rc1-1_amd64.deb", "0.6.21~rc1");
        assert_eq!(rc, "0.6.21~rc1-1");
        assert!(newer_than_installed(&rc, "0.6.20-2"));
        assert!(!newer_than_installed(&rc, "0.6.21-1"));
        assert!(newer_than_installed("0.6.21-1", &rc));
    }

    /// After the SHA-256 check, the package's control Version must be the one its file name
    /// promised (the epoch is not in file names, so any epoch matches).
    #[cfg(target_os = "linux")]
    #[test]
    fn downloaded_deb_must_carry_the_offered_version() {
        let root = std::env::temp_dir().join(format!("axc-debver-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let deb = |n: usize, version: &str| -> PathBuf {
            let stage = root.join(format!("stage{n}"));
            std::fs::create_dir_all(stage.join("DEBIAN")).unwrap();
            std::fs::write(stage.join("DEBIAN/control"), format!("Package: axentra-probe-test\nVersion: {version}\nArchitecture: amd64\nMaintainer: Test\nDescription: test\n")).unwrap();
            let out = root.join(format!("{n}.deb"));
            let built = Command::new("/usr/bin/dpkg-deb").args(["--root-owner-group", "--build"]).arg(&stage).arg(&out)
                .stdout(std::process::Stdio::null()).status().unwrap();
            assert!(built.success());
            out
        };
        let h = format!("sha256:{}", "c".repeat(64));
        let r = Release { repo: "x/y".into(), tag_prefix: "horizon-v".into(), asset_suffix: Some("_amd64.deb".into()), ..Default::default() };
        let info = pick(&json!([rel("horizon-v0.6.20", "axentra-horizon_0.6.20-2_amd64.deb", Some(&h), false)]), &r).unwrap();
        assert_eq!(check_deb_version(&deb(1, "0.6.20-2"), &info), Ok(()));
        assert_eq!(check_deb_version(&deb(2, "1:0.6.20-2"), &info), Ok(()));
        let older = check_deb_version(&deb(3, "0.6.20-1"), &info).unwrap_err();
        assert!(older.contains("0.6.20-1") && older.contains("wasn't opened"), "{older}");
        assert!(check_deb_version(&deb(4, "0.6.20~rc1-2"), &info).is_err());
        assert!(check_deb_version(&root.join("missing.deb"), &info).unwrap_err().contains("Couldn't read"));
        // A version taken from the tag (file name without one) is not checked against the package.
        let tag_only = pick(&json!([rel("horizon-v0.6.20", "axentra-horizon_preview_amd64.deb", Some(&h), false)]), &r).unwrap();
        assert_eq!(tag_only.version, "0.6.20");
        assert_eq!(check_deb_version(&root.join("missing.deb"), &tag_only), Ok(()));
        std::fs::remove_dir_all(root).unwrap();
    }
}
