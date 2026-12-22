//! AxentraCommand.exe: one window for every Axentra app.
//!
//! A WebView2 page (embedded HTML/JS) served over the private `axc` scheme
//! (http://axc.localhost/). The page asks `/api/*` for the app list and live status, and
//! for a fixed set of actions (launch, open folders, run an installer, build). It never
//! runs arbitrary commands: every action resolves through an app's manifest.
//!
//!   AxentraCommand.exe               open the window (or bring the running one forward)
//!   AxentraCommand.exe --background  start in the tray only (used by "Start with Windows")
//!   AxentraCommand.exe --serve PORT  developer mode: page + API on 127.0.0.1:PORT
#![cfg_attr(windows, windows_subsystem = "windows")]

mod smoke_webview;
mod window_chrome;
mod horizon;
mod horizon_mail;
#[cfg(target_os = "linux")]
mod icon_packs;
mod logo;
mod probe;
mod registry;
mod store;
#[cfg(windows)]
mod win;
#[cfg(target_os="linux")]
#[path="linux.rs"]
mod win;

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use registry::AppDef;
use serde_json::{json, Value};
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::window::{Icon, WindowBuilder};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu};
use tray_icon::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use wry::http::{header::CONTENT_TYPE, Request, Response, StatusCode};
use wry::WebViewBuilder;

const INDEX: &str = include_str!("../ui/index.html");
const JS: &str = include_str!("../ui/app.js");
const CSS: &str = include_str!("../ui/app.css");
const CHANGELOG: &str = include_str!("../docs/CHANGELOG.md");
#[cfg(windows)]
const ORIGIN: &str = "http://axc.localhost";
#[cfg(target_os="linux")]
const ORIGIN: &str = "axc://localhost";
const TITLE: &str = "Axentra Command";
const APP_ID: &str = "Axentra.Command";
const VERSION: &str = env!("CARGO_PKG_VERSION");
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

#[derive(Debug)]
enum UserEvent {
    /// The app list changed: rebuild the tray menu.
    AppsChanged,
    Show,
    Window(window_chrome::Action),
}

static PROXY: OnceLock<Mutex<EventLoopProxy<UserEvent>>> = OnceLock::new();

fn send(ev: UserEvent) {
    if let Some(p) = PROXY.get() {
        let _ = p.lock().unwrap().send_event(ev);
    }
}

fn main() {
    if std::env::current_exe().ok().and_then(|p|p.file_name().map(|n|n.to_string_lossy().eq_ignore_ascii_case("AxentraCommandBridge.exe"))).unwrap_or(false) { horizon::run();return; }
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a|a=="--native-host") { horizon::run(); return; }
    if let Some(port) = args.iter().position(|a| a == "--serve").and_then(|i| args.get(i + 1)).and_then(|p| p.parse().ok()) {
        dev_server(port);
        return;
    }
    let background = args.iter().any(|a| a == "--background");
    if !single_instance(background) {
        return;
    }
    #[cfg(windows)]
    unsafe {
        windows_sys::Win32::UI::Shell::SetCurrentProcessExplicitAppUserModelID(win::wide(APP_ID).as_ptr());
    }

    #[cfg(target_os="linux")]
    {
        // Desktop launchers identify a window by this name, not its executable's
        // spelling. Direct launch and /usr/bin symlinks must share one identity.
        gtk::glib::set_prgname(Some("axentra-command"));
        gtk::glib::set_application_name(TITLE);
    }
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    #[cfg(target_os="linux")]
    gtk::gdk::set_program_class("Axentra-command");
    let _ = PROXY.set(Mutex::new(event_loop.create_proxy()));
    #[cfg(target_os="linux")]
    if let Err(e)=win::listen_show() { fatal(&e); return; }
    let window = WindowBuilder::new()
        .with_title(TITLE)
        .with_decorations(false)
        .with_maximized(true)
        .with_inner_size(LogicalSize::new(1220.0, 800.0))
        .with_min_inner_size(LogicalSize::new(760.0, 520.0))
        .with_window_icon(Some(window_icon()))
        .with_visible(!background)
        .build(&event_loop)
        .expect("create window");

    // Keep WebView2's profile per-user (not next to the exe under Program Files).
    #[cfg(windows)]
    let data_dir = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join(r"Axentra\Command\WebView2");
    #[cfg(target_os="linux")]
    let data_dir = registry::data_dir().join("WebKit");
    let _ = std::fs::create_dir_all(&data_dir);
    let mut web_context = wry::WebContext::new(Some(data_dir));
    let webview = WebViewBuilder::with_web_context(&mut web_context)
        .with_initialization_script(&smoke_webview::script("/api/state", "GET", "{}"))
        .with_ipc_handler(|request| {
            if let Some(action) = window_chrome::parse(&request) {
                send(UserEvent::Window(action));
            } else {
                smoke_webview::receive(request);
            }
        })
        .with_asynchronous_custom_protocol("axc".into(), |_id, req, responder| {
            std::thread::spawn(move || responder.respond(handle_webview(req)));
        })
        .with_navigation_handler(|url| url == ORIGIN || url.starts_with(&format!("{ORIGIN}/")) || url == "about:blank")
        .with_background_color((11, 14, 30, 255))
        .with_url(format!("{ORIGIN}/"))
        .with_devtools(cfg!(debug_assertions));
    #[cfg(target_os="linux")]
    let webview = { use wry::WebViewBuilderExtUnix; use tao::platform::unix::WindowExtUnix; webview.build_gtk(window.default_vbox().expect("GTK container")) };
    #[cfg(not(target_os="linux"))]
    let webview = webview.build(&window);
    let webview = match webview {
        Ok(w) => w,
        Err(e) => {
            fatal(&format!("Couldn't start the system webview: {e}"));
            return;
        }
    };

    let open_item = MenuItem::new("Open Axentra Command", true, None);
    let group_item = CheckMenuItem::new("Group Axentra tray icons here", true, registry::settings().group_tray, None);
    let startup_item = CheckMenuItem::new(if cfg!(windows) { "Start with Windows" } else { "Start at sign-in" }, true, start_with_windows(), None);
    let exit_item = MenuItem::new("Exit", true, None);
    let fixed = TrayFixed { open: &open_item, group: &group_item, startup: &startup_item, exit: &exit_item };
    let built = tray_menu(&fixed);
    let mut menu_ids = built.ids;
    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(built.menu))
        .with_menu_on_left_click(false)
        .with_tooltip(&built.tooltip)
        .with_icon(tray_icon::Icon::from_rgba(tray_icon_rgba(built.danger, built.review, built.updates), 32, 32).expect("tray icon"))
        .build()
        .ok();
    // Stand in for the other apps' tray icons (they watch for this; docs/TRAY-HOST.md).
    let mut host: Option<win::TrayHost> = None;
    sync_tray_host(&mut host, tray.is_some());
    spawn_tray_watcher();
    // Signed in (Run entry → --background): start the apps chosen for "Start with Command".
    // Opening Command by hand never starts anything.
    if background {
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_secs(3));
            start_with_command();
        });
    }

    let mut last_maximized = None;
    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        let _ = &webview;

        while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = ev {
                show(&window);
            }
        }
        while let Ok(ev) = MenuEvent::receiver().try_recv() {
            if ev.id == open_item.id() {
                show(&window);
            } else if ev.id == startup_item.id() {
                let _ = set_start_with_windows(!start_with_windows());
                startup_item.set_checked(start_with_windows());
            } else if ev.id == group_item.id() {
                let mut s = registry::settings();
                s.group_tray = !s.group_tray;
                let _ = registry::set_settings(s);
                group_item.set_checked(registry::settings().group_tray);
                sync_tray_host(&mut host, tray.is_some());
            } else if ev.id == exit_item.id() {
                *control_flow = ControlFlow::Exit;
            } else if let Some((app, action)) = menu_ids.get(&ev.id).filter(|(_, a)| a == "details") {
                show(&window);
                let _ = action;
                let id = serde_json::to_string(app).unwrap_or_default();
                let _ = webview.evaluate_script(&format!("window.axcOpen && window.axcOpen({id})"));
            } else if let Some((app, action)) = menu_ids.get(&ev.id) {
                if let Err(e) = act(app, action) {
                    fatal(&e);
                }
            }
        }

        match event {
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. }
            | Event::UserEvent(UserEvent::Window(window_chrome::Action::Close)) => {
                if registry::settings().close_to_tray && tray.is_some() {
                    window.set_visible(false);
                } else {
                    *control_flow = ControlFlow::Exit;
                }
            }
            Event::UserEvent(UserEvent::Show) => show(&window),
            Event::UserEvent(UserEvent::Window(action)) => {
                use window_chrome::Action;
                match action {
                    Action::State => last_maximized = None,
                    Action::Minimize => window.set_minimized(true),
                    Action::ToggleMaximize => window.set_maximized(!window.is_maximized()),
                    Action::Drag => { let _ = window.drag_window(); }
                    Action::Resize { edge } if !window.is_maximized() => {
                        let _ = window.drag_resize_window(edge.into());
                    }
                    Action::Resize { .. } | Action::Close => {}
                }
            }
            Event::UserEvent(UserEvent::AppsChanged) => {
                if let Some(tray) = &tray {
                    let fixed = TrayFixed { open: &open_item, group: &group_item, startup: &startup_item, exit: &exit_item };
                    let built = tray_menu(&fixed);
                    tray.set_menu(Some(Box::new(built.menu)));
                    let _ = tray.set_tooltip(Some(built.tooltip));
                    let _ = tray.set_icon(tray_icon::Icon::from_rgba(tray_icon_rgba(built.danger, built.review, built.updates), 32, 32).ok());
                    menu_ids = built.ids;
                }
                startup_item.set_checked(start_with_windows());
                group_item.set_checked(registry::settings().group_tray);
                sync_tray_host(&mut host, tray.is_some());
            }
            _ => {}
        }
        // Read the compositor's state, including changes made by keyboard shortcuts.
        let maximized = window.is_maximized();
        if last_maximized != Some(maximized) {
            let _ = webview.evaluate_script(&format!(
                "window.axcWindowState && window.axcWindowState({{maximized:{maximized}}})"
            ));
            last_maximized = Some(maximized);
        }
    });
}

struct TrayFixed<'a> {
    open: &'a MenuItem,
    group: &'a CheckMenuItem,
    startup: &'a CheckMenuItem,
    exit: &'a MenuItem,
}

struct TrayBuilt {
    menu: Menu,
    /// menu item → (app id, action for act())
    ids: HashMap<MenuId, (String, String)>,
    tooltip: String,
    danger: u64,
    review: u64,
    updates: usize,
}

/// (app id, name, version) of every installed app with a newer release on GitHub.
/// Refreshed by the tray watcher, so it works with the window closed.
static UPDATES: Mutex<Vec<(String, String, String)>> = Mutex::new(Vec::new());

fn refresh_updates() -> bool {
    let hidden = registry::settings().hidden;
    let found: Vec<(String, String, String)> = registry::load()
        .into_iter()
        .filter(|a| a.release.is_some() && !hidden.contains(&a.id))
        .filter_map(|a| probe::update_available(&a).map(|v| (a.id.clone(), a.name.clone(), v)))
        .collect();
    let mut g = UPDATES.lock().unwrap();
    let changed = *g != found;
    *g = found;
    changed
}

/// Visible apps with their running counts and tray-status badges.
fn tray_apps() -> Vec<(AppDef, usize, Option<probe::Badge>)> {
    let hidden = registry::settings().hidden;
    let procs = win::processes();
    registry::load().into_iter().filter(|a| !hidden.contains(&a.id)).map(|a| {
        let n = win::any_running(&procs, &a.process);
        let b = probe::badge(&a, n > 0);
        (a, n, b)
    }).collect()
}

fn badge_text(b: &probe::Badge) -> Option<String> {
    match (b.danger, b.review) {
        (0, 0) => None,
        (0, r) => Some(format!("{r} to review")),
        (d, 0) => Some(format!("{d} ⚠")),
        (d, r) => Some(format!("{d} ⚠ · {r} to review")),
    }
}

/// Command's icon with a dot: red = danger, amber = review, cyan = updates available.
fn tray_icon_rgba(danger: u64, review: u64, updates: usize) -> Vec<u8> {
    let n = 32usize;
    let mut rgba = logo::logo_rgba(n);
    let color = if danger > 0 {
        [251u8, 113, 133]
    } else if review > 0 {
        [251, 191, 36]
    } else if updates > 0 {
        [34, 211, 238]
    } else {
        return rgba;
    };
    let (cx, cy, r) = (24.5f32, 24.5f32, 7.0f32);
    for y in 0..n {
        for x in 0..n {
            let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
            let i = (y * n + x) * 4;
            if d <= r - 0.5 {
                rgba[i..i + 4].copy_from_slice(&[color[0], color[1], color[2], 255]);
            } else if d <= r + 1.5 {
                // dark ring so the dot reads on any taskbar
                rgba[i..i + 4].copy_from_slice(&[11, 14, 30, 255]);
            }
        }
    }
    rgba
}

/// Tray menu: open Command, then one submenu per app (Open + the app's own tray items),
/// then grouping, startup and exit.
fn tray_menu(f: &TrayFixed) -> TrayBuilt {
    let menu = Menu::new();
    let mut ids = HashMap::new();
    let _ = menu.append(f.open);
    // Updates first: one click each (downloads, checks SHA-256, runs Setup).
    let updates = UPDATES.lock().unwrap().clone();
    for (id, name, ver) in &updates {
        let item = MenuItem::new(format!("⬆  Update {name} to {ver}"), true, None);
        ids.insert(item.id().clone(), (id.clone(), "get".to_string()));
        let _ = menu.append(&item);
    }
    let _ = menu.append(&PredefinedMenuItem::separator());
    let apps: Vec<_> = tray_apps().into_iter().filter(|(a, _, _)| a.id != store::SELF_ID).collect();
    for (a, running, badge) in &apps {
        let mut label = if *running > 0 { format!("{}  ●", a.name) } else { a.name.clone() };
        if let Some(t) = badge.as_ref().and_then(badge_text) {
            label = format!("{label}   ({t})");
        }
        let sub = Submenu::new(&label, true);
        if a.launch.is_some() {
            let item = MenuItem::new(if *running > 0 { format!("Show {}", a.name) } else { format!("Open {}", a.name) }, true, None);
            ids.insert(item.id().clone(), (a.id.clone(), "launch".to_string()));
            let _ = sub.append(&item);
        }
        for (i, t) in a.tray.iter().enumerate() {
            if t.running_only && *running == 0 {
                continue;
            }
            if t.separator {
                let _ = sub.append(&PredefinedMenuItem::separator());
            }
            let item = MenuItem::new(&t.label, true, None);
            ids.insert(item.id().clone(), (a.id.clone(), format!("tray:{i}")));
            let _ = sub.append(&item);
        }
        let _ = sub.append(&PredefinedMenuItem::separator());
        let item = MenuItem::new("Details in Axentra Command", true, None);
        ids.insert(item.id().clone(), (a.id.clone(), "details".to_string()));
        let _ = sub.append(&item);
        let _ = menu.append(&sub);
    }
    let _ = menu.append_items(&[&PredefinedMenuItem::separator(), f.group, f.startup, &PredefinedMenuItem::separator(), f.exit]);
    let on: Vec<&str> = apps.iter().filter(|(_, n, _)| *n > 0).map(|(a, _, _)| a.name.trim_start_matches("Axentra ")).collect();
    let mut tooltip = if on.is_empty() { TITLE.to_string() } else { format!("{TITLE}\nRunning: {}", on.join(", ")) };
    let (mut danger, mut review) = (0, 0);
    for (a, _, b) in &apps {
        if let Some(b) = b {
            danger += b.danger;
            review += b.review;
            if let Some(t) = badge_text(b) {
                tooltip.push_str(&format!("\n{}: {t}", a.name.trim_start_matches("Axentra ")));
            }
        }
    }
    if !updates.is_empty() {
        let names: Vec<String> = updates.iter().map(|(_, n, v)| format!("{} {v}", n.trim_start_matches("Axentra "))).collect();
        tooltip.push_str(&format!("\nUpdates: {}", names.join(", ")));
    }
    // Windows cuts tray tooltips at 127 characters.
    if tooltip.chars().count() > 120 {
        tooltip = tooltip.chars().take(117).collect::<String>() + "…";
    }
    TrayBuilt { menu, ids, tooltip, danger, review, updates: updates.len() }
}

fn tray_host_name() -> &'static str {
    if std::env::var_os("AXENTRA_COMMAND_HOME").is_some() { win::TRAY_HOST_TEST_NAME } else { win::TRAY_HOST_NAME }
}

/// Hold the tray-host mutex exactly while grouping is on and our own icon exists.
fn sync_tray_host(host: &mut Option<win::TrayHost>, have_tray: bool) {
    let want = have_tray && registry::settings().group_tray;
    if want && host.is_none() {
        *host = win::TrayHost::claim(tray_host_name());
    } else if !want {
        *host = None;
    }
}

/// Rebuild the tray menu when an app starts or stops, so "●" and per-app items stay right;
/// check for updates in the background (the release feed itself is cached for 15 minutes).
fn spawn_tray_watcher() {
    std::thread::spawn(|| {
        let mut last = String::new();
        let started = std::time::Instant::now();
        let mut next_update_check = std::time::Duration::from_secs(5);
        loop {
            if started.elapsed() >= next_update_check {
                if refresh_updates() {
                    send(UserEvent::AppsChanged);
                }
                // Soon after start (the first feed fetch is in flight), then every 10 minutes.
                next_update_check = started.elapsed() + std::time::Duration::from_secs(if next_update_check.as_secs() < 30 { 25 } else { 600 });
            }
            let sig: String = tray_apps().iter().map(|(a, n, b)| {
                let b = b.clone().unwrap_or_default();
                format!("{}:{}:{}:{}:{};", a.id, (*n > 0) as u8, b.danger, b.review, b.tooltip.unwrap_or_default())
            }).collect();
            if sig != last {
                if !last.is_empty() {
                    send(UserEvent::AppsChanged);
                }
                last = sig;
            }
            std::thread::sleep(std::time::Duration::from_secs(3));
        }
    });
}

fn show(window: &tao::window::Window) {
    window.set_visible(true);
    window.set_minimized(false);
    window.set_focus();
}

/// Returns false if Axentra Command is already running (after bringing it forward).
#[cfg(windows)]
fn single_instance(background: bool) -> bool {
    use windows_sys::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, SetForegroundWindow, ShowWindow, SW_MAXIMIZE};
    let name = if std::env::var_os("AXENTRA_COMMAND_HOME").is_some() { "Local\\AxentraCommand.Test" } else { "Local\\AxentraCommand.App" };
    unsafe {
        let _mutex = CreateMutexW(std::ptr::null(), 0, win::wide(name).as_ptr()); // held for the process lifetime
        if GetLastError() != ERROR_ALREADY_EXISTS {
            return true;
        }
        if !background {
            let hwnd = FindWindowW(std::ptr::null(), win::wide(TITLE).as_ptr());
            if !hwnd.is_null() {
                ShowWindow(hwnd, SW_MAXIMIZE);
                SetForegroundWindow(hwnd);
            }
        }
    }
    false
}

fn window_icon() -> Icon {
    Icon::from_rgba(logo::logo_rgba(64), 64, 64).expect("icon")
}

fn fatal(msg: &str) {
    // No console in a windows-subsystem exe; leave a trace.
    let _ = std::fs::write(std::env::temp_dir().join("AxentraCommand-error.txt"), msg);
}

// ---------------------------------------------------------------- start with Windows

#[cfg(windows)]
fn start_with_windows() -> bool {
    if std::env::var_os("AXENTRA_COMMAND_HOME").is_some() {
        return false;
    }
    winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER)
        .open_subkey(RUN_KEY)
        .and_then(|k| k.get_value::<String, _>(TITLE))
        .is_ok()
}

#[cfg(windows)]
fn set_start_with_windows(on: bool) -> Result<(), String> {
    if std::env::var_os("AXENTRA_COMMAND_HOME").is_some() {
        return Err("Not in test mode (AXENTRA_COMMAND_HOME is set).".into());
    }
    let (k, _) = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER).create_subkey(RUN_KEY).map_err(|e| e.to_string())?;
    if on {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        k.set_value(TITLE, &format!("\"{}\" --background", exe.display())).map_err(|e| e.to_string())
    } else {
        match k.delete_value(TITLE) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        }
    }
}

// ---------------------------------------------------------------- actions

#[cfg(windows)]
fn quote_args(args: &[String]) -> String {
    args.iter().map(|a| if a.is_empty() || a.contains([' ', '\t', '"']) { format!("\"{}\"", a.replace('"', "\\\"")) } else { a.clone() }).collect::<Vec<_>>().join(" ")
}

/// Open a URL. edge:// pages only open inside Edge.
fn open_url(url: &str) -> Result<(), String> {
    let lower = url.to_lowercase();
    if lower.starts_with("edge://") {
        return win::shell_open(if cfg!(windows) { "msedge.exe" } else { "microsoft-edge" }, &quote_args(&[url.into()]), "open");
    }
    if lower.starts_with("https://") || lower.starts_with("http://") || lower.contains("://") && !lower.starts_with("file:") {
        return win::shell_open(url, "", "open");
    }
    Err("Only web links can be opened.".into())
}

fn exe_target(a: &AppDef, exe: &str) -> String {
    // A bare name ("msedge.exe") is resolved by Windows (App Paths); paths are expanded.
    if exe.contains(['\\', '/', '%', '~', '{']) {
        a.installed_exe(exe).display().to_string()
    } else {
        exe.to_string()
    }
}

/// Start each "Start with Command" app that isn't already running, quietly when its
/// manifest says how (background_args). Failures are logged, never shown.
fn start_with_command() {
    let s = registry::settings();
    let procs = win::processes();
    for id in &s.start_with_command {
        if s.hidden.contains(id) {
            continue;
        }
        let Some(a) = registry::find(id) else { continue };
        if !a.process.is_empty() && win::any_running(&procs, &a.process) > 0 {
            continue;
        }
        let Some(exe) = a.launch.as_ref().and_then(|l| l.exe.clone()) else { continue };
        let target = exe_target(&a, &exe);
        if target.contains(['\\', '/']) && !Path::new(&target).is_file() {
            continue; // not installed
        }
        let args = a.background_args.clone().unwrap_or_else(|| a.launch.as_ref().map(|l| l.args.clone()).unwrap_or_default());
        if let Err(e) = win::shell_open(&target, &quote_args(&args), "open") {
            fatal(&format!("Start with Command: {}: {e}", a.name));
        }
    }
}

fn act(id: &str, action: &str) -> Result<String, String> {
    let a = registry::find(id).ok_or("That app isn't in the list any more.")?;
    let st = probe::status(&a, &win::processes());
    let dir = |key: &str| -> Result<PathBuf, String> {
        st.pointer(key).and_then(|v| v.as_str()).map(PathBuf::from).filter(|p| p.exists()).ok_or_else(|| "That folder doesn't exist.".to_string())
    };
    match action {
        "launch" => {
            let l = a.launch.as_ref().ok_or("This app has no launch command.")?;
            if let Some(url) = &l.url {
                open_url(url)?;
            } else if let Some(exe) = &l.exe {
                let target = exe_target(&a, exe);
                if target.contains(['\\', '/']) && !Path::new(&target).is_file() {
                    return Err(format!("{} isn't installed ({target} is missing).", a.name));
                }
                win::shell_open(&target, &quote_args(&l.args), "open")?;
            } else {
                return Err("This app has no launch command.".into());
            }
            Ok(format!("Opening {}…", a.name))
        }
        "folder" => win::reveal(&dir("/install_dir")?).map(|_| String::new()),
        "source" => win::reveal(&dir("/source/path")?).map(|_| String::new()),
        "docs" => win::reveal(&dir("/docs/path")?).map(|_| String::new()),
        "get" => store::get(&a),
        "extension_setup" => {
            if a.kind != "extension" { return Err("This is not a browser extension.".into()) }
            let dir=a.install.extension_path.as_ref().map(|p|a.path(p)).filter(|p|p.join("manifest.json").is_file()).ok_or("Extension files are missing.")?;
            let browser=a.launch.as_ref().and_then(|l|l.exe.as_ref()).ok_or("No browser is configured.")?;
            let page=if browser.contains("brave") { "brave://extensions" } else if browser.contains("edge") { "edge://extensions" } else { "chrome://extensions" };
            win::shell_open(browser,&quote_args(&[page.into()]),"open")?;
            if a.install.extension_id.is_some() {
                return Ok("Horizon is registered by its Linux package. Restart your browser, then open a new tab. If prompted, keep Horizon as your new-tab page.".into());
            }
            win::reveal(&dir)?;
            Ok(format!("In the browser, enable Developer mode, choose Load unpacked, then select {}. Keep Horizon as your new-tab page when prompted.",dir.display()))
        },
        "release_page" => {
            let page = store::latest(&a).map(|r| r.page).filter(|p| p.starts_with("https://github.com/")).ok_or("No release page yet.")?;
            open_url(&page).map(|_| String::new())
        }
        "update" => {
            let file = PathBuf::from(st["update"]["file"].as_str().ok_or("No build found.")?);
            if st["update"]["installer"] == true {
                win::shell_open(&file.display().to_string(), "", "open")?;
                Ok(format!("Started {} — follow Setup to finish.", file.file_name().unwrap_or_default().to_string_lossy()))
            } else {
                win::reveal(&file)?;
                Ok("This build isn't an installer; showing it in Explorer.".into())
            }
        }
        "build" => {
            let src = dir("/source/path")?;
            #[cfg(target_os="linux")]
            { win::terminal(&src, true)?; probe::forget_git_cache(); return Ok(format!("Building {} in a new window…", a.name)); }
            #[cfg(windows)]
            {
            let script = src.join("build.ps1");
            if !script.is_file() {
                return Err("No build.ps1 in the source folder.".into());
            }
            // A visible window so the build's output and errors can be read.
            let shell = if win::run_quiet("where.exe", &["pwsh.exe"]).is_some() { "pwsh.exe" } else { "powershell.exe" };
            win::shell_open(shell, &format!("-NoExit -NoProfile -ExecutionPolicy Bypass -File \"{}\"", script.display()), "open")?;
            probe::forget_git_cache();
            Ok(format!("Building {} in a new window…", a.name))
            }
        }
        "terminal" => {
            let src = dir("/source/path")?;
            #[cfg(target_os="linux")]
            { win::terminal(&src, false)?; return Ok(String::new()); }
            #[cfg(windows)]
            {
            if win::shell_open("wt.exe", &format!("-d \"{}\"", src.display()), "open").is_err() {
                win::shell_open("powershell.exe", &format!("-NoExit -Command Set-Location -LiteralPath '{}'", src.display().to_string().replace('\'', "''")), "open")?;
            }
            Ok(String::new())
            }
        }
        _ if action.starts_with("link:") => {
            let i: usize = action[5..].parse().map_err(|_| "bad link")?;
            let l = a.links.get(i).ok_or("No such link.")?;
            if a.kind=="extension" && matches!(l.url.as_str(),"brave://extensions"|"edge://extensions"|"chrome://extensions") {
                let browser=a.launch.as_ref().and_then(|l|l.exe.as_ref()).ok_or("No browser is configured.")?;
                return win::shell_open(browser,&quote_args(&[l.url.clone()]),"open").map(|_|String::new());
            }
            open_url(&l.url).map(|_| String::new())
        }
        _ if action.starts_with("tray:") => {
            let i: usize = action[5..].parse().map_err(|_| "bad tray item")?;
            let t = a.tray.get(i).ok_or("No such tray item.")?;
            if let Some(url) = &t.url {
                return open_url(url).map(|_| String::new());
            }
            // The app's own exe with these arguments; a single-instance app hands them to
            // its running copy.
            let exe = a.launch.as_ref().and_then(|l| l.exe.as_ref()).ok_or("This app has no program to send the command to.")?;
            let target = exe_target(&a, exe);
            if target.contains(['\\', '/']) && !Path::new(&target).is_file() {
                return Err(format!("{} isn't installed ({target} is missing).", a.name));
            }
            win::shell_open(&target, &quote_args(&t.args), "open").map(|_| String::new())
        }
        _ => Err(format!("Unknown action {action}")),
    }
}

/// Guess a manifest from a folder (Add app → "Fill in from a folder").
fn suggest(folder: &str) -> Result<AppDef, String> {
    let dir = registry::expand(folder, None);
    if !dir.is_dir() {
        return Err("That folder doesn't exist.".into());
    }
    let base = dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let id: String = base.to_lowercase().trim_start_matches("axentra-").chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let title: String = id.split('-').filter(|s| !s.is_empty()).map(|w| {
        let mut c = w.chars();
        c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
    }).collect::<Vec<_>>().join(" ");
    let mut a = AppDef { id: id.clone(), name: format!("Axentra {title}"), kind: "desktop".into(), order: 100, accent: "#7c8cff".into(), ..Default::default() };
    let rel = |p: &Path| p.strip_prefix(&dir).ok().map(|r| r.display().to_string().replace('\\', "/"));
    // Version file.
    let mut version_file = None;
    for f in ["Cargo.toml", "app/Cargo.toml", "package.json", "manifest.json", "pyproject.toml"] {
        if probe::source_version(&dir.join(f)).is_some() {
            version_file = Some(f.to_string());
            break;
        }
    }
    if version_file.is_none() {
        if let Some(cs) = find_file(&dir, |n| n.ends_with(".csproj"), 3) {
            version_file = rel(&cs);
        }
    }
    if dir.join("manifest.json").is_file() && version_file.as_deref() == Some("manifest.json") {
        a.kind = "extension".into();
        a.install.extension_path = Some(dir.display().to_string());
        a.launch = Some(registry::Launch { exe: Some("msedge.exe".into()), args: vec!["--new-window".into()], url: None });
    }
    a.source = Some(registry::Source { path: dir.display().to_string(), version_file });
    // Icon.
    if let Some(ic) = find_file(&dir, |n| n.ends_with("-512.png") || n.ends_with(".ico") || n == "icon.svg", 3) {
        a.icon = rel(&ic).map(|r| format!("{{source}}/{r}"));
    }
    // Installer builds in dist/.
    if let Ok(rd) = std::fs::read_dir(dir.join("dist")) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if let Some(i) = n.find(|c: char| c.is_ascii_digit()) {
                let end = n[i..].find(|c: char| !(c.is_ascii_digit() || c == '.')).map_or(n.len(), |j| i + j);
                let (pre, ver, suf) = (&n[..i], n[i..end].trim_end_matches('.'), &n[end..]);
                if !ver.is_empty() && (suf.ends_with(".exe") || suf.ends_with(".msi")) && pre.ends_with('-') {
                    a.dist = Some(registry::Dist { path: "{source}/dist".into(), prefix: pre.into(), suffix: suf.into() });
                    break;
                }
            }
        }
    }
    // An installed copy with the same product name.
    if let Some(e) = win::uninstall_by_name(&format!("{}*", a.name)) {
        a.install.display_name = Some(format!("{}*", a.name));
        if let Some(loc) = e.location {
            if let Some(exe) = find_file(Path::new(&loc), |n| n.ends_with(".exe") && !n.starts_with("unins"), 1) {
                a.install.exe = Some(exe.display().to_string());
                a.launch = Some(registry::Launch { exe: Some(exe.display().to_string()), ..Default::default() });
                a.process = vec![exe.file_name().unwrap().to_string_lossy().to_string()];
            }
        }
    }
    Ok(a)
}

fn find_file(dir: &Path, pred: impl Fn(&str) -> bool + Copy, depth: usize) -> Option<PathBuf> {
    let mut subdirs = Vec::new();
    for e in std::fs::read_dir(dir).ok()?.flatten() {
        let p = e.path();
        let n = e.file_name().to_string_lossy().to_lowercase();
        if p.is_file() && pred(&n) {
            return Some(p);
        }
        if p.is_dir() && !matches!(n.as_str(), "target" | "node_modules" | ".git" | "bin" | "obj" | ".venv" | "dist" | "publish") {
            subdirs.push(p);
        }
    }
    if depth > 1 {
        subdirs.sort();
        for d in subdirs {
            if let Some(f) = find_file(&d, pred, depth - 1) {
                return Some(f);
            }
        }
    }
    None
}

// ---------------------------------------------------------------- routing

type Resp = Response<Cow<'static, [u8]>>;

fn respond(status: StatusCode, mime: &str, body: Vec<u8>) -> Resp {
    Response::builder().status(status).header(CONTENT_TYPE, mime).header("Cache-Control", "no-store").body(Cow::Owned(body)).unwrap()
}

fn ok_json(v: Value) -> Resp {
    respond(StatusCode::OK, "application/json", serde_json::to_vec(&v).unwrap())
}

fn result(r: Result<Value, String>) -> Resp {
    match r {
        Ok(v) => ok_json(v),
        Err(e) => respond(StatusCode::BAD_REQUEST, "application/json", serde_json::to_vec(&json!({ "error": e })).unwrap()),
    }
}

fn handle_webview(req: Request<Vec<u8>>) -> Resp {
    #[cfg(target_os = "linux")]
    if req.uri().path() == "/api/icon-pack" {
        if req.method() != "POST" || req.uri().scheme_str() != Some("axc") || req.uri().host() != Some("localhost") {
            return respond(StatusCode::FORBIDDEN, "text/plain", Vec::new());
        }
        let body = body_json(&req);
        let pack = body["pack"].as_str().and_then(icon_packs::Pack::parse);
        return result(pack.ok_or_else(|| "Choose an available icon pack.".to_owned())
            .and_then(icon_packs::switch).map(|pack| json!({ "pack": pack.id() })));
    }
    handle(req)
}

fn state() -> Value {
    #[cfg(target_os = "linux")]
    let icon_pack = icon_packs::installed_pack().map(icon_packs::Pack::id);
    #[cfg(not(target_os = "linux"))]
    let icon_pack: Option<&str> = None;
    let apps = registry::load();
    let status = probe::status_all(&apps);
    let s = registry::settings();
    json!({
        "version": VERSION,
        "icon_pack": icon_pack,
        "apps": apps,
        "status": status,
        "settings": {
            "close_to_tray": s.close_to_tray,
            "group_tray": s.group_tray,
            "prereleases": s.prereleases,
            "start_with_command": s.start_with_command,
            "scan_roots": s.scan_roots,
            "hidden": s.hidden,
            "start_with_windows": start_with_windows(),
        },
        "user_apps_dir": registry::user_apps_dir().display().to_string(),
        "updates": UPDATES.lock().unwrap().iter().map(|(id, name, v)| json!({ "id": id, "name": name, "version": v })).collect::<Vec<_>>(),
        "manifest_name": registry::MANIFEST_NAME,
    })
}

/// Suite apps get their Ghost-style icon from the shared set (drawn once, then cached);
/// other apps use the icon their manifest names.
fn suite_icon(id: &str) -> Option<Vec<u8>> {
    static CACHE: OnceLock<Mutex<HashMap<String, Vec<u8>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(p) = cache.lock().unwrap().get(id) {
        return Some(p.clone());
    }
    let p = png(&logo::suite_rgba(id, 256)?, 256);
    cache.lock().unwrap().insert(id.to_string(), p.clone());
    Some(p)
}

/// Artwork for apps that aren't installed yet (an installed app's own icon wins).
fn catalog_icon(id: &str) -> Option<(&'static str, &'static [u8])> {
    Some(match id {
        "space" => ("image/png", &include_bytes!("../assets/apps/space.png")[..]),
        "notepad" => ("image/png", &include_bytes!("../assets/apps/notepad.png")[..]),
        "terminal" => ("image/png", &include_bytes!("../assets/apps/terminal.png")[..]),
        "word" => ("image/png", &include_bytes!("../assets/apps/word.png")[..]),
        "excel" => ("image/png", &include_bytes!("../assets/apps/excel.png")[..]),
        "pdf" => ("image/png", &include_bytes!("../assets/apps/pdf.png")[..]),
        "zip" => ("image/png", &include_bytes!("../assets/apps/zip.png")[..]),
        "lab-manager" => ("image/svg+xml", &include_bytes!("../assets/apps/lab-manager.svg")[..]),
        _ => return None,
    })
}

fn icon(id: &str) -> Resp {
    #[cfg(target_os = "linux")]
    if let Some((mime, bytes)) = icon_packs::icon(id) {
        return Response::builder().status(StatusCode::OK).header(CONTENT_TYPE, mime)
            .header("Cache-Control", "no-store").body(Cow::Owned(bytes)).unwrap();
    }
    // An installed catalog or explicit manifest carries the application's own
    // packaged artwork. Fall back to the embedded suite icons when unavailable.
    if let Some(file) = registry::find(id).and_then(|a| a.icon.as_ref().map(|i| a.path(i))) {
        let mime = match file.extension().and_then(|s| s.to_str()) {
            Some("png") => Some("image/png"),
            Some("svg") => Some("image/svg+xml"),
            Some("ico") => Some("image/x-icon"),
            _ => None,
        };
        if let Some(mime) = mime {
            if let Ok(bytes) = std::fs::read(&file) {
                if bytes.len() <= 8 << 20 {
                    return Response::builder().status(StatusCode::OK).header(CONTENT_TYPE, mime)
                        .header("Cache-Control", "no-store").body(Cow::Owned(bytes)).unwrap();
                }
            }
        }
    }
    if let Some((mime, bytes)) = catalog_icon(id) {
        return Response::builder().status(StatusCode::OK).header(CONTENT_TYPE, mime).header("Cache-Control", "no-store").body(Cow::Borrowed(bytes)).unwrap();
    }
    if id == "usb" {
        return Response::builder().status(StatusCode::OK).header(CONTENT_TYPE, "image/svg+xml").header("Cache-Control", "no-store").body(Cow::Borrowed(&include_bytes!("../assets/usb-outline.svg")[..])).unwrap();
    }
    if id == "horizon" {
        return Response::builder().status(StatusCode::OK).header(CONTENT_TYPE, "image/svg+xml").header("Cache-Control", "no-store").body(Cow::Borrowed(&include_bytes!("../assets/horizon-outline.svg")[..])).unwrap();
    }
    if id == "crystalwire" {
        return Response::builder().status(StatusCode::OK).header(CONTENT_TYPE, "image/svg+xml").header("Cache-Control", "no-store").body(Cow::Borrowed(&include_bytes!("../assets/crystalwire-outline.svg")[..])).unwrap();
    }

    if id == "zip" {
        return respond(StatusCode::OK, "image/x-icon", include_bytes!("../assets/archive.ico").to_vec());
    }
    if let Some(p) = suite_icon(id) {
        return Response::builder().status(StatusCode::OK).header(CONTENT_TYPE, "image/png").header("Cache-Control", "no-store").body(Cow::Owned(p)).unwrap();
    }
    let file = registry::find(id).and_then(|a| a.icon.as_ref().map(|i| a.path(i)));
    let Some(file) = file.filter(|f| f.is_file()) else { return respond(StatusCode::NOT_FOUND, "text/plain", Vec::new()) };
    let ext = file.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let mime = match ext.as_str() {
        "png" => "image/png",
        "svg" => "image/svg+xml",
        "ico" => "image/x-icon",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        _ => return respond(StatusCode::NOT_FOUND, "text/plain", Vec::new()),
    };
    match std::fs::read(&file) {
        Ok(b) if b.len() <= 8 << 20 => Response::builder().status(StatusCode::OK).header(CONTENT_TYPE, mime).header("Cache-Control", "no-store").body(Cow::Owned(b)).unwrap(),
        _ => respond(StatusCode::NOT_FOUND, "text/plain", Vec::new()),
    }
}

fn body_json(req: &Request<Vec<u8>>) -> Value {
    serde_json::from_slice(req.body()).unwrap_or(Value::Null)
}

fn handle(req: Request<Vec<u8>>) -> Resp {
    let path = req.uri().path().to_string();
    let post = req.method() == "POST";
    match (post, path.as_str()) {
        (false, "/") | (false, "/index.html") => respond(StatusCode::OK, "text/html; charset=utf-8", if cfg!(windows) { INDEX.as_bytes().to_vec() } else { INDEX.replace("Start with Windows", "Start at sign-in").into_bytes() }),
        (false, "/app.js") => respond(StatusCode::OK, "text/javascript; charset=utf-8", if cfg!(windows) { JS.as_bytes().to_vec() } else { JS.replace("Build (build.ps1)", "Build (Cargo)").into_bytes() }),
        (false, "/app.css") => respond(StatusCode::OK, "text/css; charset=utf-8", CSS.as_bytes().to_vec()),
        (false, "/logo.png") => respond(StatusCode::OK, "image/png", png(&logo::logo_rgba(128), 128)),
        (false, "/api/state") => ok_json(state()),
        (false, "/api/changelog") => respond(StatusCode::OK, "text/plain; charset=utf-8", CHANGELOG.as_bytes().to_vec()),
        (false, p) if p.starts_with("/api/icon/") => icon(&p["/api/icon/".len()..]),
        (true, "/api/action") => {
            let b = body_json(&req);
            let r = act(b["id"].as_str().unwrap_or(""), b["action"].as_str().unwrap_or(""));
            result(r.map(|m| json!({ "ok": true, "message": m })))
        }
        (true, "/api/app/save") => {
            let r = serde_json::from_value::<AppDef>(body_json(&req)["app"].clone()).map_err(|e| format!("That manifest isn't valid: {e}")).and_then(registry::save_user);
            send(UserEvent::AppsChanged);
            result(r.map(|a| json!({ "ok": true, "app": a })))
        }
        (true, "/api/app/delete") => {
            let r = registry::delete_user(body_json(&req)["id"].as_str().unwrap_or(""));
            send(UserEvent::AppsChanged);
            result(r.map(|_| json!({ "ok": true })))
        }
        (true, "/api/app/hide") => {
            let b = body_json(&req);
            let id = b["id"].as_str().unwrap_or("").to_string();
            let mut s = registry::settings();
            s.hidden.retain(|h| h != &id);
            if b["hidden"] == true {
                s.hidden.push(id);
            }
            let r = registry::set_settings(s);
            send(UserEvent::AppsChanged);
            result(r.map(|_| json!({ "ok": true })))
        }
        (true, "/api/app/autostart") => {
            let b = body_json(&req);
            let id = b["id"].as_str().unwrap_or("").to_string();
            let mut s = registry::settings();
            s.start_with_command.retain(|h| h != &id);
            if b["on"] == true && registry::valid_id(&id) {
                s.start_with_command.push(id);
            }
            result(registry::set_settings(s).map(|_| json!({ "ok": true })))
        }
        (true, "/api/app/suggest") => result(suggest(body_json(&req)["folder"].as_str().unwrap_or("")).map(|a| json!({ "app": a }))),
        (true, "/api/app/builtin") => {
            let id = body_json(&req)["id"].as_str().unwrap_or("").to_string();
            result(registry::builtin(&id).map(|a| json!({ "app": a })).ok_or_else(|| "Not a built-in app.".to_string()))
        }
        (true, "/api/settings") => {
            let b = body_json(&req);
            let mut s = registry::settings();
            if let Some(v) = b["close_to_tray"].as_bool() {
                s.close_to_tray = v;
            }
            if let Some(v) = b["group_tray"].as_bool() {
                s.group_tray = v;
            }
            if let Some(v) = b["prereleases"].as_bool() {
                if v != s.prereleases {
                    store::forget();
                }
                s.prereleases = v;
            }
            if let Some(ids) = b["start_with_command"].as_array() {
                let mut v: Vec<String> = ids.iter().filter_map(|x| x.as_str()).filter(|x| registry::valid_id(x)).map(str::to_string).collect();
                v.dedup();
                s.start_with_command = v;
            }
            if let Some(roots) = b["scan_roots"].as_array() {
                s.scan_roots = roots.iter().filter_map(|r| r.as_str()).map(|r| r.trim().to_string()).filter(|r| !r.is_empty()).collect();
            }
            let mut r = registry::set_settings(s);
            if let (Ok(()), Some(on)) = (&r, b["start_with_windows"].as_bool()) {
                if on != start_with_windows() {
                    r = set_start_with_windows(on);
                }
            }
            send(UserEvent::AppsChanged);
            result(r.map(|_| json!({ "ok": true })))
        }
        (true, "/api/install") => {
            let b = body_json(&req);
            let ids: Vec<String> = b["ids"].as_array().map(|v| v.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
            let apps: Vec<AppDef> = registry::load().into_iter().filter(|a| ids.contains(&a.id)).collect();
            result(store::get_many(apps).map(|m| json!({ "ok": true, "message": m })))
        }
        (true, "/api/refresh") => {
            probe::forget_git_cache();
            store::forget();
            ok_json(state())
        }
        _ => respond(StatusCode::NOT_FOUND, "text/plain", b"not found".to_vec()),
    }
}

/// An n x n RGBA image as a PNG (uncompressed deflate blocks; no extra crates).
fn png(rgba: &[u8], n: usize) -> Vec<u8> {
    fn crc(data: &[u8]) -> u32 {
        let mut c = 0xffff_ffffu32;
        for &b in data {
            c ^= b as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xedb8_8320 ^ (c >> 1) } else { c >> 1 };
            }
        }
        !c
    }
    fn chunk(out: &mut Vec<u8>, kind: &[u8], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let mut c = kind.to_vec();
        c.extend_from_slice(data);
        out.extend_from_slice(&c);
        out.extend_from_slice(&crc(&c).to_be_bytes());
    }
    let mut raw = Vec::with_capacity(n * (n * 4 + 1));
    for y in 0..n {
        raw.push(0);
        raw.extend_from_slice(&rgba[y * n * 4..(y + 1) * n * 4]);
    }
    let mut z = vec![0x78, 0x01];
    for (i, block) in raw.chunks(65535).enumerate() {
        let last = (i + 1) * 65535 >= raw.len();
        z.push(last as u8);
        z.extend_from_slice(&(block.len() as u16).to_le_bytes());
        z.extend_from_slice(&(!(block.len() as u16)).to_le_bytes());
        z.extend_from_slice(block);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for &x in &raw {
        a = (a + x as u32) % 65521;
        b = (b + a) % 65521;
    }
    z.extend_from_slice(&((b << 16) | a).to_be_bytes());
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&(n as u32).to_be_bytes());
    ihdr.extend_from_slice(&(n as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    chunk(&mut out, b"IDAT", &z);
    chunk(&mut out, b"IEND", &[]);
    out
}

/// Developer mode: the same page and API over plain HTTP on 127.0.0.1.
fn dev_server(port: u16) {
    use std::io::{BufRead, BufReader, Read, Write};
    // Same background update check as the tray (no tray here, so nothing else to rebuild).
    spawn_tray_watcher();
    let listener = std::net::TcpListener::bind(("127.0.0.1", port)).expect("bind dev server");
    for stream in listener.incoming().flatten() {
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut line = String::new();
            if reader.read_line(&mut line).is_err() {
                return;
            }
            let mut parts = line.split_whitespace();
            let (method, target) = (parts.next().unwrap_or("GET").to_string(), parts.next().unwrap_or("/").to_string());
            let mut len = 0usize;
            loop {
                let mut h = String::new();
                if reader.read_line(&mut h).is_err() || h == "\r\n" || h.is_empty() {
                    break;
                }
                if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap_or(0);
                }
            }
            let mut body = vec![0u8; len.min(1 << 20)];
            let _ = reader.read_exact(&mut body);
            let req = Request::builder().method(method.as_str()).uri(format!("{ORIGIN}{target}")).body(body).unwrap();
            let resp = handle(req);
            let mut out = stream;
            let ct = resp.headers().get(CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("text/plain").to_string();
            let body = resp.body();
            let _ = write!(out, "HTTP/1.1 {}\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n", resp.status(), body.len());
            let _ = out.write_all(body);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes the tray icon (plain, amber, red) to %TEMP%\axc-tray-*.png for a visual check:
    /// cargo test --release -- --ignored render_tray_icons
    #[test]
    #[ignore]
    fn render_tray_icons() {
        for (name, d, r, u) in [("plain", 0, 0, 0), ("update", 0, 0, 1), ("review", 0, 3, 1), ("danger", 2, 3, 1)] {
            let p = std::env::temp_dir().join(format!("axc-tray-{name}.png"));
            std::fs::write(&p, png(&tray_icon_rgba(d, r, u), 32)).unwrap();
        }
    }

    #[test]
    fn png_is_well_formed() {
        let p = png(&logo::logo_rgba(16), 16);
        assert_eq!(&p[..8], b"\x89PNG\r\n\x1a\n");
        assert!(p.len() > 16 * 16 * 4);
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn icon_pack_changes_require_native_local_requests_and_known_packs() {
        fn request(uri: &str, method: &str, body: &[u8]) -> Request<Vec<u8>> {
            Request::builder().uri(uri).method(method).body(body.to_vec()).unwrap()
        }
        let path = format!("{ORIGIN}/api/icon-pack");
        // The loopback developer server shares handle(), never handle_webview().
        assert_eq!(handle(request(&path, "POST", br#"{"pack":"original"}"#)).status(), StatusCode::NOT_FOUND);
        assert_eq!(handle_webview(request("axc://remote/api/icon-pack", "POST", br#"{"pack":"original"}"#)).status(), StatusCode::FORBIDDEN);
        assert_eq!(handle_webview(request(&path, "GET", b"")).status(), StatusCode::FORBIDDEN);
        assert_eq!(handle_webview(request(&path, "POST", br#"{"pack":"--help"}"#)).status(), StatusCode::BAD_REQUEST);
    }

    #[test]
    fn suite_apps_have_icons() {
        for id in ["vault", "crystalwire", "horizon", "pdf", "spaces", "ghost", "command"] {
            assert!(suite_icon(id).is_some_and(|p| p.starts_with(b"\x89PNG")), "{id}");
        }
        assert!(suite_icon("not-a-suite-app").is_none());
    }

    #[test]
    fn icon_routes_serve_current_artwork_without_browser_caching() {
        for (id, expected) in [
            ("horizon", &include_bytes!("../assets/horizon-outline.svg")[..]),
            ("crystalwire", &include_bytes!("../assets/crystalwire-outline.svg")[..]),
            ("usb", &include_bytes!("../assets/usb-outline.svg")[..]),
        ] {
            let response = handle(Request::builder()
                .uri(format!("{ORIGIN}/api/icon/{id}?v=new-session"))
                .body(Vec::new()).unwrap());
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(response.headers()["Cache-Control"], "no-store");
            let packaged = registry::find(id).and_then(|a| a.icon.as_ref().map(|i| a.path(i)))
                .and_then(|p| std::fs::read(p).ok());
            let expected = packaged.as_deref().unwrap_or(expected);
            #[cfg(target_os = "linux")]
            let selected = icon_packs::icon(id).map(|(_, bytes)| bytes);
            #[cfg(target_os = "linux")]
            let expected = selected.as_deref().unwrap_or(expected);
            assert!(response.body().as_ref() == expected, "Wrong artwork for {id}");
        }
        for id in ["command", "zip"] {
            assert_eq!(icon(id).headers()["Cache-Control"], "no-store");
        }
    }

    #[cfg(windows)]
    #[test]
    fn args_are_quoted() {
        assert_eq!(quote_args(&["--new-window".into(), "a b".into()]), "--new-window \"a b\"");
    }

    #[test]
    fn only_web_links_open() {
        assert!(open_url("C:\\Windows\\System32\\calc.exe").is_err());
        assert!(open_url("file:///C:/x").is_err());
    }
}

#[cfg(target_os="linux")]
fn quote_args(args: &[String]) -> String { shell_words::join(args) }
#[cfg(target_os="linux")]
fn single_instance(background: bool) -> bool {
    match win::lock_instance() { Ok(true)=>true, Ok(false)=>{ if !background { let _=win::signal_show(); } false }, Err(e)=>{fatal(&e);false} }
}
#[cfg(target_os="linux")]
fn start_with_windows() -> bool { win::autostart_path().is_file() }
#[cfg(target_os="linux")]
fn set_start_with_windows(on: bool) -> Result<(), String> { win::autostart(on) }
