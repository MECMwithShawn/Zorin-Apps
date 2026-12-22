//! AxentraExcel: spreadsheets for the Axentra suite.
//!
//! The page (ui/) is served over the private `axx` scheme and sends every edit to `/api`
//! as JSON. The workbook, formulas and files live here in Rust; file dialogs and the
//! clipboard run on the GTK main thread.
//!
//!   AxentraExcel [FILE]        open a window, optionally with a workbook
//!   AxentraExcel --serve PORT  developer mode: page + API on http://127.0.0.1:PORT
#![cfg_attr(windows, windows_subsystem = "windows")]

mod api;
mod eval;
mod files;
mod format;
mod formula;
mod logo;
mod model;
mod window_chrome;
mod xlsx;

use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use serde_json::{json, Value as J};
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};
use tao::window::{Icon, WindowBuilder};
use wry::http::{header::CONTENT_TYPE, Request, Response, StatusCode};
use wry::{DragDropEvent, RequestAsyncResponder, WebViewBuilder};

use model::Workbook;

const INDEX: &str = include_str!("../ui/index.html");
const JS: &str = include_str!("../ui/app.js");
const CSS: &str = include_str!("../ui/app.css");
#[cfg(windows)]
const ORIGIN: &str = "http://axx.localhost";
#[cfg(not(windows))]
const ORIGIN: &str = "axx://localhost";
const TITLE: &str = "Axentra Excel";

enum UserEvent {
    Window(window_chrome::Action),
    OpenDialog(RequestAsyncResponder),
    SaveDialog(String, RequestAsyncResponder),
    ClipGet(RequestAsyncResponder),
    ClipSet(String),
    Title(String),
    Dropped(Vec<PathBuf>),
    /// The desktop switched between dark and light ("dark" / "light").
    SystemTheme(&'static str),
}

static PROXY: OnceLock<Mutex<EventLoopProxy<UserEvent>>> = OnceLock::new();
static BOOK: OnceLock<Mutex<Workbook>> = OnceLock::new();
static STARTUP_ERROR: OnceLock<String> = OnceLock::new();
/// Stands in for the system clipboard in --serve mode.
static DEV_CLIP: Mutex<String> = Mutex::new(String::new());

fn send(ev: UserEvent) {
    if let Some(p) = PROXY.get() {
        let _ = p.lock().unwrap().send_event(ev);
    }
}

fn book() -> std::sync::MutexGuard<'static, Workbook> {
    BOOK.get_or_init(|| Mutex::new(Workbook::new())).lock().unwrap_or_else(|e| e.into_inner())
}

fn window_title(b: &Workbook) -> String {
    format!("{}{} - {TITLE}", if b.dirty { "• " } else { "" }, b.title())
}

fn respond(status: StatusCode, mime: &str, body: Cow<'static, [u8]>) -> Response<Cow<'static, [u8]>> {
    Response::builder().status(status).header(CONTENT_TYPE, mime).header("Cache-Control", "no-store").body(body).unwrap()
}

fn json_response(v: &J) -> Response<Cow<'static, [u8]>> {
    respond(StatusCode::OK, "application/json", Cow::Owned(serde_json::to_vec(v).unwrap_or_default()))
}

fn handle(req: Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    match req.uri().path() {
        "/" | "/index.html" => respond(StatusCode::OK, "text/html; charset=utf-8", Cow::Borrowed(INDEX.as_bytes())),
        "/app.js" => respond(StatusCode::OK, "text/javascript; charset=utf-8", Cow::Borrowed(JS.as_bytes())),
        "/app.css" => respond(StatusCode::OK, "text/css; charset=utf-8", Cow::Borrowed(CSS.as_bytes())),
        "/logo.png" => {
            static LOGO: OnceLock<Vec<u8>> = OnceLock::new();
            respond(StatusCode::OK, "image/png", Cow::Borrowed(LOGO.get_or_init(|| logo::png(64)).as_slice()))
        }
        "/api" => {
            let body: J = serde_json::from_slice(req.body()).unwrap_or(J::Null);
            let mut b = book();
            let before = window_title(&b);
            let reply = api::handle(&mut b, &body);
            let after = window_title(&b);
            if after != before {
                send(UserEvent::Title(after));
            }
            json_response(&reply)
        }
        "/spawn" => {
            // Another window for another workbook (Ctrl+N, or opening while this one is in use).
            let body: J = serde_json::from_slice(req.body()).unwrap_or(J::Null);
            let mut cmd = std::process::Command::new(std::env::current_exe().unwrap_or_else(|_| PathBuf::from("AxentraExcel")));
            if let Some(p) = body["path"].as_str() {
                cmd.arg("--").arg(p);
            }
            let ok = cmd.stdin(std::process::Stdio::null()).spawn().map(|mut child| std::thread::spawn(move || child.wait())).is_ok();
            json_response(&json!({ "ok": ok }))
        }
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
        "/dialog/open" | "/dialog/save" => json_response(&json!({ "path": null })),
        _ => respond(StatusCode::NOT_FOUND, "text/plain", Cow::Borrowed(b"Not found")),
    }
}

/// API calls get a large stack: long chains of formulas recurse deeply.
fn spawn_handler(req: Request<Vec<u8>>, responder: RequestAsyncResponder) {
    let _ = std::thread::Builder::new().stack_size(512 << 20).spawn(move || responder.respond(handle(req)));
}

/// Opens a file named on the command line with the same large stack API calls get
/// (the main thread's is small), and turns a crash while reading it into an error.
fn open_book(path: &std::path::Path) -> Result<Workbook, String> {
    let path = path.to_path_buf();
    std::thread::Builder::new()
        .stack_size(512 << 20)
        .spawn(move || files::open(&path))
        .map_err(|e| e.to_string())?
        .join()
        .unwrap_or_else(|_| Err("the file couldn't be read".into()))
}

fn window_icon() -> Icon {
    Icon::from_rgba(logo::logo_rgba(64), 64, 64).expect("window icon")
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(port) = args.iter().position(|a| a == "--serve").and_then(|i| args.get(i + 1)).and_then(|p| p.parse().ok()) {
        if let Some(path) = args.iter().skip_while(|a| *a != "--").nth(1) {
            if let Ok(b) = open_book(std::path::Path::new(path)) {
                *book() = b;
            }
        }
        dev_server(port);
        return;
    }
    let file = match args.iter().position(|a| a == "--") {
        Some(i) => args.get(i + 1),
        None => args.iter().find(|a| !a.starts_with("--")),
    }
    .map(PathBuf::from);
    if let Some(path) = &file {
        let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.clone());
        match open_book(&path) {
            Ok(b) => *book() = b,
            Err(e) => {
                let _ = STARTUP_ERROR.set(format!("Couldn't open {}: {e}", path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()));
            }
        }
    }

    #[cfg(target_os = "linux")]
    {
        // Desktop launchers match windows by this name (axentra-excel.desktop).
        gtk::glib::set_prgname(Some("axentra-excel"));
        gtk::glib::set_application_name(TITLE);
    }
    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    #[cfg(target_os = "linux")]
    gtk::gdk::set_program_class("Axentra-excel");
    let _ = PROXY.set(Mutex::new(event_loop.create_proxy()));
    let window = WindowBuilder::new()
        .with_title(window_title(&book()))
        .with_decorations(false)
        .with_inner_size(LogicalSize::new(1280.0, 820.0))
        .with_min_inner_size(LogicalSize::new(640.0, 420.0))
        .with_window_icon(Some(window_icon()))
        .build(&event_loop)
        .expect("create window");

    let data_dir = files::data_dir().join("WebKit");
    let _ = std::fs::create_dir_all(&data_dir);
    let mut web_context = wry::WebContext::new(Some(data_dir));
    #[cfg(target_os = "linux")]
    let system_theme = Some(native::system_theme());
    #[cfg(not(target_os = "linux"))]
    let system_theme: Option<&str> = None;
    let init = format!(
        "window.axxStartupError = {}; window.axxSystemTheme = {};",
        serde_json::to_string(&STARTUP_ERROR.get()).unwrap_or("null".into()),
        serde_json::to_string(&system_theme).unwrap_or("null".into())
    );
    let webview = WebViewBuilder::with_web_context(&mut web_context)
        .with_initialization_script(&init)
        .with_ipc_handler(|request| {
            if let Some(action) = window_chrome::parse(&request) {
                send(UserEvent::Window(action));
            }
        })
        .with_asynchronous_custom_protocol("axx".into(), |_id, req, responder| match req.uri().path() {
            "/dialog/open" => send(UserEvent::OpenDialog(responder)),
            "/dialog/save" => send(UserEvent::SaveDialog(String::from_utf8_lossy(req.body()).into_owned(), responder)),
            "/clip/get" => send(UserEvent::ClipGet(responder)),
            _ => spawn_handler(req, responder),
        })
        .with_drag_drop_handler(|e| {
            if let DragDropEvent::Drop { paths, .. } = e {
                send(UserEvent::Dropped(paths));
            }
            true
        })
        .with_navigation_handler(|url| url == ORIGIN || url.starts_with(&format!("{ORIGIN}/")) || url == "about:blank")
        .with_background_color((11, 14, 30, 255))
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
            eprintln!("Axentra Excel: couldn't start the system webview: {e}");
            return;
        }
    };

    #[cfg(target_os = "linux")]
    native::watch_system_theme(|theme| send(UserEvent::SystemTheme(theme)));

    let mut last_maximized = None;
    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::WindowEvent { event: WindowEvent::CloseRequested, .. } | Event::UserEvent(UserEvent::Window(window_chrome::Action::Close)) => {
                if book().dirty {
                    let _ = webview.evaluate_script("window.axxRequestClose && window.axxRequestClose()");
                } else {
                    *control_flow = ControlFlow::Exit;
                }
            }
            Event::UserEvent(UserEvent::Window(action)) => {
                use window_chrome::Action;
                match action {
                    Action::State => last_maximized = None,
                    Action::Minimize => window.set_minimized(true),
                    Action::ToggleMaximize => window.set_maximized(!window.is_maximized()),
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
            Event::UserEvent(UserEvent::SystemTheme(theme)) => {
                let _ = webview.evaluate_script(&format!("window.axxSystemThemeChanged && window.axxSystemThemeChanged({theme:?})"));
            }
            Event::UserEvent(UserEvent::Dropped(paths)) => {
                let list: Vec<String> = paths.iter().map(|p| p.display().to_string()).collect();
                let _ = webview.evaluate_script(&format!("window.axxDropped && window.axxDropped({})", serde_json::to_string(&list).unwrap_or("[]".into())));
            }
            #[cfg(target_os = "linux")]
            Event::UserEvent(UserEvent::OpenDialog(r)) => native::open_dialog(&window, r),
            #[cfg(target_os = "linux")]
            Event::UserEvent(UserEvent::SaveDialog(body, r)) => native::save_dialog(&window, &body, r),
            #[cfg(target_os = "linux")]
            Event::UserEvent(UserEvent::ClipGet(r)) => native::clip_get(r),
            #[cfg(target_os = "linux")]
            Event::UserEvent(UserEvent::ClipSet(t)) => native::clip_set(&t),
            #[cfg(not(target_os = "linux"))]
            Event::UserEvent(UserEvent::OpenDialog(r) | UserEvent::SaveDialog(_, r) | UserEvent::ClipGet(r)) => {
                r.respond(json_response(&json!({ "path": null, "text": "" })))
            }
            #[cfg(not(target_os = "linux"))]
            Event::UserEvent(UserEvent::ClipSet(_)) => {}
            _ => {}
        }
        let maximized = window.is_maximized();
        if last_maximized != Some(maximized) {
            let _ = webview.evaluate_script(&format!("window.axxWindowState && window.axxWindowState({{maximized:{maximized}}})"));
            last_maximized = Some(maximized);
        }
    });
}

#[cfg(target_os = "linux")]
mod native {
    //! GTK file choosers and the clipboard. Everything here runs on the main thread.
    use std::cell::RefCell;
    use std::path::PathBuf;

    use gtk::prelude::*;
    use serde_json::{json, Value as J};
    use tao::platform::unix::WindowExtUnix;
    use wry::RequestAsyncResponder;

    thread_local! {
        static DIALOG: RefCell<Option<gtk::FileChooserNative>> = const { RefCell::new(None) };
        static THEME_WATCH: RefCell<Option<gtk::gio::Settings>> = const { RefCell::new(None) };
    }

    /// GNOME's interface settings, when this desktop has the color-scheme key.
    fn gnome_interface() -> Option<gtk::gio::Settings> {
        let schema = gtk::gio::SettingsSchemaSource::default()?.lookup("org.gnome.desktop.interface", true)?;
        schema.has_key("color-scheme").then(|| gtk::gio::Settings::new("org.gnome.desktop.interface"))
    }

    /// "dark" or "light", as the desktop prefers: GNOME's color scheme, else the GTK theme.
    pub fn system_theme() -> &'static str {
        if let Some(s) = gnome_interface() {
            match s.string("color-scheme").as_str() {
                "prefer-dark" => return "dark",
                "prefer-light" => return "light",
                _ => {}
            }
        }
        let dark = gtk::Settings::default().is_some_and(|s| {
            s.is_gtk_application_prefer_dark_theme() || s.gtk_theme_name().is_some_and(|n| n.to_lowercase().contains("dark"))
        });
        if dark {
            "dark"
        } else {
            "light"
        }
    }

    /// Calls `changed` whenever the desktop switches between dark and light.
    pub fn watch_system_theme(changed: impl Fn(&'static str) + Clone + 'static) {
        if let Some(s) = gnome_interface() {
            let f = changed.clone();
            s.connect_changed(Some("color-scheme"), move |_, _| f(system_theme()));
            THEME_WATCH.with(|w| *w.borrow_mut() = Some(s));
        }
        if let Some(g) = gtk::Settings::default() {
            g.connect_gtk_theme_name_notify(move |_| changed(system_theme()));
        }
    }

    fn filter(name: &str, patterns: &[&str]) -> gtk::FileFilter {
        let f = gtk::FileFilter::new();
        f.set_name(Some(name));
        for p in patterns {
            f.add_pattern(p);
            f.add_pattern(&p.to_uppercase());
        }
        f
    }

    fn run(dialog: gtk::FileChooserNative, responder: RequestAsyncResponder, finish: impl Fn(&gtk::FileChooserNative, PathBuf) -> PathBuf + 'static) {
        let responder = RefCell::new(Some(responder));
        dialog.connect_response(move |d, resp| {
            let path = if resp == gtk::ResponseType::Accept { d.filename().map(|p| finish(d, p)) } else { None };
            if let Some(r) = responder.borrow_mut().take() {
                r.respond(super::json_response(&json!({ "path": path.map(|p| p.display().to_string()) })));
            }
            DIALOG.with(|slot| slot.borrow_mut().take());
        });
        dialog.show();
        DIALOG.with(|slot| *slot.borrow_mut() = Some(dialog));
    }

    fn current_dir() -> Option<PathBuf> {
        super::book().path.as_ref().and_then(|p| p.parent().map(|d| d.to_path_buf())).or_else(|| gtk::glib::user_special_dir(gtk::glib::UserDirectory::Documents))
    }

    pub fn open_dialog(window: &tao::window::Window, responder: RequestAsyncResponder) {
        let d = gtk::FileChooserNative::new(Some("Open"), Some(window.gtk_window()), gtk::FileChooserAction::Open, Some("_Open"), Some("_Cancel"));
        d.add_filter(filter("Spreadsheets (*.xlsx, *.xlsm, *.csv, *.tsv, *.txt)", &["*.xlsx", "*.xlsm", "*.csv", "*.tsv", "*.txt"]));
        d.add_filter(filter("All files", &["*"]));
        if let Some(dir) = current_dir() {
            let _ = d.set_current_folder(dir);
        }
        run(d, responder, |_, p| p);
    }

    pub fn save_dialog(window: &tao::window::Window, body: &str, responder: RequestAsyncResponder) {
        let req: J = serde_json::from_str(body).unwrap_or(J::Null);
        let csv_first = req["kind"].as_str() == Some("csv");
        let d = gtk::FileChooserNative::new(
            Some(if csv_first { "Export as CSV" } else { "Save As" }),
            Some(window.gtk_window()),
            gtk::FileChooserAction::Save,
            Some("_Save"),
            Some("_Cancel"),
        );
        d.set_do_overwrite_confirmation(true);
        let xlsx = filter("Excel Workbook (*.xlsx)", &["*.xlsx"]);
        let csv = filter("CSV (comma delimited) (*.csv)", &["*.csv"]);
        let tsv = filter("Text (tab delimited) (*.tsv, *.txt)", &["*.tsv", "*.txt"]);
        let order = if csv_first { [&csv, &xlsx, &tsv] } else { [&xlsx, &csv, &tsv] };
        for f in order {
            d.add_filter(f.clone());
        }
        d.set_filter(if csv_first { &csv } else { &xlsx });
        let stem = super::book().path.as_ref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Book1".into());
        d.set_current_name(&format!("{stem}.{}", if csv_first { "csv" } else { "xlsx" }));
        if let Some(dir) = current_dir() {
            let _ = d.set_current_folder(dir);
        }
        run(d, responder, |d, p| {
            if crate::files::kind_for(&p).is_some() {
                return p;
            }
            let name = d.filter().and_then(|f| f.name()).map(|n| n.to_string()).unwrap_or_default();
            p.with_extension(if name.starts_with("CSV") {
                "csv"
            } else if name.starts_with("Text") {
                "tsv"
            } else {
                "xlsx"
            })
        });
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
}

fn dev_server(port: u16) {
    use std::io::{BufRead, BufReader, Read, Write};
    let listener = std::net::TcpListener::bind(("127.0.0.1", port)).expect("bind dev server");
    eprintln!("Axentra Excel dev server on http://127.0.0.1:{port}/");
    for stream in listener.incoming().flatten() {
        let _ = std::thread::Builder::new().stack_size(512 << 20).spawn(move || {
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
            let ct = resp.headers().get(CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("text/plain").to_string();
            let body = resp.body();
            let _ = write!(out, "HTTP/1.1 {}\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n", resp.status(), body.len());
            let _ = out.write_all(body);
        });
    }
}
