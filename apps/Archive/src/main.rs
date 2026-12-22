#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]
mod window_chrome;
mod smoke_webview;
#[cfg(test)]
mod api_tests;
mod engine;
use engine::{Result, State};
use serde_json::{json, Value};
use std::{
    borrow::Cow,
    path::PathBuf,
    sync::atomic::Ordering,
    sync::{Arc, Mutex},
};
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    window::{Icon, WindowBuilder},
};
use wry::{
    http::{Request, Response},
    WebViewBuilder,
};

#[cfg(windows)]
const ORIGIN: &str = "http://zip.localhost";
#[cfg(not(windows))]
const ORIGIN: &str = "zip://localhost";
fn api_token() -> &'static str {
    static TOKEN: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TOKEN.get_or_init(|| uuid::Uuid::new_v4().to_string())
}
fn main() {
    // A command-line smoke runner exercises the same engine as the UI.
    if std::env::args().nth(1).as_deref() == Some("--self-test") {
        let output = std::env::args()
            .nth(2)
            .map(PathBuf::from)
            .expect("self-test output path");
        let result = smoke(&output);
        let _ = std::fs::write(
            output.with_extension("json"),
            serde_json::to_vec_pretty(&json!({"ok":result.is_ok(),"detail":result.as_ref().err()}))
                .unwrap(),
        );
        std::process::exit(if result.is_ok() { 0 } else { 1 });
    }
    let state = State::new();
    let args: Vec<_> = std::env::args().skip(1).collect();
    let initial = args
        .iter()
        .find(|a| !a.starts_with("--"))
        .and_then(|a| std::fs::canonicalize(a).ok());
    if let Some(p) = initial {
        if p.is_file() {
            *state.archive.lock().unwrap() = Some(p);
        }
    }
    #[cfg(target_os="linux")]
    {
        gtk::glib::set_prgname(Some("axentra-archive"));
        gtk::glib::set_application_name("Axentra Archive");
    }
    let event_loop = EventLoopBuilder::<window_chrome::Action>::with_user_event().build();
    #[cfg(target_os="linux")]
    gtk::gdk::set_program_class("Axentra-archive");
    let proxy = event_loop.create_proxy();
    let icon = decode_icon();
    let window = WindowBuilder::new()
        .with_decorations(false)
        .with_title("Axentra Zip")
        .with_inner_size(LogicalSize::new(1260., 820.))
        .with_min_inner_size(LogicalSize::new(940., 640.))
        .with_window_icon(icon)
        .build(&event_loop)
        .unwrap();
    let home = std::env::var_os("AXENTRA_ZIP_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            #[cfg(not(windows))]
            return std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").expect("HOME is required")).join(".local/share")).join("axentra/archive");
            #[cfg(windows)]
            std::env::var_os("LOCALAPPDATA")
                .map(PathBuf::from)
                .unwrap_or_else(std::env::temp_dir)
                .join("Axentra/Zip")
        })
        .join("WebView2");
    let _ = std::fs::create_dir_all(&home);
    let mut context = wry::WebContext::new(Some(home));
    let api_state = state.clone();
    let dropped = Arc::new(Mutex::new(Vec::<PathBuf>::new()));
    let drop_sink = dropped.clone();
    // Native pickers remain above their owner while the interface awaits a selection.
    // rfd supports cloning this builder into the protocol's worker thread.
    let dialogs = rfd::FileDialog::new().set_parent(&window);
    let web = WebViewBuilder::with_web_context(&mut context)
        .with_initialization_script(&smoke_webview::script("/api/status", "POST", &serde_json::json!({"Content-Type":"application/json", "x-axentra-session":api_token()}).to_string()))
        .with_initialization_script(&window_chrome::script())
        .with_ipc_handler(move |request| {
            if window_chrome::probe(&request) { return; }
            if let Some(action) = window_chrome::parse(&request) { let _ = proxy.send_event(action); }
            else { smoke_webview::receive(request); }
        })
        .with_asynchronous_custom_protocol("zip".into(), move |_id, req, responder| {
            let state = api_state.clone();
            let dialogs = dialogs.clone();
            std::thread::spawn(move || responder.respond(handle(req, &state, &dialogs)));
        })
        .with_navigation_handler(|url| url == format!("{ORIGIN}/") || url == "about:blank")
        .with_new_window_req_handler(|_| false)
        .with_drag_drop_handler(move |event| {
            if let wry::DragDropEvent::Drop { paths, .. } = event {
                *drop_sink.lock().unwrap() = paths;
            }
            true
        })
        .with_background_color((12, 17, 29, 255))
        .with_devtools(cfg!(debug_assertions))
        .with_url(format!("{ORIGIN}/"));
    #[cfg(target_os = "linux")]
    let web = { use tao::platform::unix::WindowExtUnix; use wry::WebViewBuilderExtUnix; web.build_gtk(window.default_vbox().unwrap()) };
    #[cfg(not(target_os = "linux"))]
    let web = web.build(&window);
    let web = match web {
        Ok(w) => w,
        Err(e) => {
            rfd::MessageDialog::new().set_title("Axentra Zip").set_description(format!("The native web view could not start. Check the platform web-view runtime and reopen Axentra Archive.\n\n{e}")).show();
            return;
        }
    };
    window.set_visible(true);
    let mut closing = false;
    let mut chrome_maximized = None;
    event_loop.run(move |event,_,flow| {
        *flow=ControlFlow::WaitUntil(std::time::Instant::now()+std::time::Duration::from_millis(100));
        if matches!(&event, Event::WindowEvent {event:WindowEvent::CloseRequested,..} | Event::UserEvent(window_chrome::Action::Close)) {
            if state.job.lock().unwrap().running {
                if rfd::MessageDialog::new().set_title("An archive operation is running").set_description("Cancel the operation and close Axentra Zip? Temporary output will be removed when the operation stops.").set_buttons(rfd::MessageButtons::YesNo).show()==rfd::MessageDialogResult::Yes {
                    state.cancel.store(true,Ordering::SeqCst);
                    closing=true;
                    // Keep the backend alive until its worker has cleaned temporary files.
                    window.set_visible(false);
                }
            } else { *flow=ControlFlow::Exit; }
        }
        if let Event::UserEvent(action) = event { window_chrome::apply(action, &window, &mut chrome_maximized); }
        window_chrome::sync(&window, &web, &mut chrome_maximized);
        if closing && !state.job.lock().unwrap().running { *flow=ControlFlow::Exit; }
        let paths=std::mem::take(&mut *dropped.lock().unwrap());
        if !paths.is_empty() && !state.job.lock().unwrap().running {
            let files:Vec<_>=paths.into_iter().filter_map(|p|p.canonicalize().ok()).collect();
            if files.len()==1 && files[0].is_file() && archive_extension(&files[0]) {
                *state.archive.lock().unwrap()=Some(files[0].clone());
                let _=web.evaluate_script("window.onNativeDrop('archive')");
            } else {
                *state.sources.lock().unwrap()=files;
                let _=web.evaluate_script("window.onNativeDrop('sources')");
            }
        }
    });
}
fn decode_icon() -> Option<Icon> {
    let d = png::Decoder::new(std::io::Cursor::new(include_bytes!("../assets/zip-64.png")));
    let mut r = d.read_info().ok()?;
    let mut buf = vec![0; r.output_buffer_size()];
    let info = r.next_frame(&mut buf).ok()?;
    Icon::from_rgba(buf[..info.buffer_size()].to_vec(), info.width, info.height).ok()
}
fn archive_extension(p: &std::path::Path) -> bool {
    p.extension()
        .and_then(|s| s.to_str())
        .map(|s| {
            [
                "zip", "7z", "rar", "tar", "gz", "bz2", "xz", "iso", "cab", "wim", "tgz",
            ]
            .contains(&s.to_lowercase().as_str())
        })
        .unwrap_or(false)
}
fn handle(
    req: Request<Vec<u8>>,
    state: &Arc<State>,
    dialogs: &rfd::FileDialog,
) -> Response<Cow<'static, [u8]>> {
    let path = req.uri().path();
    if req.method()=="GET" && path=="/app.js" {
        let source=format!("const AXENTRA_SESSION={};\n{}", serde_json::to_string(api_token()).unwrap(), include_str!("../ui/app.js"));
        return response(200,"text/javascript",Cow::Owned(source.into_bytes()));
    }
    let result = if req.method() == "GET" {
        match path {
            "/" => Some((
                "text/html; charset=utf-8",
                include_bytes!("../ui/index.html").as_slice(),
            )),
            "/app.css" => Some(("text/css", include_bytes!("../ui/app.css").as_slice())),
            "/app.js" => Some(("text/javascript", include_bytes!("../ui/app.js").as_slice())),
            "/icon.png" => Some((
                "image/png",
                include_bytes!("../assets/zip-64.png").as_slice(),
            )),
            _ => None,
        }
    } else {
        None
    };
    if let Some((mime, body)) = result {
        return response(200, mime, Cow::Borrowed(body));
    }
    if req.method() != "POST" || !path.starts_with("/api/") {
        return response(404, "text/plain", Cow::Borrowed(b"Not found"));
    }
    let origin=req.headers().get("origin").and_then(|v|v.to_str().ok());
    let trusted_origin=origin==Some(ORIGIN) || (cfg!(target_os="linux") && origin.is_none() && req.headers().get("x-axentra-session").and_then(|v|v.to_str().ok())==Some(api_token()));
    if !trusted_origin || req.body().len() > 1024 * 1024
    {
        return response(403, "text/plain", Cow::Borrowed(b"Forbidden"));
    }
    let parsed: std::result::Result<Value, _> = serde_json::from_slice(req.body());
    let result = parsed
        .map_err(|e| e.to_string())
        .and_then(|v| api(path, &v, state, dialogs));
    let (status, value) = match result {
        Ok(v) => (200, v),
        Err(e) => (400, json!({"error":e})),
    };
    response(
        status,
        "application/json",
        Cow::Owned(serde_json::to_vec(&value).unwrap()),
    )
}
fn response(status: u16, mime: &str, body: Cow<'static, [u8]>) -> Response<Cow<'static, [u8]>> {
    Response::builder().status(status).header("Content-Type",mime).header("Cache-Control","no-store").header("X-Content-Type-Options","nosniff")
        .header("Content-Security-Policy","default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src 'self'; object-src 'none'; frame-src 'none'; base-uri 'none'; form-action 'none'")
        .body(body).unwrap()
}
fn api(path: &str, v: &Value, s: &Arc<State>, dialogs: &rfd::FileDialog) -> Result<Value> {
    let password = v["password"].as_str().unwrap_or("").to_owned();
    if path == "/api/status" {
        return Ok(
            json!({"job":s.job.lock().unwrap().clone(),"archive":s.archive.lock().unwrap().clone(),"sources":s.sources.lock().unwrap().clone(),"engine":"7-Zip 26.04","rar_available":engine::rar_path().is_some(),"output":s.output.lock().unwrap().clone()}),
        );
    }
    if path == "/api/cancel" {
        s.cancel.store(true, Ordering::SeqCst);
        return Ok(json!({"ok":true}));
    }
    if s.job.lock().unwrap().running {
        return Err("Wait for the current operation, or cancel it first.".into());
    }
    match path {
        "/api/pick-archive" => {
            let selected = dialogs
                .clone()
                .set_title("Open an archive")
                .add_filter(
                    "Archives",
                    &[
                        "zip", "7z", "rar", "tar", "gz", "bz2", "xz", "iso", "cab", "wim", "tgz",
                    ],
                )
                .add_filter("All files", &["*"])
                .pick_file();
            if let Some(p) = selected {
                let p = p.canonicalize().map_err(|e| e.to_string())?;
                *s.archive.lock().unwrap() = Some(p.clone());
                Ok(json!({"path":p}))
            } else {
                Ok(json!({"cancelled":true}))
            }
        }
        "/api/pick-sources" => {
            let selected = if v["folder"].as_bool().unwrap_or(false) {
                dialogs
                    .clone()
                    .set_title("Choose a folder to compress")
                    .pick_folder()
                    .map(|p| vec![p])
            } else {
                dialogs
                    .clone()
                    .set_title("Choose files to compress")
                    .pick_files()
            };
            if let Some(paths) = selected {
                let paths = paths
                    .into_iter()
                    .map(|p| p.canonicalize().map_err(|e| e.to_string()))
                    .collect::<Result<Vec<_>>>()?;
                *s.sources.lock().unwrap() = paths.clone();
                Ok(json!({"paths":paths}))
            } else {
                Ok(json!({"cancelled":true}))
            }
        }
        "/api/clear-sources" => {
            s.sources.lock().unwrap().clear();
            Ok(json!({"ok":true}))
        }
        "/api/list" => {
            let archive = s
                .archive
                .lock()
                .unwrap()
                .clone()
                .ok_or("Open an archive first")?;
            s.begin("Reading archive…",move |s|{let entries=engine::list(&archive,&password,&s)?;Ok(json!({"kind":"list","path":archive,"entries":entries,"bytes":std::fs::metadata(&archive).map(|m|m.len()).unwrap_or(0)}))})?;
            Ok(json!({"ok":true}))
        }
        "/api/test" => {
            let archive = s
                .archive
                .lock()
                .unwrap()
                .clone()
                .ok_or("Open an archive first")?;
            s.begin("Testing archive integrity…", move |s| {
                engine::test(&archive, &password, &s)?;
                Ok(json!({"kind":"test","path":archive}))
            })?;
            Ok(json!({"ok":true}))
        }
        "/api/extract" => {
            let archive = s
                .archive
                .lock()
                .unwrap()
                .clone()
                .ok_or("Open an archive first")?;
            let selected = v["selected"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(String::from))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let Some(destination) = dialogs
                .clone()
                .set_title("Choose where to extract (a new subfolder will be created)")
                .pick_folder()
            else {
                return Ok(json!({"cancelled":true}));
            };
            s.begin("Checking archive paths…", move |s| {
                engine::extract(&archive, &destination, &password, &selected, &s)
            })?;
            Ok(json!({"ok":true}))
        }
        "/api/create" => {
            let sources = s.sources.lock().unwrap().clone();
            if sources.is_empty() {
                return Err("Choose files or a folder first.".into());
            }
            let format = v["format"].as_str().unwrap_or("zip").to_owned();
            if !["zip", "7z", "rar"].contains(&format.as_str()) {
                return Err("Unsupported output format".into());
            }
            if format == "rar" && engine::rar_path().is_none() {
                return Err("Install a separately licensed RAR command-line writer to create RAR archives. ZIP, 7z and RAR extraction remain available.".into());
            }
            let name = sources[0].file_stem().unwrap_or_default().to_string_lossy();
            let Some(output) = dialogs
                .clone()
                .set_title("Save a new archive")
                .set_file_name(format!("{name}.{format}"))
                .add_filter("Archive", &[&format])
                .save_file()
            else {
                return Ok(json!({"cancelled":true}));
            };
            let output = output.with_extension(&format);
            let level = v["level"].as_u64().unwrap_or(5);
            if level > 9 {
                return Err("Invalid compression level".into());
            }
            s.begin("Checking source files…", move |s| {
                engine::create(&sources, &output, &format, level as u8, &password, &s)
            })?;
            Ok(json!({"ok":true}))
        }
        "/api/reveal" => {
            let output = s
                .output
                .lock()
                .unwrap()
                .clone()
                .ok_or("No output folder yet")?;
            #[cfg(windows)]
            let explorer =
                PathBuf::from(std::env::var_os("WINDIR").ok_or("Windows folder is unavailable")?)
                    .join("explorer.exe");
            #[cfg(not(windows))]
            let explorer = PathBuf::from("/usr/bin/xdg-open");
            std::process::Command::new(explorer)
                .arg(output)
                .spawn()
                .map_err(|e| e.to_string())?;
            Ok(json!({"ok":true}))
        }
        _ => Err("Unknown action".into()),
    }
}

fn smoke(root: &std::path::Path) -> Result<()> {
    std::fs::create_dir(root).map_err(|e| e.to_string())?;
    let sources = root.join("source");
    std::fs::create_dir(&sources).map_err(|e| e.to_string())?;
    std::fs::write(sources.join("hello.txt"), b"Axentra Zip round trip\n")
        .map_err(|e| e.to_string())?;
    std::fs::write(sources.join("résumé & [notes].txt"), "Unicode ✓").map_err(|e| e.to_string())?;
    std::fs::create_dir(sources.join("empty")).map_err(|e| e.to_string())?;
    let s = State::new();
    let sources = sources.canonicalize().map_err(|e| e.to_string())?;
    for format in ["zip", "7z"] {
        for password in ["", "test password ! &"] {
            let output = root.join(format!(
                "roundtrip-{}.{format}",
                if password.is_empty() {
                    "plain"
                } else {
                    "encrypted"
                }
            ));
            engine::create(
                std::slice::from_ref(&sources),
                &output,
                format,
                5,
                password,
                &s,
            )?;
            engine::test(&output, password, &s)?;
            if !password.is_empty() && engine::test(&output, "incorrect", &s).is_ok() {
                return Err("Wrong password was accepted".into());
            }
            let result = engine::extract(&output, root, password, &[], &s)?;
            let target = PathBuf::from(result["path"].as_str().unwrap()).join("source");
            if std::fs::read(target.join("hello.txt")).map_err(|e| e.to_string())?
                != b"Axentra Zip round trip\n"
            {
                return Err("Round trip mismatch".into());
            }
            if std::fs::read_to_string(target.join("résumé & [notes].txt"))
                .map_err(|e| e.to_string())?
                != "Unicode ✓"
            {
                return Err("Unicode round trip mismatch".into());
            }
            if !target.join("empty").is_dir() {
                return Err("Empty directory was lost".into());
            }
            if engine::create(
                std::slice::from_ref(&sources),
                &output,
                format,
                5,
                password,
                &s,
            )
            .is_ok()
            {
                return Err("Existing archive overwritten".into());
            }
        }
    }
    s.cancel.store(true, Ordering::SeqCst);
    if engine::test(&root.join("roundtrip-plain.zip"), "", &s).is_ok() {
        return Err("Cancellation ignored".into());
    }
    Ok(())
}
