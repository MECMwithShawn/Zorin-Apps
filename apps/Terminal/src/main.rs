//! AxentraTerminal: tabs, panes and profiles for Linux shells and PowerShell, with
//! Windows Terminal's appearance options (opacity, acrylic, Mica, focus mode).
//!
//! The page (ui/) runs xterm.js and owns tabs, panes and settings; Rust owns the ptys, the
//! settings file, the clipboard and the window. Every launch is its own window.
//!
//!   AxentraTerminal [-p PROFILE] [-d DIR] [--title T] [--focus|--maximized|--fullscreen] [-e|-x|-- CMD...]
//!   AxentraTerminal --serve PORT     developer mode: page + API on http://127.0.0.1:PORT
#![cfg_attr(windows, windows_subsystem = "windows")]

mod logo;
mod pty;
mod system;
mod window_chrome;

use std::borrow::Cow;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use serde_json::{json, Value as J};
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::window::{Fullscreen, Icon, WindowBuilder};
use wry::http::{header::CONTENT_TYPE, Request, Response, StatusCode};
use wry::{DragDropEvent, RequestAsyncResponder, WebViewBuilder};

macro_rules! page_files {
    ($($name:literal => $mime:literal),* $(,)?) => {
        const PAGE: &[(&str, &str, &str)] = &[$(($name, $mime, include_str!(concat!(env!("OUT_DIR"), "/", $name)))),*];
    };
}
page_files! {
    "index.html" => "text/html; charset=utf-8",
    "app.css" => "text/css; charset=utf-8",
    "app.js" => "text/javascript; charset=utf-8",
    "settings.js" => "text/javascript; charset=utf-8",
    "schemes.js" => "text/javascript; charset=utf-8",
    "vendor/xterm.css" => "text/css; charset=utf-8",
    "vendor/xterm.js" => "text/javascript; charset=utf-8",
    "vendor/addon-fit.js" => "text/javascript; charset=utf-8",
    "vendor/addon-search.js" => "text/javascript; charset=utf-8",
    "vendor/addon-web-links.js" => "text/javascript; charset=utf-8",
    "vendor/addon-unicode11.js" => "text/javascript; charset=utf-8",
    "vendor/addon-webgl.js" => "text/javascript; charset=utf-8",
}

#[cfg(windows)]
const ORIGIN: &str = "http://axt.localhost";
#[cfg(not(windows))]
const ORIGIN: &str = "axt://localhost";
const TITLE: &str = "Axentra Terminal";

enum UserEvent {
    Window(window_chrome::Action),
    ClipGet(RequestAsyncResponder),
    ClipSet(String),
    PickFile(String, RequestAsyncResponder),
    Title(String),
    /// Files dropped on the window, as a JSON list of paths.
    Drop(String),
    Attention,
}

static PROXY: OnceLock<Mutex<EventLoopProxy<UserEvent>>> = OnceLock::new();
static STARTUP: OnceLock<J> = OnceLock::new();
/// Set by the page while closing the window needs its say (several tabs, a running command).
static GUARD: AtomicBool = AtomicBool::new(false);
/// Stands in for the system clipboard in --serve mode.
static DEV_CLIP: Mutex<String> = Mutex::new(String::new());

fn send(ev: UserEvent) {
    if let Some(p) = PROXY.get() {
        let _ = p.lock().unwrap().send_event(ev);
    }
}

fn respond(status: StatusCode, mime: &str, body: Cow<'static, [u8]>) -> Response<Cow<'static, [u8]>> {
    Response::builder().status(status).header(CONTENT_TYPE, mime).header("Cache-Control", "no-store").body(body).unwrap()
}

fn json_response(v: &J) -> Response<Cow<'static, [u8]>> {
    respond(StatusCode::OK, "application/json", Cow::Owned(serde_json::to_vec(v).unwrap_or_default()))
}

fn query_id(req: &Request<Vec<u8>>) -> u64 {
    req.uri().query().and_then(|q| q.split('&').find_map(|kv| kv.strip_prefix("id="))).and_then(|v| v.parse().ok()).unwrap_or(0)
}

fn image_mime(path: &std::path::Path) -> Option<&'static str> {
    match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => Some("image/png"),
        "jpg" | "jpeg" => Some("image/jpeg"),
        "webp" => Some("image/webp"),
        "gif" => Some("image/gif"),
        "svg" => Some("image/svg+xml"),
        "bmp" => Some("image/bmp"),
        _ => None,
    }
}

fn serve_image(path: Option<std::path::PathBuf>) -> Response<Cow<'static, [u8]>> {
    let found = path.and_then(|p| Some((image_mime(&p)?, std::fs::read(&p).ok()?)));
    match found {
        Some((mime, body)) => {
            Response::builder().status(StatusCode::OK).header(CONTENT_TYPE, mime).header("Cache-Control", "max-age=60").body(Cow::Owned(body)).unwrap()
        }
        None => respond(StatusCode::NOT_FOUND, "text/plain", Cow::Borrowed(b"Not found")),
    }
}

fn percent_decode_query(q: &str) -> String {
    let b = q.as_bytes();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => {
                if let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
                    out.push(v);
                    i += 3;
                    continue;
                }
                out.push(b'%');
            }
            b'+' => out.push(b' '),
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn spawn_window(args: &[String]) -> bool {
    let exe = std::env::current_exe().unwrap_or_else(|_| "AxentraTerminal".into());
    let mut cmd = std::process::Command::new(exe);
    cmd.args(args).stdin(std::process::Stdio::null());
    cmd.spawn().is_ok()
}

fn api(body: &J) -> J {
    let num = |k: &str| body[k].as_u64().unwrap_or(0);
    match body["cmd"].as_str().unwrap_or("") {
        "init" => {
            let (settings, error) = system::read_settings();
            json!({
                "settings": settings,
                "settingsError": error,
                "settingsPath": system::settings_path(),
                "mtime": system::settings_mtime().to_string(),
                "detected": system::detected_profiles(),
                "fonts": system::mono_fonts(),
                "startup": STARTUP.get().cloned().unwrap_or(J::Null),
                "home": std::env::var("HOME").unwrap_or_default(),
                "user": std::env::var("USER").unwrap_or_default(),
                "version": env!("CARGO_PKG_VERSION"),
                "systemDark": system::system_dark(),
                "hasWallpaper": system::wallpaper().is_some(),
                "defaultTerminal": system::default_terminal_status(),
                "blur": system::blur_status(),
                "native": PROXY.get().is_some(),
            })
        }
        "save" => match system::save_settings(&body["settings"]) {
            Ok(()) => json!({ "ok": true, "mtime": system::settings_mtime().to_string() }),
            Err(e) => json!({ "ok": false, "error": e }),
        },
        "reload" => {
            let (settings, error) = system::read_settings();
            json!({ "settings": settings, "settingsError": error, "mtime": system::settings_mtime().to_string() })
        }
        "mtime" => json!({ "mtime": system::settings_mtime().to_string() }),
        "spawn" => {
            let mut argv: Vec<String> = body["argv"].as_array().map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect()).unwrap_or_default();
            if argv.is_empty() {
                argv = system::split_commandline(body["commandline"].as_str().unwrap_or(""));
            }
            if argv.is_empty() {
                argv = vec![std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".into())];
            }
            let env = body["env"].as_object().map(|m| m.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect()).unwrap_or_default();
            let spec = pty::Spawn {
                argv,
                cwd: body["cwd"].as_str().filter(|s| !s.is_empty()).map(system::expand_dir),
                env,
                cols: num("cols").clamp(2, 1000) as u16,
                rows: num("rows").clamp(1, 500) as u16,
            };
            match pty::spawn(spec) {
                Ok((id, pid)) => json!({ "ok": true, "id": id, "pid": pid }),
                Err(e) => json!({ "ok": false, "error": e }),
            }
        }
        "resize" => {
            if let Some(s) = pty::get(num("id")) {
                s.resize(num("cols").clamp(2, 1000) as u16, num("rows").clamp(1, 500) as u16);
            }
            json!({ "ok": true })
        }
        "close" => {
            pty::close(num("id"));
            json!({ "ok": true })
        }
        "info" => pty::info(num("id")),
        "infos" => J::Array(body["ids"].as_array().map(|a| a.iter().map(|i| pty::info(i.as_u64().unwrap_or(0))).collect()).unwrap_or_default()),
        "open" => json!({ "ok": system::open_external(body["target"].as_str().unwrap_or("")) }),
        "openSettingsFile" => {
            let path = system::settings_path();
            if !path.exists() {
                let _ = system::save_settings(&body["settings"]);
            }
            json!({ "ok": system::open_external(&path.display().to_string()) })
        }
        "newWindow" => {
            let args: Vec<String> = body["args"].as_array().map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect()).unwrap_or_default();
            json!({ "ok": spawn_window(&args) })
        }
        "defaultTerminal" => match body["set"].as_bool() {
            Some(on) => system::set_default_terminal(on),
            None => system::default_terminal_status(),
        },
        "blur" => {
            system::set_blur(body["on"].as_bool().unwrap_or(false), num("radius") as u32);
            json!({ "ok": true })
        }
        "blurStatus" => system::blur_status(),
        "enableBlur" => system::enable_blur_extension(),
        "state" => {
            GUARD.store(body["guard"].as_bool().unwrap_or(false), Ordering::SeqCst);
            if let Some(t) = body["title"].as_str() {
                send(UserEvent::Title(t.to_string()));
            }
            json!({ "ok": true })
        }
        "attention" => {
            send(UserEvent::Attention);
            json!({ "ok": true })
        }
        _ => json!({ "ok": false, "error": "unknown command" }),
    }
}

fn handle(req: Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    let path = req.uri().path().to_string();
    // Debug builds can serve the page from disk (AXT_UI_DIR=ui), so page changes need no rebuild.
    if cfg!(debug_assertions) {
        if let Some(dir) = std::env::var_os("AXT_UI_DIR") {
            let name = if path == "/" { "index.html" } else { path.trim_start_matches('/') };
            if let Some((_, mime, _)) = PAGE.iter().find(|(n, _, _)| *n == name) {
                if let Ok(body) = std::fs::read(std::path::Path::new(&dir).join(name)) {
                    return respond(StatusCode::OK, mime, Cow::Owned(body));
                }
            }
        }
    }
    let name = if path == "/" { "index.html" } else { path.trim_start_matches('/') };
    if let Some((_, mime, body)) = PAGE.iter().find(|(n, _, _)| *n == name) {
        return respond(StatusCode::OK, mime, Cow::Borrowed(body.as_bytes()));
    }
    match path.as_str() {
        "/logo.png" => {
            static LOGO: OnceLock<Vec<u8>> = OnceLock::new();
            respond(StatusCode::OK, "image/png", Cow::Borrowed(LOGO.get_or_init(|| logo::png(64)).as_slice()))
        }
        "/api" => {
            let body: J = serde_json::from_slice(req.body()).unwrap_or(J::Null);
            json_response(&api(&body))
        }
        "/pty/read" => match pty::get(query_id(&req)) {
            None => Response::builder().status(StatusCode::OK).header("X-Exit", "-1").body(Cow::Borrowed(&b""[..])).unwrap(),
            Some(s) => {
                let (data, done) = s.poll(Duration::from_secs(20));
                let mut r = Response::builder().status(StatusCode::OK).header(CONTENT_TYPE, "application/octet-stream").header("Cache-Control", "no-store");
                if let Some((code, _)) = done {
                    r = r.header("X-Exit", code.to_string());
                }
                r.body(Cow::Owned(data)).unwrap()
            }
        },
        "/pty/write" => {
            if let Some(s) = pty::get(query_id(&req)) {
                s.write(req.body());
            }
            respond(StatusCode::OK, "text/plain", Cow::Borrowed(b"ok"))
        }
        "/wallpaper" => serve_image(system::wallpaper()),
        "/image" => serve_image(req.uri().query().and_then(|q| q.strip_prefix("path=")).map(|p| std::path::PathBuf::from(percent_decode_query(p)))),
        "/clip/set" => {
            let text = String::from_utf8_lossy(req.body()).into_owned();
            if PROXY.get().is_some() {
                send(UserEvent::ClipSet(text));
            } else {
                *DEV_CLIP.lock().unwrap() = text;
            }
            json_response(&json!({ "ok": true }))
        }
        "/clip/get" => json_response(&json!({ "text": DEV_CLIP.lock().unwrap().clone() })),
        "/dialog/pick" => json_response(&json!({ "path": null })),
        _ => respond(StatusCode::NOT_FOUND, "text/plain", Cow::Borrowed(b"Not found")),
    }
}

/// Requests run off the main thread; pty reads are long polls.
fn spawn_handler(req: Request<Vec<u8>>, responder: RequestAsyncResponder) {
    let _ = std::thread::Builder::new().stack_size(8 << 20).spawn(move || responder.respond(handle(req)));
}

fn window_icon() -> Icon {
    Icon::from_rgba(logo::logo_rgba(64), 64, 64).expect("window icon")
}

/// Command-line options. `-e`, `-x` and `--` take the rest of the line as the command, which
/// covers x-terminal-emulator's and gnome-terminal's conventions.
fn parse_args(args: &[String]) -> (Option<u16>, J) {
    let mut serve = None;
    let (mut profile, mut dir, mut title, mut mode, mut command) = (None, None, None, None::<&str>, Vec::<String>::new());
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let (flag, inline) = match a.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f, Some(v.to_string())),
            _ => (a.as_str(), None),
        };
        let value = |it: &mut std::slice::Iter<String>| inline.clone().or_else(|| it.next().cloned());
        match flag {
            "-e" | "-x" | "--execute" | "--command" | "--" => {
                let rest: Vec<String> = it.by_ref().cloned().collect();
                // `-e "cmd args"` (one word with spaces) is a command line; several words are argv.
                command = if rest.len() == 1 && flag != "--" { system::split_commandline(&rest[0]) } else { rest };
                break;
            }
            "--serve" => serve = value(&mut it).and_then(|p| p.parse().ok()),
            "-p" | "--profile" => profile = value(&mut it),
            "-d" | "--working-directory" | "--startingDirectory" => dir = value(&mut it),
            "-T" | "-t" | "--title" => title = value(&mut it),
            "--focus" | "-f" => mode = Some("focus"),
            "--maximized" | "-M" | "--maximize" => mode = Some("maximized"),
            "--fullscreen" | "-F" => mode = Some("fullscreen"),
            _ => {}
        }
    }
    let dir = dir.map(|d| {
        let p = std::path::Path::new(&system::expand_dir(&d)).to_path_buf();
        let abs = if p.is_absolute() { p } else { std::env::current_dir().unwrap_or_default().join(p) };
        abs.display().to_string()
    });
    // Started from a shell (not from the desktop), open where that shell is unless the
    // profile names a starting directory.
    let inherit = std::env::current_dir().ok().filter(|h| h != std::path::Path::new("/")).map(|h| h.display().to_string());
    (serve, json!({ "profile": profile, "cwd": dir, "inheritCwd": inherit, "title": title, "mode": mode, "command": if command.is_empty() { J::Null } else { json!(command) } }))
}

fn main() {
    let (serve, startup) = parse_args(&std::env::args().skip(1).collect::<Vec<_>>());
    let launch_mode = startup["mode"].as_str().map(String::from);
    let _ = STARTUP.set(startup);
    let data = system::data_dir();
    let _ = std::fs::create_dir_all(&data);

    if let Some(port) = serve {
        dev_server(port);
        return;
    }
    // First run: make this the user's terminal, as asked of the suite's terminal.
    if !system::settings_path().exists() && std::env::var_os("AXENTRA_TERMINAL_HOME").is_none() {
        system::set_default_terminal(true);
    }

    #[cfg(target_os = "linux")]
    {
        gtk::glib::set_prgname(Some("axentra-terminal"));
        gtk::glib::set_application_name(TITLE);
    }
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    #[cfg(target_os = "linux")]
    gtk::gdk::set_program_class("Axentra-terminal");
    let _ = PROXY.set(Mutex::new(event_loop.create_proxy()));

    let (settings, _) = system::read_settings();
    let cols = settings["initialCols"].as_f64().unwrap_or(120.0).clamp(20.0, 400.0);
    let rows = settings["initialRows"].as_f64().unwrap_or(30.0).clamp(5.0, 200.0);
    let mode = launch_mode.or_else(|| settings["launchMode"].as_str().map(String::from)).unwrap_or_default();
    let window = WindowBuilder::new()
        .with_title(TITLE)
        .with_decorations(false)
        .with_transparent(true)
        .with_inner_size(LogicalSize::new((cols * 8.6 + 40.0).round(), (rows * 19.0 + 80.0).round()))
        .with_min_inner_size(LogicalSize::new(360.0, 220.0))
        .with_maximized(mode.contains("maximized") || mode.contains("aximize"))
        .with_window_icon(Some(window_icon()))
        .build(&event_loop)
        .expect("create window");
    if mode.contains("fullscreen") {
        window.set_fullscreen(Some(Fullscreen::Borderless(None)));
    }
    #[cfg(target_os = "linux")]
    {
        use gtk::prelude::*;
        use tao::platform::unix::WindowExtUnix;
        // The page paints its own background at the chosen opacity.
        let gw = window.gtk_window();
        if let Some(visual) = GtkWindowExt::screen(gw).and_then(|s| s.rgba_visual()) {
            gw.set_visual(Some(&visual));
        }
        gw.set_app_paintable(true);
    }

    let web_dir = data.join("WebKit");
    let _ = std::fs::create_dir_all(&web_dir);
    let mut web_context = wry::WebContext::new(Some(web_dir));
    let webview = WebViewBuilder::with_web_context(&mut web_context)
        .with_ipc_handler(|request| {
            if let Some(action) = window_chrome::parse(&request) {
                send(UserEvent::Window(action));
            }
        })
        .with_asynchronous_custom_protocol("axt".into(), |_id, req, responder| match req.uri().path() {
            "/clip/get" => send(UserEvent::ClipGet(responder)),
            "/dialog/pick" => send(UserEvent::PickFile(String::from_utf8_lossy(req.body()).into_owned(), responder)),
            _ => spawn_handler(req, responder),
        })
        .with_drag_drop_handler(|e| {
            // Dropped files are typed into the terminal as quoted paths, as Windows Terminal does.
            if let DragDropEvent::Drop { paths, .. } = e {
                let list = serde_json::to_string(&paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>()).unwrap_or("[]".into());
                send(UserEvent::Drop(list));
            }
            true
        })
        .with_navigation_handler(|url| url == ORIGIN || url.starts_with(&format!("{ORIGIN}/")) || url == "about:blank")
        .with_new_window_req_handler(|url| {
            system::open_external(&url);
            false
        })
        .with_transparent(true)
        .with_url(format!("{ORIGIN}/"))
        .with_devtools(cfg!(debug_assertions));
    #[cfg(target_os = "linux")]
    let webview = {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        webview.build_gtk(window.default_vbox().expect("GTK container"))
    };
    #[cfg(not(target_os = "linux"))]
    let webview = webview.build(&window);
    let webview = match webview {
        Ok(w) => w,
        Err(e) => {
            eprintln!("Axentra Terminal: couldn't start the system webview: {e}");
            return;
        }
    };

    let mut last_state = None;
    let mut on_top = false;
    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } | Event::UserEvent(UserEvent::Window(window_chrome::Action::Close)) => {
                if GUARD.load(Ordering::SeqCst) {
                    let _ = webview.evaluate_script("window.axtRequestClose && window.axtRequestClose()");
                } else {
                    *control_flow = ControlFlow::Exit;
                }
            }
            Event::WindowEvent { event: WindowEvent::Focused(f), .. } => {
                let _ = webview.evaluate_script(&format!("window.axtFocused && window.axtFocused({f})"));
            }
            Event::UserEvent(UserEvent::Window(action)) => {
                use window_chrome::Action;
                match action {
                    Action::State => last_state = None,
                    Action::Minimize => window.set_minimized(true),
                    Action::ToggleMaximize => window.set_maximized(!window.is_maximized()),
                    Action::Fullscreen => {
                        window.set_fullscreen(if window.fullscreen().is_some() { None } else { Some(Fullscreen::Borderless(None)) })
                    }
                    Action::AlwaysOnTop => {
                        on_top = !on_top;
                        window.set_always_on_top(on_top);
                        let _ = webview.evaluate_script(&format!("window.axtOnTop && window.axtOnTop({on_top})"));
                    }
                    Action::Drag => {
                        let _ = window.drag_window();
                    }
                    Action::Resize { edge } if !window.is_maximized() => {
                        let _ = window.drag_resize_window(edge.into());
                    }
                    Action::Quit => *control_flow = ControlFlow::Exit,
                    Action::Resize { .. } | Action::Close => {}
                }
            }
            Event::UserEvent(UserEvent::Title(t)) => window.set_title(&t),
            Event::UserEvent(UserEvent::Drop(list)) => {
                let _ = webview.evaluate_script(&format!("window.axtDrop && window.axtDrop({list})"));
            }
            Event::UserEvent(UserEvent::Attention) => {
                if !window.is_focused() {
                    window.request_user_attention(Some(tao::window::UserAttentionType::Informational));
                }
            }
            #[cfg(target_os = "linux")]
            Event::UserEvent(UserEvent::ClipGet(r)) => native::clip_get(r),
            #[cfg(target_os = "linux")]
            Event::UserEvent(UserEvent::ClipSet(t)) => native::clip_set(&t),
            #[cfg(target_os = "linux")]
            Event::UserEvent(UserEvent::PickFile(body, r)) => native::pick(&window, &body, r),
            #[cfg(not(target_os = "linux"))]
            Event::UserEvent(UserEvent::ClipGet(r) | UserEvent::PickFile(_, r)) => r.respond(json_response(&json!({ "text": "", "path": null }))),
            #[cfg(not(target_os = "linux"))]
            Event::UserEvent(UserEvent::ClipSet(_)) => {}
            Event::LoopDestroyed => pty::close_all(),
            _ => {}
        }
        let state = (window.is_maximized(), window.fullscreen().is_some());
        if last_state != Some(state) {
            let _ = webview.evaluate_script(&format!("window.axtWindowState && window.axtWindowState({{maximized:{},fullscreen:{}}})", state.0, state.1));
            last_state = Some(state);
        }
    });
}

#[cfg(target_os = "linux")]
mod native {
    //! The clipboard and file choosers. Everything here runs on the GTK main thread.
    use std::cell::RefCell;

    use gtk::prelude::*;
    use serde_json::{json, Value as J};
    use tao::platform::unix::WindowExtUnix;
    use wry::RequestAsyncResponder;

    thread_local! {
        static DIALOG: RefCell<Option<gtk::FileChooserNative>> = const { RefCell::new(None) };
    }

    pub fn clip_get(responder: RequestAsyncResponder) {
        let clip = gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD);
        let responder = RefCell::new(Some(responder));
        clip.request_text(move |_, text| {
            if let Some(r) = responder.borrow_mut().take() {
                r.respond(super::json_response(&json!({ "text": text.map(|t| t.to_string()) })));
            }
        });
    }

    pub fn clip_set(text: &str) {
        let clip = gtk::Clipboard::get(&gtk::gdk::SELECTION_CLIPBOARD);
        clip.set_text(text);
        clip.store();
    }

    /// {"kind": "image" | "folder" | "file", "title"}: a background image, a starting
    /// directory or a command for a profile.
    pub fn pick(window: &tao::window::Window, body: &str, responder: RequestAsyncResponder) {
        if DIALOG.with(|d| d.borrow().is_some()) {
            return responder.respond(super::json_response(&json!({ "path": null })));
        }
        let req: J = serde_json::from_str(body).unwrap_or(J::Null);
        let kind = req["kind"].as_str().unwrap_or("file");
        let action = if kind == "folder" { gtk::FileChooserAction::SelectFolder } else { gtk::FileChooserAction::Open };
        let d = gtk::FileChooserNative::new(Some(req["title"].as_str().unwrap_or("Browse")), Some(window.gtk_window()), action, Some("_Select"), Some("_Cancel"));
        if kind == "image" {
            let f = gtk::FileFilter::new();
            f.set_name(Some("Images"));
            for p in ["*.png", "*.jpg", "*.jpeg", "*.webp", "*.gif", "*.svg", "*.bmp"] {
                f.add_pattern(p);
                f.add_pattern(&p.to_uppercase());
            }
            d.add_filter(f);
            if let Some(pics) = gtk::glib::user_special_dir(gtk::glib::UserDirectory::Pictures) {
                let _ = d.set_current_folder(pics);
            }
        }
        let responder = RefCell::new(Some(responder));
        d.connect_response(move |d, resp| {
            let path = (resp == gtk::ResponseType::Accept).then(|| d.filename()).flatten().map(|p| p.display().to_string());
            if let Some(r) = responder.borrow_mut().take() {
                r.respond(super::json_response(&json!({ "path": path })));
            }
            DIALOG.with(|slot| slot.borrow_mut().take());
        });
        d.set_modal(true);
        d.show();
        DIALOG.with(|slot| *slot.borrow_mut() = Some(d));
    }
}

fn dev_server(port: u16) {
    use std::io::{BufRead, BufReader, Read, Write};
    let listener = std::net::TcpListener::bind(("127.0.0.1", port)).expect("bind dev server");
    eprintln!("Axentra Terminal dev server on http://127.0.0.1:{port}/");
    for stream in listener.incoming().flatten() {
        let _ = std::thread::Builder::new().stack_size(8 << 20).spawn(move || {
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
            let mut body = vec![0u8; len.min(64 << 20)];
            let _ = reader.read_exact(&mut body);
            let req = Request::builder().method(method.as_str()).uri(format!("http://127.0.0.1{target}")).body(body).unwrap();
            let resp = handle(req);
            let mut out = stream;
            let mut head = format!("HTTP/1.1 {}\r\nContent-Length: {}\r\nConnection: close\r\nAccess-Control-Expose-Headers: X-Exit\r\n", resp.status().as_u16(), resp.body().len());
            for (k, v) in resp.headers() {
                head.push_str(&format!("{}: {}\r\n", k, v.to_str().unwrap_or("")));
            }
            head.push_str("\r\n");
            let _ = out.write_all(head.as_bytes());
            let _ = out.write_all(resp.body());
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &[&str]) -> J {
        parse_args(&s.iter().map(|s| s.to_string()).collect::<Vec<_>>()).1
    }

    #[test]
    fn terminal_emulator_conventions() {
        assert_eq!(args(&["-e", "htop"])["command"], json!(["htop"]));
        assert_eq!(args(&["-e", "less /etc/hosts"])["command"], json!(["less", "/etc/hosts"]));
        assert_eq!(args(&["-x", "ls", "-la"])["command"], json!(["ls", "-la"]));
        assert_eq!(args(&["--", "sh", "-c", "echo hi"])["command"], json!(["sh", "-c", "echo hi"]));
        assert_eq!(args(&["-p", "PowerShell", "--focus"])["profile"], "PowerShell");
        assert_eq!(args(&["--focus"])["mode"], "focus");
        assert_eq!(args(&["--working-directory=/tmp"])["cwd"], "/tmp");
        assert_eq!(args(&["-T", "Logs"])["title"], "Logs");
    }

    #[test]
    fn page_files_are_listed_once() {
        let mut names: Vec<_> = PAGE.iter().map(|p| p.0).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), PAGE.len());
    }
}
