//! `AxentraWord`: open documents in Axentra Word windows (one process per window).

#![cfg_attr(not(test), deny(clippy::print_stdout, clippy::print_stderr))]

use std::process::ExitCode;

use axentra_word::app::{SCREENSHOT_FAILED, Startup, WordApp};
use axentra_word::cli::{self, Action};
use axentra_word::engine::{EditorHost, HostConfig};
use axentra_word::host::DocumentHost;
use axentra_word::instance;
use axentra_word::paths::Paths;
use axentra_word::session_end::{self, Bus, GuardedHost, Inhibitor, Recovery};
use axentra_word::settings::Settings;
// Output that a closed terminal or a pipe nobody reads cannot turn into a panic (exit code
// 101), unlike `println!`/`eprintln!`, which the attribute above denies.
use axentra_word::stdio::{init_logging, write_stderr, write_stdout};
use axentra_word::{identity, window_icon_data};
use eframe::egui;

/// `--context table,header,picture`: put the document into that state so screenshots show
/// the contextual tabs with real content.
fn qa_context(host: &mut EditorHost, context: axentra_word::host::ContextFlags) {
    use axentra_word::command::AppCommand;
    if context.table {
        // A paragraph before the table, so a picture can sit above it.
        host.apply(&AppCommand::InsertTable { rows: 3, cols: 3 });
    }
    if context.picture {
        let mut png = std::io::Cursor::new(Vec::new());
        let img = image::RgbaImage::from_fn(288, 192, |x, y| {
            image::Rgba([
                0x2E,
                0x64,
                0xE6,
                if (x / 24 + y / 24) % 2 == 0 { 255 } else { 160 },
            ])
        });
        if img.write_to(&mut png, image::ImageFormat::Png).is_ok() {
            let ed = host.editor_mut();
            // At the start of the document (above a table), selected.
            let start = ed.doc.start_pos();
            ed.enter_story(aw_model::StoryId::Body);
            ed.set_caret(start, aw_model::Affinity::Downstream, false);
            if ed
                .doc
                .body
                .blocks
                .first()
                .is_some_and(|b| b.as_table().is_some())
            {
                ed.insert_break(aw_edit::BreakKind::Paragraph);
                ed.move_caret(
                    aw_edit::Move::DocStart,
                    false,
                    &aw_layout::LayoutDoc::default(),
                );
            }
            // Word selects a new picture (Picture Format appears).
            ed.insert_image(png.into_inner(), "png", (216.0, 144.0), "Picture 1");
            host.refresh();
        }
    }
    if context.header_footer {
        host.apply(&AppCommand::EditHeader);
    }
}

fn main() -> ExitCode {
    init_logging();
    let mut options = match cli::parse(std::env::args_os().skip(1)) {
        Ok(Action::Run(o)) => *o,
        Ok(Action::Help) => {
            write_stdout(&cli::usage());
            return ExitCode::SUCCESS;
        }
        Ok(Action::Version) => {
            write_stdout(&format!(
                "{} {}\n",
                identity::PRODUCT_NAME,
                identity::display_version()
            ));
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            write_stderr(&format!("{0}: {e}\nTry '{0} --help'.\n", identity::BINARY));
            return ExitCode::from(2);
        }
    };

    if let Some((input, dir)) = &options.qa_render {
        let opts = axentra_word::engine::render::QaRenderOptions::default();
        return match axentra_word::engine::render::qa_render_file(input, dir, &opts) {
            Ok(files) => {
                for f in files {
                    write_stdout(&format!("{}\n", f.display()));
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                write_stderr(&format!("{}: {e}\n", identity::BINARY));
                ExitCode::FAILURE
            }
        };
    }

    // Several files (Files passes a multi-selection with %F): this window takes the first and
    // each other file opens in a window of its own; a .dotx starts a new document from it.
    let others = cli::split_startup_files(&mut options);
    cli::open_in_new_windows(&others);
    let paths = Paths::from_env();
    if let Err(e) = paths.ensure_user_dirs() {
        log::warn!("could not create {}: {e}", paths.config_dir.display());
    }

    // Files another window already shows are brought to the front there; when that covers
    // every file asked for, this process has nothing to do (research/GAPS.md §2.10).
    let qa_run = options.screenshot.is_some()
        || options.ui_smoke
        || options.exit_after_commands
        || options.run_commands.is_some()
        || options.type_text.is_some();
    if !options.files.is_empty() && !qa_run {
        let asked = options.files.len();
        options.files = instance::route_startup_files(&paths.runtime_dir, &options.files);
        if options.files.is_empty() && !options.new {
            log::info!("all {asked} file(s) are already open in other windows");
            return ExitCode::SUCCESS;
        }
    }
    let (settings, issue) = Settings::load(&paths.settings_file());
    if let Some(issue) = issue {
        log::warn!("{issue}");
    }

    let mut cfg = HostConfig::from_settings(&settings, &paths);
    if qa_run {
        // Reproducible QA frames: layout on the UI thread, no recovery prompt.
        cfg.background_layout = false;
        cfg.recovery_dir = None;
    }
    let mut host = EditorHost::new(cfg);
    let mut open_error = None;
    match options.template.take() {
        Some(cli::TemplateArg::BuiltIn(kind)) => host.new_document(kind),
        Some(cli::TemplateArg::File(path)) => {
            if let Err(e) = host.new_from_template_file(&path) {
                write_stderr(&format!("{}: {}: {e}\n", identity::BINARY, path.display()));
                // Shown in the window too, as Word reports a template it can't open.
                open_error = Some(match e {
                    axentra_word::host::HostError::Io(io) => format!(
                        "{} could not be opened: {io}",
                        path.file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| path.display().to_string())
                    ),
                    other => other.to_string(),
                });
            }
        }
        None => {}
    }
    qa_context(&mut host, options.context);

    // Session end: while the document is unsaved, logging out asks first (logout
    // inhibitor); a window ended from outside (SIGTERM/SIGHUP at logout or shutdown, a
    // lost display) keeps its unsaved document for Document Recovery. QA runs keep the
    // plain host: no inhibitor and no recovery files.
    let recovery = (!qa_run)
        .then(|| Recovery::new(paths.autorecover_dir(), settings.save.autorecover_enabled));
    session_end::install(recovery.clone(), Some(paths.runtime_dir.clone()));
    let host: Box<dyn DocumentHost> = match recovery {
        Some(recovery) => Box::new(GuardedHost::new(
            host,
            recovery,
            Inhibitor::spawn(Bus::Session),
        )),
        None => Box::new(host),
    };

    let size = options
        .size
        .or(settings.window.size)
        .unwrap_or([1280.0, 860.0]);
    let maximized = options.maximized
        || (options.screenshot.is_none() && options.size.is_none() && settings.window.maximized);
    let viewport = egui::ViewportBuilder::default()
        .with_app_id(identity::APP_ID)
        .with_title(identity::window_title(&format!(
            "{}1",
            identity::UNTITLED_PREFIX
        )))
        .with_icon(window_icon_data())
        .with_decorations(false)
        .with_inner_size(size)
        .with_min_inner_size([760.0, 520.0])
        .with_maximized(maximized);
    let native = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Glow,
        centered: true,
        ..Default::default()
    };

    let startup = Startup {
        options,
        paths,
        settings,
        host,
        open_error,
    };
    let result = eframe::run_native(
        identity::PRODUCT_NAME,
        native,
        Box::new(move |cc| {
            use raw_window_handle::HasWindowHandle as _;
            if let Some(xid) = cc
                .window_handle()
                .ok()
                .and_then(|h| session_end::x11_window_id(h.as_raw()))
            {
                session_end::set_toplevel_xid(xid);
            }
            // After the GL context exists, so this exit hook runs before the graphics
            // libraries' own.
            session_end::arm_exit_hook();
            Ok(Box::new(WordApp::new(cc, startup)))
        }),
    );
    if result.is_ok() {
        // The window closed itself, after its save prompt.
        session_end::closed_normally();
    } else {
        session_end::window_lost();
    }
    match result {
        Ok(()) if SCREENSHOT_FAILED.load(std::sync::atomic::Ordering::SeqCst) => ExitCode::FAILURE,
        Ok(()) if axentra_word::app::QA_FAILED.load(std::sync::atomic::Ordering::SeqCst) => {
            ExitCode::FAILURE
        }
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            write_stderr(&format!("{}: {e}\n", identity::BINARY));
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    const CHILD_ENV: &str = "AXENTRA_WORD_MAIN_CHILD";

    /// `--help`, `--version` and `--qa-render` print to stdout; a reader that went away
    /// (`| head -1`) must not turn that into a panic.
    #[test]
    fn printing_survives_a_closed_stdout() {
        if let Ok(mode) = std::env::var(CHILD_ENV)
            && let Some(marker) = mode.strip_prefix("stdout:")
        {
            // SAFETY: fd 1 becomes the write end of a pipe nobody reads.
            unsafe {
                let mut fds = [0; 2];
                assert_eq!(libc::pipe(fds.as_mut_ptr()), 0);
                libc::close(fds[0]);
                libc::dup2(fds[1], 1);
            }
            for _ in 0..50 {
                write_stdout(&cli::usage());
            }
            write_stderr("and stderr still works\n");
            std::fs::write(marker, b"done").unwrap();
            // The test harness itself would now fail to report on the closed stdout.
            std::process::exit(0);
        }
        // The binary's tests cannot use the library's test_support: a folder of its own
        // in the system's temporary folder, removed afterwards.
        let dir = std::env::temp_dir().join(format!("axentra-word-main-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let marker = dir.join("closed-stdout");
        let out = Command::new(std::env::current_exe().unwrap())
            .args([
                "tests::printing_survives_a_closed_stdout",
                "--exact",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD_ENV, format!("stdout:{}", marker.display()))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .expect("child test process");
        let done = std::fs::read(&marker);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(out.status.success(), "{:?}", out.status);
        assert_eq!(done.unwrap(), b"done");
    }
}
