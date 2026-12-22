use serde::Serialize;
#[cfg(windows)]
use std::os::windows::{fs::MetadataExt, process::CommandExt};
use std::{
    collections::HashSet,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};

pub type Result<T> = std::result::Result<T, String>;
const LIMIT: u64 = 20 * 1024 * 1024 * 1024;
const MAX_ENTRIES: usize = 100_000;
const MAX_LOG: u64 = 32 * 1024 * 1024;

#[derive(Clone, Debug, Serialize)]
pub struct Entry {
    pub path: String,
    pub size: u64,
    pub packed: u64,
    pub directory: bool,
    pub encrypted: bool,
    pub modified: String,
}
#[derive(Clone, Serialize)]
pub struct Job {
    pub id: String,
    pub running: bool,
    pub phase: String,
    pub message: String,
    pub completed: u64,
    pub total: u64,
    pub result: serde_json::Value,
}
impl Default for Job {
    fn default() -> Self {
        Self {
            id: String::new(),
            running: false,
            phase: "idle".into(),
            message: "Ready".into(),
            completed: 0,
            total: 0,
            result: serde_json::Value::Null,
        }
    }
}
pub struct State {
    pub job: Mutex<Job>,
    pub cancel: AtomicBool,
    pub archive: Mutex<Option<PathBuf>>,
    pub sources: Mutex<Vec<PathBuf>>,
    pub output: Mutex<Option<PathBuf>>,
}
impl State {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            job: Mutex::new(Job::default()),
            cancel: AtomicBool::new(false),
            archive: Mutex::new(None),
            sources: Mutex::new(vec![]),
            output: Mutex::new(None),
        })
    }
    pub fn begin(
        self: &Arc<Self>,
        label: &str,
        f: impl FnOnce(Arc<Self>) -> Result<serde_json::Value> + Send + 'static,
    ) -> Result<()> {
        let mut job = self.job.lock().unwrap();
        if job.running {
            return Err("An operation is already running.".into());
        }
        self.cancel.store(false, Ordering::SeqCst);
        *job = Job {
            id: uuid::Uuid::new_v4().to_string(),
            running: true,
            phase: "working".into(),
            message: label.into(),
            ..Job::default()
        };
        let s = self.clone();
        thread::spawn(move || {
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(s.clone())));
            let outcome =
                outcome.unwrap_or_else(|_| Err("The operation stopped unexpectedly.".into()));
            let mut j = s.job.lock().unwrap();
            j.running = false;
            match outcome {
                Ok(value) => {
                    j.phase = "done".into();
                    j.message = "Complete".into();
                    j.result = value;
                }
                Err(e) => {
                    j.phase = if s.cancel.load(Ordering::SeqCst) {
                        "cancelled"
                    } else {
                        "error"
                    }
                    .into();
                    j.message = e;
                }
            }
        });
        Ok(())
    }
    pub fn progress(&self, message: &str, completed: u64, total: u64) {
        let mut j = self.job.lock().unwrap();
        j.message = message.into();
        j.completed = completed;
        j.total = total;
    }
    fn check(&self) -> Result<()> {
        if self.cancel.load(Ordering::SeqCst) {
            Err("Cancelled. Temporary output was removed.".into())
        } else {
            Ok(())
        }
    }
}

#[cfg(all(windows, not(test)))]
pub fn engine_path() -> PathBuf {
    std::env::current_exe()
        .unwrap()
        .parent()
        .unwrap()
        .join("engine/7z.exe")
}
#[cfg(all(windows, test))]
pub fn engine_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("vendor/7zip/7z.exe")
}
#[cfg(target_os = "linux")]
pub fn engine_path() -> PathBuf {
    let bundled = std::env::current_exe().ok().and_then(|p| p.parent().map(|p|p.join("engine/7zz")));
    // A development build uses the copy in the source tree; an installed one only its own.
    #[cfg(any(test, debug_assertions))]
    return bundled.filter(|p|p.is_file()).unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("vendor/7zip-linux/7zz"));
    #[cfg(not(any(test, debug_assertions)))]
    bundled.unwrap_or_else(|| PathBuf::from("engine/7zz"))
}
fn command() -> Result<Command> {
    let exe = engine_path();
    if !exe.is_file() { return Err("The bundled 7-Zip engine is missing. Reinstall Axentra Archive.".into()); }
    #[cfg(windows)]
    if !exe.with_file_name("7z.dll").is_file() { return Err("The bundled 7-Zip library is missing.".into()); }
    let mut c = Command::new(exe);
    #[cfg(windows)]
    c.creation_flags(0x08000000);
    c.stdin(Stdio::null());
    Ok(c)
}
fn is_link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)] { meta.file_attributes() & 0x400 != 0 }
    #[cfg(not(windows))] { meta.file_type().is_symlink() }
}
fn password_arg(password: &str) -> Result<String> {
    if password.contains(['\0', '\r', '\n']) {
        return Err("Passwords cannot contain line breaks or NUL characters.".into());
    }
    // Supplying -p with no value prevents a blocking prompt because stdin is closed.
    Ok(format!("-p{password}"))
}
fn err_text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .chars()
        .take(2200)
        .collect::<String>()
        .replace('\0', "")
}

// Drain both pipes concurrently. Cap diagnostics and listings to avoid unbounded memory use.
pub fn run(args: &[String], cwd: Option<&Path>, state: &State) -> Result<Vec<u8>> {
    run_command(command()?, "7-Zip", args, cwd, state)
}

pub fn rar_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("AXENTRA_RAR_EXE") {
        let path = PathBuf::from(path);
        return (path.is_absolute() && path.is_file()).then_some(path);
    }
    #[cfg(not(windows))]
    return ["/usr/bin/rar", "/usr/local/bin/rar"].into_iter().map(PathBuf::from).find(|p|p.is_file());
    #[cfg(windows)]
    ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"]
        .into_iter()
        .filter_map(std::env::var_os)
        .map(|root| PathBuf::from(root).join("WinRAR/Rar.exe"))
        .find(|path| path.is_file())
}

fn rar_command() -> Result<Command> {
    let path = rar_path().ok_or(
        "Install a separately licensed RAR command-line writer to create RAR archives. ZIP, 7z and RAR extraction remain available.",
    )?;
    let mut cmd = Command::new(path);
    #[cfg(windows)]
    cmd.creation_flags(0x08000000);
    cmd.stdin(Stdio::null())
        .env_remove("RARINISWITCHES");
    Ok(cmd)
}

fn run_command(
    mut cmd: Command,
    engine: &str,
    args: &[String],
    cwd: Option<&Path>,
    state: &State,
) -> Result<Vec<u8>> {
    state.check()?;
    cmd.args(args).stdout(Stdio::piped()).stderr(Stdio::piped());
    if let Some(p) = cwd {
        cmd.current_dir(p);
    }
    let mut child = cmd.spawn().map_err(|e| e.to_string())?;
    let out = child.stdout.take().unwrap();
    let err = child.stderr.take().unwrap();
    let reader = thread::spawn(move || {
        let mut b = vec![];
        let r = out.take(MAX_LOG + 1).read_to_end(&mut b);
        (r, b)
    });
    let errors = thread::spawn(move || {
        let mut b = vec![];
        let r = err.take(MAX_LOG + 1).read_to_end(&mut b);
        (r, b)
    });
    let status = loop {
        if state.cancel.load(Ordering::SeqCst) {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) => thread::sleep(Duration::from_millis(50)),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e.to_string());
            }
        }
    };
    let (ro, out) = reader.join().map_err(|_| "Engine output reader stopped")?;
    let (re, err) = errors.join().map_err(|_| "Engine error reader stopped")?;
    state.check()?;
    ro.map_err(|e| e.to_string())?;
    re.map_err(|e| e.to_string())?;
    if out.len() as u64 > MAX_LOG || err.len() as u64 > MAX_LOG {
        return Err("The archive listing or diagnostics exceeded the 32 MiB limit.".into());
    }
    if !status.unwrap().success() {
        return Err(format!(
            "{engine} could not complete the operation. Check the password and archive.\n{}\n{}",
            err_text(&err),
            err_text(&out)
        ));
    }
    Ok(out)
}

pub fn list(path: &Path, password: &str, s: &State) -> Result<Vec<Entry>> {
    let args = vec![
        "l".into(),
        "-slt".into(),
        "-ba".into(),
        "-sccUTF-8".into(),
        password_arg(password)?,
        "--".into(),
        path.to_string_lossy().into_owned(),
    ];
    let bytes = run(&args, None, s)?;
    parse_listing(std::str::from_utf8(&bytes).map_err(|_| "Archive names are not valid UTF-8")?)
}
fn parse_listing(text: &str) -> Result<Vec<Entry>> {
    let text = text.replace("\r\n", "\n");
    let mut entries = vec![];
    for block in text.split("\n\n") {
        let mut fields = std::collections::HashMap::new();
        for line in block.lines() {
            if let Some((k, v)) = line.split_once(" = ") {
                if fields.insert(k, v).is_some() {
                    return Err("Ambiguous archive entry metadata.".into());
                }
            }
        }
        let Some(path) = fields.get("Path") else {
            continue;
        };
        let attrs = fields.get("Attributes").copied().unwrap_or("");
        let directory = fields.get("Folder") == Some(&"+") || attrs.starts_with('D');
        if ["Symbolic Link", "Hard Link", "Copy Link"]
            .iter()
            .any(|key| fields.get(key).is_some_and(|value| !value.is_empty()))
            || fields.get("Alternate Stream") == Some(&"+")
            || attrs.contains('L')
            || attrs.split_whitespace().any(|p| p.starts_with('l'))
        {
            return Err("Archives containing symbolic or hard links are not supported.".into());
        }
        let size = fields
            .get("Size")
            .filter(|s| !s.is_empty())
            .map(|v| v.parse::<u64>().map_err(|_| "Invalid entry size"))
            .transpose()?
            .unwrap_or(0);
        entries.push(Entry {
            path: (*path).into(),
            size,
            packed: fields
                .get("Packed Size")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0),
            directory,
            encrypted: fields.get("Encrypted") == Some(&"+"),
            modified: fields.get("Modified").copied().unwrap_or("").into(),
        });
        if entries.len() > MAX_ENTRIES {
            return Err("This version supports up to 100,000 entries per archive.".into());
        }
    }
    Ok(entries)
}

pub fn safe_relative(name: &str) -> Result<PathBuf> {
    let normalized = name.replace('\\', "/");
    if normalized.is_empty()
        || normalized.starts_with('/')
        || normalized.contains([':', '\0', '\r', '\n'])
    {
        return Err(format!("Unsafe entry name: {name:?}"));
    }
    let mut result = PathBuf::new();
    for component in normalized.split('/') {
        if component.is_empty()
            || component == "."
            || component == ".."
            || component.ends_with([' ', '.'])
            || component.chars().any(|c| c < ' ' || "<>\"|?*".contains(c))
        {
            return Err(format!("Unsafe entry name: {name:?}"));
        }
        let stem = component.split('.').next().unwrap().to_uppercase();
        if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem.as_str())
            || (stem.starts_with("COM") || stem.starts_with("LPT"))
                && stem.chars().count() == 4
                && "123456789¹²³".contains(stem.chars().last().unwrap())
        {
            return Err(format!("Reserved Windows file name: {name:?}"));
        }
        result.push(component);
    }
    Ok(result)
}
fn ensure_plain_ancestors(path: &Path) -> Result<()> {
    for p in path.ancestors() {
        if let Ok(m) = fs::symlink_metadata(p) {
            if is_link(&m) {
                return Err("Choose a destination without symbolic links or junctions.".into());
            }
        }
    }
    Ok(())
}
struct Cleanup {
    path: PathBuf,
    keep: bool,
    directory: bool,
}
impl Drop for Cleanup {
    fn drop(&mut self) {
        if !self.keep {
            if self.directory {
                let _ = fs::remove_dir_all(&self.path);
            } else {
                let _ = fs::remove_file(&self.path);
            }
        }
    }
}

#[cfg(windows)]
fn publish_new(from: &Path, to: &Path) -> Result<()> {
    // No MOVEFILE_REPLACE_EXISTING: refuse a target created after our preflight.
    #[link(name = "kernel32")]
    extern "system" {
        fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
    }
    use std::os::windows::ffi::OsStrExt;
    let from: Vec<u16> = from.as_os_str().encode_wide().chain(Some(0)).collect();
    let to: Vec<u16> = to.as_os_str().encode_wide().chain(Some(0)).collect();
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), 0) } == 0 {
        return Err(format!(
            "Could not save the output without overwriting: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn publish_new(from: &Path, to: &Path) -> Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let from = std::ffi::CString::new(from.as_os_str().as_bytes()).map_err(|e|e.to_string())?;
    let to = std::ffi::CString::new(to.as_os_str().as_bytes()).map_err(|e|e.to_string())?;
    // Atomic no-clobber publication also works for directories and rejects races.
    let result = unsafe { libc::renameat2(libc::AT_FDCWD, from.as_ptr(), libc::AT_FDCWD, to.as_ptr(), libc::RENAME_NOREPLACE) };
    if result != 0 { return Err(format!("Could not save without overwriting: {}", std::io::Error::last_os_error())); }
    Ok(())
}

pub fn extract(
    archive: &Path,
    destination: &Path,
    password: &str,
    selected: &[String],
    s: &State,
) -> Result<serde_json::Value> {
    let entries = list(archive, password, s)?;
    let selected_folders: Vec<_> = entries
        .iter()
        .filter(|e| e.directory && selected.contains(&e.path))
        .map(|e| format!("{}/", e.path.replace('\\', "/")))
        .collect();
    let entries: Vec<_> = entries
        .into_iter()
        .filter(|e| {
            selected.is_empty()
                || selected.contains(&e.path)
                || selected_folders
                    .iter()
                    .any(|prefix| e.path.replace('\\', "/").starts_with(prefix))
        })
        .collect();
    if entries.is_empty() {
        return Err("There are no matching entries to extract.".into());
    }
    let mut seen = HashSet::new();
    let mut total = 0u64;
    for e in &entries {
        let rel = safe_relative(&e.path)?;
        if !seen.insert(rel.to_string_lossy().to_lowercase()) {
            return Err("Duplicate or case-colliding archive paths are not supported.".into());
        }
        total = total.checked_add(e.size).ok_or("Invalid archive size")?;
        if total > LIMIT {
            return Err("This version extracts up to 20 GiB per operation.".into());
        }
    }
    ensure_plain_ancestors(destination)?;
    let root = destination.join(format!(".axentra-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&root).map_err(|e| e.to_string())?;
    let mut cleanup = Cleanup {
        path: root.clone(),
        keep: false,
        directory: true,
    };
    let mut done = 0u64;
    for (index, e) in entries.iter().enumerate() {
        s.check()?;
        s.progress(
            &format!("Extracting {} ({}/{})", e.path, index + 1, entries.len()),
            done,
            total,
        );
        let path = root.join(safe_relative(&e.path)?);
        if e.directory {
            fs::create_dir_all(&path).map_err(|e| e.to_string())?;
            continue;
        }
        fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
        // Stream one literal entry into a file we create ourselves. The engine never
        // writes paths or links, and archive metadata is not applied to the filesystem.
        let mut output = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|e| e.to_string())?;
        let mut cmd = command()?;
        cmd.args(["x", "-so", "-spd", "-sccUTF-8", "-bd", "-y"])
            .arg(password_arg(password)?)
            .arg(format!("-i!{}", e.path))
            .arg("--")
            .arg(archive)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| e.to_string())?;
        let mut pipe = child.stdout.take().unwrap();
        let err = child.stderr.take().unwrap();
        let expected = e.size;
        let writer = thread::spawn(move || -> Result<u64> {
            let mut count = 0u64;
            let mut buf = [0u8; 65536];
            loop {
                let n = pipe.read(&mut buf).map_err(|e| e.to_string())?;
                if n == 0 {
                    break;
                }
                count += n as u64;
                if count > expected {
                    return Err("The extracted entry exceeds its declared size.".into());
                }
                output.write_all(&buf[..n]).map_err(|e| e.to_string())?;
            }
            if count != expected {
                return Err("The extracted size does not match the archive listing.".into());
            }
            output.sync_all().map_err(|e| e.to_string())?;
            Ok(count)
        });
        let errors = thread::spawn(move || {
            let mut b = vec![];
            let _ = err.take(65536).read_to_end(&mut b);
            b
        });
        let mut failure = None;
        let status = loop {
            if s.cancel.load(Ordering::SeqCst) {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            match child.try_wait() {
                Ok(Some(c)) => break Some(c),
                Ok(None) => thread::sleep(Duration::from_millis(30)),
                Err(e) => {
                    failure = Some(e.to_string());
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
            }
        };
        let copied = writer.join().map_err(|_| "Extraction writer stopped")?;
        let errors = errors
            .join()
            .map_err(|_| "Extraction diagnostics stopped")?;
        s.check()?;
        if let Some(e) = failure {
            return Err(e);
        }
        if !status.unwrap().success() {
            return Err(format!(
                "Extraction failed. Check the password or archive.\n{}",
                err_text(&errors)
            ));
        }
        done += copied?;
    }
    s.check()?;
    // Rename the private staging folder only on success. Existing destinations are
    // never merged or replaced, including a destination created after preflight.
    let stem = archive.file_stem().unwrap_or_default().to_string_lossy();
    let folder = if safe_relative(&stem).is_ok() {
        stem.into_owned()
    } else {
        "Extracted archive".into()
    };
    let mut final_path = destination.join(&folder);
    let mut n = 2;
    while final_path.exists() {
        final_path = destination.join(format!("{folder} ({n})"));
        n += 1;
    }
    publish_new(&root, &final_path)?;
    cleanup.keep = true;
    *s.output.lock().unwrap() = Some(final_path.clone());
    s.progress("Extraction complete", total, total);
    Ok(serde_json::json!({"kind":"extract","path":final_path,"entries":entries.len()}))
}

pub fn create(
    sources: &[PathBuf],
    output: &Path,
    format: &str,
    level: u8,
    password: &str,
    s: &State,
) -> Result<serde_json::Value> {
    if sources.is_empty() {
        return Err("Choose files or a folder first.".into());
    }
    if !["zip", "7z", "rar"].contains(&format) || ![0, 1, 3, 5, 7, 9].contains(&level) {
        return Err("Invalid archive format or compression level.".into());
    }
    if output.exists() {
        return Err("That archive already exists. Choose a new filename.".into());
    }
    let sources: Vec<PathBuf> = sources
        .iter()
        .map(|p| p.canonicalize().map_err(|e| e.to_string()))
        .collect::<Result<_>>()?;
    let parent = output
        .parent()
        .ok_or("Choose an output folder")?
        .canonicalize()
        .map_err(|e| e.to_string())?;
    let cwd = sources[0].parent().ok_or("Cannot archive a drive root")?;
    let mut names = vec![];
    for source in &sources {
        if source.parent() != Some(cwd) {
            return Err("Choose files from one folder, or archive their parent folder.".into());
        }
        if source.is_dir() && parent.starts_with(source) {
            return Err("Save the archive outside the source folder.".into());
        }
        check_source(source, s)?;
        // Prefix prevents an @filename source from becoming a 7-Zip response file.
        names.push(format!(
            ".{}{}",
            std::path::MAIN_SEPARATOR,
            source
                .file_name()
                .ok_or("Invalid source name")?
                .to_string_lossy()
        ));
    }
    let temp = parent.join(format!(".axentra-{}.{}", uuid::Uuid::new_v4(), format));
    let cleanup = Cleanup {
        path: temp.clone(),
        keep: false,
        directory: false,
    };
    // Validate passwords even when the RAR branch uses a different switch.
    let pass_arg = password_arg(password)?;
    let mut args = if format == "rar" {
        let rar_level = match level {
            0 => 0,
            1 => 1,
            3 => 2,
            5 => 3,
            7 => 4,
            _ => 5,
        };
        vec![
            "a".into(),
            "-cfg-".into(),
            "-@".into(),
            "-ma5".into(),
            format!("-m{rar_level}"),
            "-md32m".into(),
            "-mt2".into(),
            "-s-".into(),
            "-scfr".into(),
            "-idq".into(),
            "-y".into(),
        ]
    } else {
        vec![
            "a".into(),
            format!("-t{format}"),
            format!("-mx={level}"),
            "-mmt=2".into(),
            "-sse".into(),
            "-spd".into(),
            "-bd".into(),
            "-bb0".into(),
            "-y".into(),
            "-sccUTF-8".into(),
        ]
    };
    if format == "rar" && !password.is_empty() {
        if password.encode_utf16().count() > 127 {
            return Err("RAR passwords must be at most 127 UTF-16 characters.".into());
        }
        args.push(format!("-hp{password}"));
    }
    if format != "rar" && !password.is_empty() {
        args.push(pass_arg);
        args.push(
            if format == "7z" {
                "-mhe=on"
            } else {
                "-mem=AES256"
            }
            .into(),
        );
    }
    args.push("--".into());
    args.push(temp.to_string_lossy().into_owned());
    args.extend(names);
    s.progress("Compressing files…", 0, 0);
    if format == "rar" {
        run_command(rar_command()?, "RAR", &args, Some(cwd), s)?;
    } else {
        run(&args, Some(cwd), s)?;
    }
    s.check()?;
    s.progress("Verifying the new archive…", 0, 0);
    test(&temp, password, s)?;
    s.check()?;
    let entries = list(&temp, password, s)?;
    s.check()?;
    publish_new(&temp, output)?;
    drop(cleanup);
    *s.archive.lock().unwrap() = Some(output.to_owned());
    *s.output.lock().unwrap() = Some(parent);
    Ok(
        serde_json::json!({"kind":"create","path":output,"entries":entries,"bytes":fs::metadata(output).map(|m|m.len()).unwrap_or(0)}),
    )
}
fn check_source(path: &Path, s: &State) -> Result<()> {
    s.check()?;
    let meta = fs::symlink_metadata(path).map_err(|e| e.to_string())?;
    if is_link(&meta) {
        return Err(format!(
            "Source contains a link or junction: {}",
            path.display()
        ));
    }
    if meta.is_dir() {
        for e in fs::read_dir(path).map_err(|e| e.to_string())? {
            check_source(&e.map_err(|e| e.to_string())?.path(), s)?;
        }
    }
    Ok(())
}
pub fn test(path: &Path, password: &str, s: &State) -> Result<()> {
    run(
        &[
            "t".into(),
            "-bd".into(),
            "-bb0".into(),
            "-sccUTF-8".into(),
            password_arg(password)?,
            "--".into(),
            path.to_string_lossy().into_owned(),
        ],
        None,
        s,
    )
    .map(|_| ())
}

#[cfg(test)]
#[path = "engine_tests.rs"]
mod integration_tests;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_windows_escape_paths() {
        for p in [
            "../escape",
            "a/../../b",
            "C:\\evil",
            "\\\\server\\share",
            "/etc/passwd",
            "file:stream",
            "NUL.txt",
            "x/COM1",
            "a.",
            "a ",
            "a//b",
            "a\nb",
            "folder/../file",
            "foo?bar",
            "LPT².log",
        ] {
            assert!(safe_relative(p).is_err(), "{p}");
        }
        assert_eq!(
            safe_relative("normal\\résumé.txt").unwrap(),
            PathBuf::from("normal/résumé.txt")
        );
    }
    #[test]
    fn parses_real_listing_and_rejects_links() {
        let e=parse_listing("Path = docs\\a.txt\r\nSize = 42\r\nPacked Size = 20\r\nAttributes = A\r\nEncrypted = +\r\n\r\nPath = empty\r\nFolder = +\r\nSize = 0\r\n").unwrap();
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].size, 42);
        assert!(e[0].encrypted);
        assert!(e[1].directory);
        assert!(parse_listing("Path = link\nSize = 0\nSymbolic Link = ../../target\n").is_err());
        assert!(parse_listing("Path = a\nPath = b\nSize = 0\n").is_err());
    }
}
