//! The app list: one JSON manifest per app.
//!
//! Four sources, later ones winning for the same `id` (merged key by key, except yours):
//!   1. built in      apps/*.json compiled into the exe
//!   2. catalog       catalog.json in the Zorin-Apps repo (store.rs), so new apps can be
//!                    offered without a Command update
//!   3. discovered    `axentra.app.json` at the top of any folder under the scan roots
//!                    (default %USERPROFILE%\code), so a new app registers itself from its repo
//!   4. yours         %APPDATA%\Axentra\Command\apps\<id>.json (what "Add app" / "Edit" write)
//!
//! Paths in a manifest may use `~`, `%VAR%` and `{source}` (the app's source folder).

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::Value;

const BUILTIN: &[(&str, &str)] = &[
    ("command", include_str!("../apps/command.json")),
    ("space", include_str!("../apps/space.json")),
    ("notepad", include_str!("../apps/notepad.json")),
    ("pdf", include_str!("../apps/pdf.json")),
    ("zip", include_str!("../apps/zip.json")),
    ("terminal", include_str!("../apps/terminal.json")),
    ("word", include_str!("../apps/word.json")),
    ("excel", include_str!("../apps/excel.json")),
    ("usb", include_str!("../apps/usb.json")),
    ("lab-manager", include_str!("../apps/lab-manager.json")),
];

pub const MANIFEST_NAME: &str = "axentra.app.json";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AppDef {
    pub id: String,
    pub name: String,
    pub tagline: String,
    /// "desktop" | "extension" | "web" | "tool"
    pub kind: String,
    /// Sort order on the board (lower first); ties sort by name.
    pub order: i32,
    /// CSS colour for the card's accent.
    pub accent: String,
    /// .png / .svg / .ico file.
    pub icon: Option<String>,
    pub install: Install,
    pub launch: Option<Launch>,
    /// Exe names that mean "running" (e.g. "CrystalWire.exe").
    pub process: Vec<String>,
    /// A Windows service to report on (e.g. "AxentraCrystalWire").
    pub service: Option<String>,
    pub source: Option<Source>,
    pub dist: Option<Dist>,
    /// Folder with the app's public docs (Axentra-Software/<Product>), with releases/<ver>.md.
    pub docs: Option<String>,
    pub links: Vec<Link>,
    /// Extra items for this app's submenu in the grouped tray (see docs/TRAY-HOST.md).
    pub tray: Vec<TrayItem>,
    /// The app's tray-status.json (counts for badges). Default:
    /// %LOCALAPPDATA%\Axentra\<name without "Axentra", no spaces>\tray-status.json
    pub status_file: Option<String>,
    /// Arguments that start the app quietly (tray only), used by "Start with Command".
    /// Without them the app is started like Open and shows its window.
    pub background_args: Option<Vec<String>>,
    /// Where to get it: a GitHub Releases feed (see store.rs).
    pub release: Option<Release>,
    /// Where this definition came from: builtin | discovered | user. Set on load.
    #[serde(skip_deserializing)]
    pub origin: String,
    /// The file it was read from (discovered / user).
    #[serde(skip_deserializing)]
    pub file: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Install {
    /// Uninstall subkey name (e.g. Inno's "{GUID}_is1"), looked up in HKLM, WOW6432Node and HKCU.
    pub uninstall_key: Option<String>,
    /// Or match the uninstall entry's DisplayName (exact, or prefix when it ends in '*').
    pub display_name: Option<String>,
    /// The installed exe; its file version is used when there's no uninstall entry.
    pub exe: Option<String>,
    /// Unpacked browser extension: the folder Edge loads it from.
    pub extension_path: Option<String>,
    /// Stable signed browser-extension ID, when installed from a CRX package.
    pub extension_id: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Launch {
    pub exe: Option<String>,
    pub args: Vec<String>,
    pub url: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Source {
    pub path: String,
    /// File holding the source version, relative to `path` (Cargo.toml, manifest.json, *.csproj, pyproject.toml).
    pub version_file: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Dist {
    /// Folder the build drops installers into.
    pub path: String,
    /// Installer file name around the version, e.g. "AxentraCrystalWire-" + ver + "-Setup.exe".
    pub prefix: String,
    pub suffix: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Link {
    pub label: String,
    pub url: String,
}

/// Releases on GitHub: tags "<tag_prefix><version>" in `repo`; the asset whose name ends
/// with `asset_suffix` (default "-Setup.exe") is the installer.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Release {
    pub repo: String,
    pub tag_prefix: String,
    pub asset_suffix: Option<String>,
    /// Also offer pre-releases.
    pub prerelease: bool,
}

/// One tray menu item: run the app's launch exe with `args` (single-instance apps forward
/// them to the running copy), or open `url`. `running_only` hides it while the app is closed.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct TrayItem {
    pub label: String,
    pub args: Vec<String>,
    pub url: Option<String>,
    pub running_only: bool,
    /// Draw a separator above this item.
    pub separator: bool,
}

// ---------------------------------------------------------------- settings

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub close_to_tray: bool,
    /// Folders whose sub-folders are checked for axentra.app.json.
    pub scan_roots: Vec<String>,
    /// App ids hidden from the board.
    pub hidden: Vec<String>,
    /// Host one tray icon for the whole suite; apps that follow docs/TRAY-HOST.md hide theirs.
    pub group_tray: bool,
    /// App ids Command starts when it starts at sign-in ("Start with Command").
    pub start_with_command: Vec<String>,
    /// Testing channel: also offer GitHub pre-releases on this PC.
    pub prereleases: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { close_to_tray: true, scan_roots: vec!["~/code".into()], hidden: Vec::new(), group_tray: true, start_with_command: Vec::new(), prereleases: false }
    }
}

static SETTINGS: Mutex<Option<Settings>> = Mutex::new(None);

pub fn data_dir() -> PathBuf {
    if let Some(home) = std::env::var_os("AXENTRA_COMMAND_HOME") {
        return PathBuf::from(home);
    }
    #[cfg(windows)]
    { std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join(r"Axentra\Command") }
    #[cfg(target_os="linux")]
    { crate::win::data_home().join("command") }
}

fn settings_path() -> PathBuf {
    data_dir().join("settings.json")
}

pub fn user_apps_dir() -> PathBuf {
    data_dir().join("apps")
}

pub fn settings() -> Settings {
    let mut g = SETTINGS.lock().unwrap();
    g.get_or_insert_with(|| std::fs::read(settings_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()).clone()
}

pub fn set_settings(s: Settings) -> Result<(), String> {
    let p = settings_path();
    std::fs::create_dir_all(p.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::write(&p, serde_json::to_vec_pretty(&s).unwrap()).map_err(|e| e.to_string())?;
    *SETTINGS.lock().unwrap() = Some(s);
    Ok(())
}

// ---------------------------------------------------------------- loading

/// Every app (hidden ones included), sorted for the board.
///
/// Built-in, catalog and discovered manifests MERGE key by key (objects recursively), so a
/// repo's axentra.app.json only needs the fields it changes. Your own copy (Edit / Add app)
/// replaces the merged result outright, so what you see in the editor is what you get.
pub fn load() -> Vec<AppDef> {
    let mut apps: Vec<(String, Value, String, Option<String>)> = Vec::new(); // id, json, origin, file
    let mut put = |v: Value, origin: &str, file: Option<&Path>, replace: bool| {
        let Some(id) = v["id"].as_str().map(str::to_string).filter(|id| valid_id(id)) else { return };
        let file = file.map(|f| f.display().to_string());
        match apps.iter_mut().find(|x| x.0 == id) {
            Some(x) => {
                if replace {
                    x.1 = v;
                } else {
                    merge(&mut x.1, v);
                }
                x.2 = origin.into();
                x.3 = file;
            }
            None => apps.push((id, v, origin.into(), file)),
        }
    };
    for (_, json) in BUILTIN {
        if let Ok(v) = serde_json::from_str::<Value>(json) {
            put(v, "builtin", None, false);
        }
    }
    for v in crate::store::catalog_apps() {
        put(v, "catalog", None, false);
    }
    for root in settings().scan_roots {
        let root = expand(&root, None);
        let Ok(rd) = std::fs::read_dir(&root) else { continue };
        let mut dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        dirs.sort();
        for dir in dirs {
            let f = dir.join(MANIFEST_NAME);
            if let Some(mut v) = read_json(&f) {
                // A repo's own manifest knows where its source is.
                if v.get("source").map_or(true, Value::is_null) {
                    v["source"] = serde_json::json!({ "path": dir.display().to_string() });
                }
                put(v, "discovered", Some(&f), false);
            }
        }
    }
    #[cfg(target_os="linux")]
    if let Ok(rd) = std::fs::read_dir("/usr/share/axentra/command/apps") {
        let mut files: Vec<PathBuf> = rd.flatten().map(|e|e.path()).filter(|p|p.extension().is_some_and(|x|x=="json")).collect();
        files.sort();
        for f in files { if let Some(v)=read_json(&f) { put(v,"package",Some(&f),false); } }
    }
    if let Ok(rd) = std::fs::read_dir(user_apps_dir()) {
        let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect();
        files.sort();
        for f in files {
            if let Some(v) = read_json(&f) {
                put(v, "user", Some(&f), true);
            }
        }
    }
    let mut out: Vec<AppDef> = apps
        .into_iter()
        .filter_map(|(_, v, origin, file)| {
            let mut a: AppDef = serde_json::from_value(v).ok()?;
            // Older remote catalogs can still advertise the pre-suite install paths.
            // Migrate only those defaults; explicit user manifests remain authoritative.
            if origin != "user" {
                a.install.exe = a.install.exe.map(|p| suite_default_path(&a.id, &p));
                if let Some(launch) = &mut a.launch {
                    launch.exe = launch.exe.take().map(|p| suite_default_path(&a.id, &p));
                }
                if a.id == "zip" { a.name = "Axentra Archive".into(); }
            }
            #[cfg(target_os="linux")]
            if origin != "user" { linux_defaults(&mut a); }
            a.origin = origin;
            a.file = file;
            Some(a)
        })
        .collect();
    out.sort_by(|a, b| a.order.cmp(&b.order).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    out
}

/// Translate only the known legacy default for this built-in app.
fn suite_default_path(id: &str, path: &str) -> String {
    let Some(builtin) = builtin(id) else { return path.into() };
    let Some(preferred) = builtin.install.exe else { return path.into() };
    let normalized = path.replace('\\', "/").to_lowercase();
    let exe = preferred.rsplit('/').next().unwrap_or("");
    let old_name = if id == "zip" { "Axentra Zip" } else { builtin.name.as_str() };
    for root in ["%LOCALAPPDATA%/Programs", "%ProgramFiles%"] {
        if normalized == format!("{root}/{old_name}/{exe}").to_lowercase() {
            return preferred;
        }
    }
    path.into()
}

/// Deep merge: objects key by key; anything else (arrays included) is replaced.
pub fn merge(base: &mut Value, over: Value) {
    match (base, over) {
        (Value::Object(b), Value::Object(o)) => {
            for (k, v) in o {
                match b.get_mut(&k) {
                    Some(slot) if slot.is_object() && v.is_object() => merge(slot, v),
                    _ => {
                        b.insert(k, v);
                    }
                }
            }
        }
        (b, o) => *b = o,
    }
}

fn read_json(f: &Path) -> Option<Value> {
    let bytes = std::fs::read(f).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')).ok().filter(Value::is_object)
}

pub fn find(id: &str) -> Option<AppDef> {
    load().into_iter().find(|a| a.id == id)
}

pub fn builtin(id: &str) -> Option<AppDef> {
    BUILTIN.iter().find(|(k, _)| *k == id).and_then(|(_, j)| serde_json::from_str(j).ok())
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

/// Save (create or replace) your copy of an app.
pub fn save_user(mut a: AppDef) -> Result<AppDef, String> {
    a.id = a.id.trim().to_string();
    if !valid_id(&a.id) {
        return Err("The id may use only a-z, 0-9, '-' and '_' (up to 64 characters).".into());
    }
    if a.name.trim().is_empty() {
        return Err("Give the app a name.".into());
    }
    let dir = user_apps_dir();
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let mut v = serde_json::to_value(&a).map_err(|e| e.to_string())?;
    if let Some(o) = v.as_object_mut() {
        o.remove("origin");
        o.remove("file");
    }
    std::fs::write(dir.join(format!("{}.json", a.id)), serde_json::to_vec_pretty(&v).unwrap()).map_err(|e| e.to_string())?;
    a.origin = "user".into();
    Ok(a)
}

/// Remove your copy. A built-in or discovered app with the same id shows again.
pub fn delete_user(id: &str) -> Result<(), String> {
    if !valid_id(id) {
        return Err("bad id".into());
    }
    let f = user_apps_dir().join(format!("{id}.json"));
    if f.exists() {
        std::fs::remove_file(f).map_err(|e| e.to_string())?;
    }
    Ok(())
}

// ---------------------------------------------------------------- paths

/// `~`, `%VAR%` and `{source}` expansion; forward slashes become backslashes.
pub fn expand(p: &str, source: Option<&str>) -> PathBuf {
    let mut s = p.trim().to_string();
    if let Some(src) = source {
        s = s.replace("{source}", src);
    }
    if s == "~" || s.starts_with("~/") || s.starts_with("~\\") {
        let home = std::env::var(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).unwrap_or_default();
        s = format!("{home}{}", &s[1..]);
    }
    let mut out = String::new();
    let mut rest = s.as_str();
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after.find('%') {
            Some(j) if j > 0 => {
                let name = &after[..j];
                match std::env::var(name) {
                    Ok(v) => out.push_str(&v),
                    Err(_) => {
                        out.push('%');
                        out.push_str(name);
                        out.push('%');
                    }
                }
                rest = &after[j + 1..];
            }
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    #[cfg(windows)]
    { PathBuf::from(out.replace('/', "\\")) }
    #[cfg(target_os="linux")]
    { PathBuf::from(out) }
}

impl AppDef {
    pub fn source_dir(&self) -> Option<PathBuf> {
        self.source.as_ref().filter(|s| !s.path.trim().is_empty()).map(|s| expand(&s.path, None))
    }

    /// Resolve new, registered and legacy installs during the suite path transition.
    pub fn installed_exe(&self, requested: &str) -> PathBuf {
        let preferred = self.path(requested);
        if preferred.is_file() { return preferred; }
        let entry = self.install.uninstall_key.as_deref().and_then(crate::win::uninstall_by_key)
            .or_else(|| self.install.display_name.as_deref().and_then(crate::win::uninstall_by_name));
        if let Some(name) = preferred.file_name() {
            if let Some(location) = entry.and_then(|e| e.location) {
                let registered = PathBuf::from(location).join(name);
                if registered.is_file() { return registered; }
            }
            // Only suite defaults get legacy fallback; custom manifest paths stay explicit.
            let suite = expand("%ProgramFiles%/Axentra", None);
            if preferred.starts_with(&suite) {
                let old_name = match self.id.as_str() {
                    "pdf" => "Axentra PDF", "zip" => "Axentra Zip",
                    "command" => "Axentra Command", "crystalwire" => "Axentra CrystalWire",
                    "ghost" => "Axentra Ghost", "mail" => "Axentra Mail",
                    "spaces" => "Axentra Spaces", "vault" => "Axentra Vault", _ => "",
                };
                if !old_name.is_empty() {
                    for root in ["%LOCALAPPDATA%/Programs", "%ProgramFiles%"] {
                        let legacy = expand(root, None).join(old_name).join(name);
                        if legacy.is_file() { return legacy; }
                    }
                }
            }
        }
        preferred
    }

    /// Expand a manifest path relative to this app.
    pub fn path(&self, p: &str) -> PathBuf {
        let src = self.source_dir().map(|d| d.display().to_string());
        expand(p, src.as_deref())
    }
}

#[cfg(test)]
mod tests {
    use super::*;


    #[test]
    fn suite_install_paths_and_archive_registration() {
        for (id, folder) in [("command", "Command"), ("pdf", "PDF"), ("zip", "Archive")] {
            let app = builtin(id).expect("suite app is built in");
            let prefix = format!("%ProgramFiles%/Axentra/{folder}/");
            assert!(app.install.exe.as_ref().unwrap().starts_with(&prefix), "{id}");
            assert_eq!(app.install.exe, app.launch.unwrap().exe);
        }
        assert_eq!(builtin("zip").unwrap().name, "Axentra Archive");
    }

    #[cfg(windows)]
    #[test]
    fn resolves_new_and_legacy_installs_without_changing_custom_paths() {
        let root = std::env::temp_dir().join(format!("axentra-path-test-{}", std::process::id()));
        let old_pf = std::env::var_os("ProgramFiles");
        let old_local = std::env::var_os("LOCALAPPDATA");
        std::env::set_var("ProgramFiles", root.join("pf"));
        std::env::set_var("LOCALAPPDATA", root.join("local"));
        let mut app = builtin("zip").unwrap();
        app.install.uninstall_key = None;
        app.install.display_name = None;
        let requested = app.install.exe.clone().unwrap();
        let preferred = app.path(&requested);
        let legacy = root.join("local/Programs/Axentra Zip/AxentraZip.exe");
        std::fs::create_dir_all(legacy.parent().unwrap()).unwrap();
        std::fs::write(&legacy, b"fixture").unwrap();
        assert_eq!(app.installed_exe(&requested), legacy);
        std::fs::create_dir_all(preferred.parent().unwrap()).unwrap();
        std::fs::write(&preferred, b"fixture").unwrap();
        assert_eq!(app.installed_exe(&requested), preferred);
        let custom = root.join("custom/AxentraZip.exe").display().to_string();
        assert_eq!(app.installed_exe(&custom), PathBuf::from(&custom));
        if let Some(v) = old_pf { std::env::set_var("ProgramFiles", v); } else { std::env::remove_var("ProgramFiles"); }
        if let Some(v) = old_local { std::env::set_var("LOCALAPPDATA", v); } else { std::env::remove_var("LOCALAPPDATA"); }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn old_catalog_paths_follow_the_suite_layout() {
        assert_eq!(suite_default_path("zip", "%LOCALAPPDATA%/Programs/Axentra Zip/AxentraZip.exe"),
            "%ProgramFiles%/Axentra/Archive/AxentraZip.exe");
        assert_eq!(suite_default_path("zip", "D:/Custom/AxentraZip.exe"), "D:/Custom/AxentraZip.exe");
        assert_eq!(suite_default_path("other", "D:/Other.exe"), "D:/Other.exe");
    }

    #[test]
    fn builtins_parse() {
        for (id, json) in BUILTIN {
            let a: AppDef = serde_json::from_str(json).unwrap_or_else(|e| panic!("{id}: {e}"));
            assert_eq!(&a.id, id);
            assert!(!a.name.is_empty());
        }
    }

    /// Every shared app is offered from this repo and points at what its package installs.
    #[cfg(target_os="linux")]
    #[test]
    fn shared_apps_are_installable_from_the_repo() {
        for (id, json) in BUILTIN {
            let mut a: AppDef = serde_json::from_str(json).unwrap();
            linux_defaults(&mut a);
            let r = a.release.as_ref().unwrap_or_else(|| panic!("{id} has no release feed"));
            assert_eq!((r.repo.as_str(), r.tag_prefix.as_str()), ("MECMwithShawn/Zorin-Apps", format!("{id}-v").as_str()));
            let exe = a.install.exe.clone().unwrap();
            assert!(exe.starts_with("/opt/axentra/") || exe.starts_with("/usr/bin/axentra-"), "{id}: {exe}");
            assert_eq!(a.launch.unwrap().exe, Some(exe), "{id}");
        }
    }

    #[cfg(target_os="linux")]
    #[test]
    fn linux_usb_uses_the_packaged_executable_and_keeps_custom_paths() {
        let mut app: AppDef = serde_json::from_str(include_str!("../apps/usb.json")).unwrap();
        linux_defaults(&mut app);
        assert_eq!(app.install.exe.as_deref(), Some("/usr/bin/axentra-usb"));
        assert_eq!(app.launch.as_ref().unwrap().exe.as_deref(), Some("/usr/bin/axentra-usb"));
        app.install.exe = Some("/home/example/custom-usb".into());
        app.launch.as_mut().unwrap().exe = app.install.exe.clone();
        linux_defaults(&mut app);
        assert_eq!(app.install.exe.as_deref(), Some("/home/example/custom-usb"));
        assert_eq!(app.launch.unwrap().exe.as_deref(), Some("/home/example/custom-usb"));
    }

    #[test]
    fn expands_paths() {
        std::env::set_var("AXC_TEST_VAR", r"C:\X");
        assert_eq!(expand("%AXC_TEST_VAR%/a", None), PathBuf::from(if cfg!(windows) { r"C:\X\a" } else { r"C:\X/a" }));
        assert_eq!(expand("{source}/dist", Some(r"C:\src")), PathBuf::from(if cfg!(windows) { r"C:\src\dist" } else { r"C:\src/dist" }));
        assert_eq!(expand("100%", None), PathBuf::from("100%"));
        assert_eq!(expand("%NOPE_NOT_SET_AXC%", None), PathBuf::from("%NOPE_NOT_SET_AXC%"));
        assert!(!expand("~/code", None).display().to_string().starts_with('~'));
    }

    #[test]
    fn ids() {
        assert!(valid_id("my-app_2"));
        assert!(!valid_id("../x"));
        assert!(!valid_id("A"));
        assert!(!valid_id(""));
    }
}

#[cfg(target_os="linux")]
fn linux_defaults(a: &mut AppDef) {
    // Convert only Windows suite defaults. User manifests and explicit Unix paths stay intact.
    let folder=match a.id.as_str() { "zip"=>"archive", other=>other };
    let windows_path=|s:&str| s.contains('%') || s.contains('\\') || s.ends_with(".exe");
    if let Some(exe)=a.install.exe.as_ref().filter(|s|windows_path(s)) {
        let name=exe.rsplit(['/', '\\']).next().unwrap_or("").trim_end_matches(".exe");
        let target=if a.id=="usb" { "/usr/bin/axentra-usb".to_owned() }
            else { format!("/opt/axentra/{folder}/{name}") };
        a.install.exe=Some(target.clone());
        if let Some(l)=&mut a.launch { if l.exe.as_ref().is_some_and(|s|windows_path(s)) { l.exe=Some(target); } }
    }
    a.install.uninstall_key=Some(format!("axentra-{folder}")); a.install.display_name=None;
    a.process=a.process.iter().map(|s|s.trim_end_matches(".exe").to_string()).collect();
    if a.service.is_some() { a.service=Some(format!("axentra-{folder}.service")); }
    if let Some(s)=&mut a.source {
        if windows_path(&s.path) { s.path=format!("~/code/axentra-{}", a.id); }
    }
    if let Some(d)=&mut a.dist { if d.suffix.ends_with(".exe") { d.prefix=format!("axentra-{folder}_"); d.suffix="_amd64.deb".into(); } }
    if a.icon.as_ref().is_some_and(|s|windows_path(s)) { a.icon=Some(format!("/usr/share/icons/hicolor/256x256/apps/axentra-{folder}.png")); }
    if a.id=="horizon" {
        if let Some(l)=&mut a.launch { if l.exe.as_deref()==Some("msedge.exe") { l.exe=Some("microsoft-edge".into()); } }
    }
    if a.status_file.as_ref().is_none_or(|s|windows_path(s)) { a.status_file=Some(crate::win::data_home().join(folder).join("tray-status.json").display().to_string()); }
}
