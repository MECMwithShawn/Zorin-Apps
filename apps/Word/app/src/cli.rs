//! Command-line interface.
//!
//! ```text
//! AxentraWord [OPTIONS] [FILE...]
//! ```
//!
//! Files open one per window (the first in this process, the rest in new processes), and a
//! template (.dotx, .dotm) starts a new document from it; see [`split_startup_files`].
//! The QA options make the window reproducible under `xvfb-run` for visual checks.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::command::BackstagePage;
use crate::dialogs::DialogRequest;
use crate::host::ContextFlags;
use crate::ribbon::TabId;
use crate::settings::ThemeMode;

/// Parsed options for a GUI run.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Options {
    pub files: Vec<PathBuf>,
    /// `--new`: start with a blank document (the desktop "New Document" action).
    pub new: bool,
    /// `--template <blank|single-spaced|FILE>`: start with a new document from a template.
    pub template: Option<TemplateArg>,
    pub theme: Option<ThemeMode>,
    /// `--screenshot <png>`: render, save a PNG of the window, exit.
    pub screenshot: Option<PathBuf>,
    /// Frames to render before the screenshot (default 12).
    pub frames: u32,
    /// `--size WxH` inner window size in logical points.
    pub size: Option<[f32; 2]>,
    pub maximized: bool,
    pub tab: Option<TabId>,
    pub backstage: Option<BackstagePage>,
    pub dialog: Option<DialogRequest>,
    /// Open a ribbon drop-down by control id (`home.font.color`).
    pub popup: Option<String>,
    /// Placeholder contextual tabs (`table,header,picture`).
    pub context: ContextFlags,
    pub collapsed_ribbon: bool,
    /// Open the Navigation pane.
    pub navigation_pane: bool,
    /// `--ui-smoke`: one frame, write `$AXENTRA_UI_SMOKE_REPORT`, exit 0.
    pub ui_smoke: bool,
    /// `--type-text <TEXT>`: typed into the document after startup (QA).
    pub type_text: Option<String>,
    /// `--run-commands <CMD;CMD>`: QA script steps run after the typing
    /// (see `engine::qa`).
    pub run_commands: Option<String>,
    /// `--exit-after-commands`: close the window when the QA script is done.
    pub exit_after_commands: bool,
    /// `--qa-render <FILE|sample> <DIR>`: lay out and write page PNGs (no window).
    pub qa_render: Option<(PathBuf, PathBuf)>,
}

/// A `--template` value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TemplateArg {
    BuiltIn(crate::command::TemplateKind),
    File(PathBuf),
}

/// What the command line asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Run(Box<Options>),
    Help,
    Version,
}

/// A command-line error (exit status 2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CliError(pub String);

impl std::fmt::Display for CliError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Default frames rendered before a screenshot.
pub const DEFAULT_FRAMES: u32 = 12;

/// Usage text.
pub fn usage() -> String {
    format!(
        "Usage: {bin} [OPTIONS] [FILE...]\n\
         \n\
         Open documents in {name}. Each document opens in its own window.\n\
         \n\
         Options:\n\
         \x20 --new                  Start with a new blank document\n\
         \x20 --template <NAME|FILE> Start with a new document from a template: blank,\n\
         \x20                        single-spaced or a .dotx/.dotm/.docx file\n\
         \x20 --theme <light|dark|system>\n\
         \x20                        Override the Office Theme for this window\n\
         \x20 --screenshot <PNG>     Render, save a screenshot of the window and exit\n\
         \x20 --frames <N>           Frames to render before the screenshot (default {frames})\n\
         \x20 --size <WxH>           Initial window size, e.g. 1440x900\n\
         \x20 --maximized            Start maximised\n\
         \x20 --tab <NAME>           Select a ribbon tab (home, insert, layout, references,\n\
         \x20                        review, view, help, table-design, table-layout,\n\
         \x20                        header-footer, picture-format)\n\
         \x20 --backstage <PAGE>     Open File: home, new, open, info, saveas, print, export, account\n\
         \x20 --dialog <NAME>        Open a dialog: font, paragraph, pagesetup, inserttable, find,\n\
         \x20                        goto, wordcount, zoom, symbol, hyperlink, save, language,\n\
         \x20                        options, about, shortcuts\n\
         \x20 --popup <CONTROL-ID>   Open a ribbon drop-down, e.g. home.font.color\n\
         \x20 --context <LIST>       Show contextual tabs: table, header, picture\n\
         \x20 --collapsed-ribbon     Start with \"Show tabs only\"\n\
         \x20 --navigation-pane      Open the Navigation pane\n\
         \x20 --ui-smoke             Render one frame, write $AXENTRA_UI_SMOKE_REPORT and exit\n\
         \x20 --type-text <TEXT>     Type TEXT into the document after startup (\\n = Enter)\n\
         \x20 --run-commands <LIST>  Run QA steps after typing, separated by ';', e.g.\n\
         \x20                        \"select-all;bold;style:Heading 1;save:/tmp/a.docx\"\n\
         \x20 --exit-after-commands  Close the window when the QA steps are done\n\
         \x20 --qa-render <FILE> <DIR>\n\
         \x20                        Write page-NNN.png of FILE (.docx, .txt or 'sample') into DIR\n\
         \x20                        without opening a window\n\
         \x20 -h, --help             Show this help\n\
         \x20 -V, --version          Show the version\n",
        bin = crate::identity::BINARY,
        name = crate::identity::PRODUCT_NAME,
        frames = DEFAULT_FRAMES,
    )
}

fn parse_size(s: &str) -> Option<[f32; 2]> {
    let (w, h) = s.split_once(['x', 'X'])?;
    let w: f32 = w.trim().parse().ok()?;
    let h: f32 = h.trim().parse().ok()?;
    (w.is_finite()
        && h.is_finite()
        && (200.0..=16384.0).contains(&w)
        && (200.0..=16384.0).contains(&h))
    .then_some([w, h])
}

/// Parse arguments (without the program name).
pub fn parse<I, S>(args: I) -> Result<Action, CliError>
where
    I: IntoIterator<Item = S>,
    S: Into<std::ffi::OsString>,
{
    let mut o = Options {
        frames: DEFAULT_FRAMES,
        ..Options::default()
    };
    let mut it = args.into_iter().map(Into::into).peekable();
    let mut only_files = false;
    while let Some(arg) = it.next() {
        let Some(text) = arg.to_str().map(str::to_owned) else {
            o.files.push(PathBuf::from(arg));
            continue;
        };
        if only_files || !text.starts_with('-') || text == "-" {
            o.files.push(PathBuf::from(arg));
            continue;
        }
        let (flag, inline) = match text.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f.to_owned(), Some(v.to_owned())),
            _ => (text.clone(), None),
        };
        let mut value = |name: &str| -> Result<String, CliError> {
            if let Some(v) = inline.clone() {
                return Ok(v);
            }
            it.next()
                .and_then(|v| v.into_string().ok())
                .ok_or_else(|| CliError(format!("{name} needs a value")))
        };
        match flag.as_str() {
            "--" => only_files = true,
            "-h" | "--help" => return Ok(Action::Help),
            "-V" | "--version" => return Ok(Action::Version),
            "--new" => o.new = true,
            "--template" => {
                let v = value("--template")?;
                o.template = Some(match crate::command::TemplateKind::parse(&v) {
                    Some(k) => TemplateArg::BuiltIn(k),
                    None => TemplateArg::File(PathBuf::from(v)),
                });
            }
            "--maximized" => o.maximized = true,
            "--collapsed-ribbon" => o.collapsed_ribbon = true,
            "--navigation-pane" => o.navigation_pane = true,
            "--ui-smoke" => o.ui_smoke = true,
            "--exit-after-commands" => o.exit_after_commands = true,
            "--qa-render" => {
                let input = PathBuf::from(value("--qa-render")?);
                let dir = it
                    .next()
                    .ok_or_else(|| CliError("--qa-render needs a file and a folder".into()))?;
                o.qa_render = Some((input, PathBuf::from(dir)));
            }
            "--type-text" => o.type_text = Some(value("--type-text")?),
            "--run-commands" => o.run_commands = Some(value("--run-commands")?),
            "--theme" => {
                let v = value("--theme")?;
                o.theme = Some(ThemeMode::parse(&v).ok_or_else(|| {
                    CliError(format!("unknown theme '{v}' (light, dark or system)"))
                })?);
            }
            "--screenshot" => o.screenshot = Some(PathBuf::from(value("--screenshot")?)),
            "--frames" => {
                let v = value("--frames")?;
                o.frames = v
                    .parse::<u32>()
                    .ok()
                    .filter(|n| (1..=10_000).contains(n))
                    .ok_or_else(|| {
                        CliError(format!(
                            "--frames needs a number from 1 to 10000, not '{v}'"
                        ))
                    })?;
            }
            "--size" => {
                let v = value("--size")?;
                o.size =
                    Some(parse_size(&v).ok_or_else(|| {
                        CliError(format!("--size needs WIDTHxHEIGHT, not '{v}'"))
                    })?);
            }
            "--tab" => {
                let v = value("--tab")?;
                o.tab =
                    Some(TabId::parse(&v).ok_or_else(|| CliError(format!("unknown tab '{v}'")))?);
            }
            "--backstage" => {
                let v = value("--backstage")?;
                o.backstage = Some(
                    BackstagePage::parse(&v)
                        .ok_or_else(|| CliError(format!("unknown Backstage page '{v}'")))?,
                );
            }
            "--dialog" => {
                let v = value("--dialog")?;
                o.dialog = Some(
                    DialogRequest::parse(&v)
                        .ok_or_else(|| CliError(format!("unknown dialog '{v}'")))?,
                );
            }
            "--popup" => o.popup = Some(value("--popup")?),
            "--context" => {
                let v = value("--context")?;
                for part in v.split(',').map(str::trim).filter(|p| !p.is_empty()) {
                    match part.to_ascii_lowercase().as_str() {
                        "table" => o.context.table = true,
                        "header" | "footer" | "header-footer" | "headerfooter" => {
                            o.context.header_footer = true
                        }
                        "picture" | "image" => o.context.picture = true,
                        other => {
                            return Err(CliError(format!(
                                "unknown context '{other}' (table, header, picture)"
                            )));
                        }
                    }
                }
            }
            other => return Err(CliError(format!("unknown option '{other}' (see --help)"))),
        }
    }
    if o.type_text.is_some() || o.run_commands.is_some() {
        crate::engine::qa::parse_script(o.type_text.as_deref(), o.run_commands.as_deref())
            .map_err(CliError)?;
    }
    Ok(Action::Run(Box::new(o)))
}

/// Whether `path` names a Word template (.dotx or the macro-enabled .dotm, any case). Given
/// on the command line (a double-click in Files) a template starts a new document from it,
/// as in Word; File > Open on a template edits the template itself.
pub fn is_template_file(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("dotx") || e.eq_ignore_ascii_case("dotm"))
}

/// What identifies a document file when the command line is shared out: the canonical path
/// when the file exists (so `a.docx`, `./a.docx`, its absolute path and a symlink to it are
/// one file), else the absolute path without `.` components.
fn file_identity(path: &Path) -> PathBuf {
    let absolute = crate::desktop::absolute_path(path);
    std::fs::canonicalize(&absolute).unwrap_or_else(|_| absolute.components().collect())
}

/// The files [`split_startup_files`] shares out to other windows, and when
/// [`open_in_new_windows`] may start them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OtherWindows {
    /// One window each, in the order given.
    pub files: Vec<PathBuf>,
    /// This window shows a new document (a template given first, or `--template`), which
    /// takes its Document number a couple of frames after the window opens. The other
    /// windows start once it has, so it stays Document1 and their new documents number on
    /// from it, as when Word opens the files one after another.
    pub after_this_number: bool,
}

/// Shares the command-line files out the way Word does when several are opened at once
/// (Files passes a multi-selection with `%F`): this window takes the first one and every
/// other file gets a window of its own. A template starts a new document from it.
///
/// Afterwards `options` holds at most one thing for this window: a template (in
/// `template`) or one file (in `files`), never both, because opening a file in a pristine
/// window replaces the new document from the template. `--template NAME FILE...` keeps the
/// template here and sends every file elsewhere. Returns the files for other windows in the
/// order given; [`open_in_new_windows`] starts them, and each new process applies the same
/// rule to its single file (a template there becomes its own new document).
///
/// A document named more than once (`a.docx a.docx`, or `a.docx ./a.docx`) opens once, as
/// in Word: without that, the new windows start before this one has opened its file, find
/// no window showing it and open it a second time. Each mention of a template still gives a
/// new document of its own, as each double-click on a template does in Word.
pub fn split_startup_files(options: &mut Options) -> OtherWindows {
    let mut seen = HashSet::new();
    let mut files = std::mem::take(&mut options.files)
        .into_iter()
        .filter(|f| is_template_file(f) || seen.insert(file_identity(f)));
    if options.template.is_none()
        && let Some(first) = files.next()
    {
        if is_template_file(&first) {
            options.template = Some(TemplateArg::File(first));
        } else {
            options.files.push(first);
        }
    }
    let files: Vec<PathBuf> = files.collect();
    // Screenshots and smoke runs never take a number (they stay Document1).
    let after_this_number = !files.is_empty()
        && options.files.is_empty()
        && options.template.is_some()
        && options.screenshot.is_none()
        && !options.ui_smoke;
    OtherWindows {
        files,
        after_this_number,
    }
}

/// The arguments that open `path` in a window of its own: `-- ABSOLUTE-PATH`, so a file
/// whose name starts with `-` is not read as an option.
pub fn new_window_args(path: &Path) -> Vec<OsString> {
    vec![
        "--".into(),
        crate::desktop::absolute_path(path).into_os_string(),
    ]
}

/// How long the other windows wait for this one to take its Document number before they
/// start anyway (a window that cannot draw never takes one).
pub const NUMBER_WAIT: Duration = Duration::from_secs(10);

/// Starts one new window (process) per file, in order. A file another window already shows
/// is brought to the front by that new process, which then exits.
///
/// Called before this window exists. When it shows a new document
/// ([`OtherWindows::after_this_number`]) the windows start from a background thread once it
/// has taken its Document number, at most [`NUMBER_WAIT`] later: started at once, a new
/// window from the second template could number itself first and leave this one, the
/// first template, as Document2. Otherwise they start at once, before this function
/// returns, since this process may exit straight away (its file is open elsewhere).
pub fn open_in_new_windows(others: &OtherWindows) {
    if others.files.is_empty() {
        return;
    }
    if !others.after_this_number {
        start_windows(&others.files);
        return;
    }
    let files = others.files.clone();
    let runtime = crate::paths::Paths::from_env().runtime_dir;
    let me = std::process::id();
    let started = std::thread::Builder::new()
        .name("other-windows".into())
        .spawn(move || {
            if !wait_for_untitled_number(&runtime, me, NUMBER_WAIT) {
                log::info!("this window took no Document number; opening the others anyway");
            }
            start_windows(&files);
        });
    if let Err(e) = started {
        log::warn!("could not wait for this window's Document number: {e}");
        start_windows(&others.files);
    }
}

fn start_windows(files: &[PathBuf]) {
    for path in files {
        if let Err(e) = crate::desktop::spawn_window(&new_window_args(path)) {
            log::warn!("could not open {} in a new window: {e}", path.display());
        }
    }
}

/// Whether the untitled-number register in `runtime` (written by
/// [`crate::instance::next_untitled_number`]: the last number, then the processes holding
/// one) lists process `pid`.
pub fn has_untitled_number(runtime: &Path, pid: u32) -> bool {
    let Ok(text) = std::fs::read_to_string(runtime.join(crate::instance::UNTITLED_FILE)) else {
        return false;
    };
    text.lines().nth(1).is_some_and(|holders| {
        holders
            .split_whitespace()
            .any(|p| p.parse::<u32>() == Ok(pid))
    })
}

/// Waits until process `pid` has taken an untitled Document number in `runtime`, for at
/// most `timeout`. Returns whether it did.
pub fn wait_for_untitled_number(runtime: &Path, pid: u32, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if has_untitled_number(runtime, pid) {
            return true;
        }
        let now = Instant::now();
        if now >= deadline {
            return false;
        }
        std::thread::sleep((deadline - now).min(Duration::from_millis(20)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Options and the files for other windows after [`split_startup_files`].
    fn split(args: &[&str]) -> (Options, Vec<PathBuf>) {
        let (o, others) = split_full(args);
        (o, others.files)
    }

    fn split_full(args: &[&str]) -> (Options, OtherWindows) {
        let mut o = run(args);
        let others = split_startup_files(&mut o);
        (o, others)
    }

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names.iter().map(PathBuf::from).collect()
    }

    fn template(name: &str) -> Option<TemplateArg> {
        Some(TemplateArg::File(PathBuf::from(name)))
    }

    #[test]
    fn a_template_first_among_several_files_is_kept() {
        // `AxentraWord memo.dotx first.docx` (Files with %F) used to open first.docx over the
        // new document from memo.dotx; now this window is that new document.
        let (o, others) = split(&["memo.dotx", "first.docx"]);
        assert_eq!(o.template, template("memo.dotx"));
        assert!(o.files.is_empty(), "{:?}", o.files);
        assert_eq!(others, paths(&["first.docx"]));
    }

    #[test]
    fn every_file_gets_one_window() {
        let (o, others) = split(&["a.docx", "memo.dotx", "b.docx", "Letter.DOTX"]);
        assert_eq!(o.template, None);
        assert_eq!(o.files, paths(&["a.docx"]));
        assert_eq!(others, paths(&["memo.dotx", "b.docx", "Letter.DOTX"]));

        // Only templates: the first here, each other one in its own window.
        let (o, others) = split(&["one.dotx", "two.dotx"]);
        assert_eq!(o.template, template("one.dotx"));
        assert!(o.files.is_empty());
        assert_eq!(others, paths(&["two.dotx"]));

        // A single file stays here, as before.
        let (o, others) = split(&["report.docx"]);
        assert_eq!(o.files, paths(&["report.docx"]));
        assert!(others.is_empty());
        let (o, others) = split(&["memo.dotx"]);
        assert_eq!(o.template, template("memo.dotx"));
        assert!(o.files.is_empty() && others.is_empty());

        // Nothing to share out.
        let (o, others) = split(&["--new"]);
        assert!(o.new && o.files.is_empty() && o.template.is_none() && others.is_empty());
    }

    #[test]
    fn a_document_named_twice_opens_once() {
        // `axentra-word second.docx second.docx` gave two "second" windows: the new window
        // started before this one had opened the file, so it found no window showing it.
        let (o, others) = split(&["second.docx", "second.docx"]);
        assert_eq!(o.files, paths(&["second.docx"]));
        assert!(others.is_empty(), "{others:?}");
        let (o, others) = split(&["memo.dotx", "second.docx", "./second.docx"]);
        assert_eq!(o.template, template("memo.dotx"));
        assert_eq!(others, paths(&["second.docx"]));
        // Other documents keep their order; the first mention wins.
        let (o, others) = split(&["a.docx", "b.docx", "a.docx", "c.txt", "b.docx"]);
        assert_eq!(o.files, paths(&["a.docx"]));
        assert_eq!(others, paths(&["b.docx", "c.txt"]));
        // Each mention of a template is a new document of its own, as in Word.
        let (o, others) = split(&["memo.dotx", "memo.dotx", "x.dotm", "x.dotm"]);
        assert_eq!(o.template, template("memo.dotx"));
        assert_eq!(others, paths(&["memo.dotx", "x.dotm", "x.dotm"]));
    }

    #[test]
    fn one_file_under_several_names_opens_once() {
        let dir = crate::test_support::temp_dir("cli-same-file");
        let real = dir.join("report.docx");
        std::fs::write(&real, b"PK").unwrap();
        let link = dir.join("link-to-report.docx");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let other = dir.join("other.docx");
        std::fs::write(&other, b"PK").unwrap();
        let dotted = dir.join(".").join("report.docx");
        let (o, others) = split(&[
            real.to_str().unwrap(),
            link.to_str().unwrap(),
            other.to_str().unwrap(),
            dotted.to_str().unwrap(),
        ]);
        assert_eq!(o.files, vec![real.clone()]);
        assert_eq!(others, vec![other]);
        // A missing file is still compared by its absolute path.
        let missing = dir.join("missing.docx");
        let (o, others) = split(&[
            missing.to_str().unwrap(),
            dir.join(".").join("missing.docx").to_str().unwrap(),
        ]);
        assert_eq!(o.files, vec![missing]);
        assert!(others.is_empty(), "{others:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_explicit_template_keeps_this_window() {
        use crate::command::TemplateKind;
        let (o, others) = split(&["--template", "single-spaced", "a.docx", "b.dotx"]);
        assert_eq!(
            o.template,
            Some(TemplateArg::BuiltIn(TemplateKind::SingleSpaced))
        );
        assert!(o.files.is_empty());
        assert_eq!(others, paths(&["a.docx", "b.dotx"]));
    }

    #[test]
    fn each_new_window_gets_one_file_and_takes_it_the_same_way() {
        let args = new_window_args(Path::new("memo.dotx"));
        assert_eq!(args.len(), 2);
        assert_eq!(args[0], "--");
        let file = PathBuf::from(&args[1]);
        assert!(
            file.is_absolute() && file.ends_with("memo.dotx"),
            "{file:?}"
        );
        // What the new process makes of those arguments: a new document from the template.
        let (o, others) = split(&[args[0].to_str().unwrap(), args[1].to_str().unwrap()]);
        assert_eq!(o.template, Some(TemplateArg::File(file)));
        assert!(o.files.is_empty() && others.is_empty());
        // A name that looks like an option is still a file.
        let args = new_window_args(Path::new("/docs/-draft.docx"));
        let (o, _) = split(&[args[0].to_str().unwrap(), args[1].to_str().unwrap()]);
        assert_eq!(o.files, paths(&["/docs/-draft.docx"]));
    }

    #[test]
    fn other_windows_wait_for_a_new_document_here_to_be_numbered() {
        // `memo.dotx two.dotx`: the window from two.dotx used to start before this one had
        // taken its number, and in about half the runs this one became Document2.
        let (_, others) = split_full(&["memo.dotx", "two.dotx"]);
        assert_eq!(others.files, paths(&["two.dotx"]));
        assert!(others.after_this_number);
        let (_, others) = split_full(&["memo.dotx", "first.docx"]);
        assert!(others.after_this_number);
        let (_, others) = split_full(&["--template", "blank", "a.docx"]);
        assert!(others.after_this_number);
        // This window opens a file: it takes no number, so nothing waits (and this process
        // may exit at once when the file is open elsewhere).
        let (_, others) = split_full(&["a.docx", "memo.dotx"]);
        assert!(!others.after_this_number);
        // Nothing to start, or a window that never numbers itself.
        let (_, others) = split_full(&["memo.dotx"]);
        assert!(!others.after_this_number);
        let (_, others) = split_full(&["--screenshot", "/tmp/x.png", "memo.dotx", "b.dotx"]);
        assert!(!others.after_this_number);
        let (_, others) = split_full(&["--ui-smoke", "memo.dotx", "b.dotx"]);
        assert!(!others.after_this_number);
        assert_eq!(others.files, paths(&["b.dotx"]));
    }

    #[test]
    fn the_wait_ends_when_this_window_takes_its_number() {
        let dir = crate::test_support::short_temp_dir("num");
        // This test process stands in for the window; the other id is above pid_max.
        let (me, other) = (std::process::id(), 4_194_312);
        assert!(!has_untitled_number(&dir, me));
        assert!(!wait_for_untitled_number(
            &dir,
            me,
            Duration::from_millis(60)
        ));
        // The register as the window itself writes it, a little later.
        let writer = {
            let dir = dir.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(80));
                crate::instance::next_untitled_in(&dir, me)
            })
        };
        let start = Instant::now();
        assert!(wait_for_untitled_number(&dir, me, Duration::from_secs(20)));
        assert!(start.elapsed() < Duration::from_secs(20));
        assert_eq!(writer.join().unwrap(), 1);
        assert!(has_untitled_number(&dir, me));
        assert!(!has_untitled_number(&dir, other));
        // Another window numbered after it: both are listed.
        assert_eq!(crate::instance::next_untitled_in(&dir, other), 2);
        assert!(has_untitled_number(&dir, me) && has_untitled_number(&dir, other));
        // A damaged register never matches.
        std::fs::write(dir.join(crate::instance::UNTITLED_FILE), me.to_string()).unwrap();
        assert!(!has_untitled_number(&dir, me));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn template_detection() {
        assert!(is_template_file(Path::new("/t/Memo.dotx")));
        assert!(is_template_file(Path::new("MEMO.DOTX")));
        assert!(!is_template_file(Path::new("memo.docx")));
        assert!(!is_template_file(Path::new("memo.docm")));
        assert!(!is_template_file(Path::new("dotx")));
        // A macro-enabled template double-clicked in Files also starts a new document.
        assert!(is_template_file(Path::new("/t/Memo.dotm")));
        assert!(is_template_file(Path::new("MEMO.DOTM")));
    }

    fn run(args: &[&str]) -> Options {
        match parse(args.iter().copied()) {
            Ok(Action::Run(o)) => *o,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn files_and_flags() {
        let o = run(&["a.docx", "--new", "--theme", "dark", "b.docx"]);
        assert_eq!(o.files, [PathBuf::from("a.docx"), PathBuf::from("b.docx")]);
        assert!(o.new);
        assert_eq!(o.theme, Some(ThemeMode::Dark));
        assert_eq!(o.frames, DEFAULT_FRAMES);
    }

    #[test]
    fn template_option() {
        use crate::command::TemplateKind;
        let o = run(&["--new", "--template", "single-spaced"]);
        assert_eq!(
            o.template,
            Some(TemplateArg::BuiltIn(TemplateKind::SingleSpaced))
        );
        let o = run(&["--template=/home/u/Letter.dotx"]);
        assert_eq!(
            o.template,
            Some(TemplateArg::File(PathBuf::from("/home/u/Letter.dotx")))
        );
        assert!(o.files.is_empty());
        assert_eq!(
            TemplateKind::parse(TemplateKind::SingleSpaced.cli_name()),
            Some(TemplateKind::SingleSpaced)
        );
    }

    #[test]
    fn screenshot_options() {
        let o = run(&[
            "--screenshot",
            "/tmp/x.png",
            "--frames=20",
            "--size",
            "1440x900",
            "--tab",
            "insert",
            "--context",
            "table,header",
        ]);
        assert_eq!(o.screenshot, Some(PathBuf::from("/tmp/x.png")));
        assert_eq!(o.frames, 20);
        assert_eq!(o.size, Some([1440.0, 900.0]));
        assert_eq!(o.tab, Some(TabId::Insert));
        assert!(o.context.table && o.context.header_footer && !o.context.picture);
    }

    #[test]
    fn qa_pages_and_dialogs() {
        let o = run(&[
            "--backstage",
            "print",
            "--dialog",
            "font",
            "--popup",
            "home.font.color",
        ]);
        assert_eq!(o.backstage, Some(BackstagePage::Print));
        assert_eq!(o.dialog, Some(DialogRequest::Font));
        assert_eq!(o.popup.as_deref(), Some("home.font.color"));
    }

    #[test]
    fn qa_script_flags() {
        let o = run(&[
            "--type-text",
            "Hello",
            "--run-commands=select-all;bold",
            "--exit-after-commands",
        ]);
        assert_eq!(o.type_text.as_deref(), Some("Hello"));
        assert_eq!(o.run_commands.as_deref(), Some("select-all;bold"));
        assert!(o.exit_after_commands);
        assert!(parse(["--run-commands", "no-such-step"]).is_err());
        let r = run(&["--qa-render", "sample", "/tmp/out"]);
        assert_eq!(
            r.qa_render,
            Some((PathBuf::from("sample"), PathBuf::from("/tmp/out")))
        );
        assert!(parse(["--qa-render", "sample"]).is_err());
        assert!(parse(["--type-text"]).is_err());
        assert!(usage().contains("--run-commands"));
    }

    #[test]
    fn double_dash_ends_options() {
        let o = run(&["--", "--weird-name.docx"]);
        assert_eq!(o.files, [PathBuf::from("--weird-name.docx")]);
    }

    #[test]
    fn errors_and_help() {
        assert_eq!(parse(["--help"]), Ok(Action::Help));
        assert_eq!(parse(["-V"]), Ok(Action::Version));
        assert!(parse(["--bogus"]).is_err());
        assert!(parse(["--theme"]).is_err());
        assert!(parse(["--theme", "purple"]).is_err());
        assert!(parse(["--frames", "0"]).is_err());
        assert!(parse(["--size", "huge"]).is_err());
        assert!(parse(["--size", "10x10"]).is_err());
        assert!(parse(["--context", "sofa"]).is_err());
        assert!(usage().contains("--screenshot"));
    }
}
