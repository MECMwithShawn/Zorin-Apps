//! Helpers shared by the app's tests: the unit tests, and the integration tests in
//! `app/tests/`, which include this file with `#[path]` (so it uses only std and libc).
//!
//! Scratch folders go in the build's own target folder, `<target>/tmp` (what Cargo calls
//! `CARGO_TARGET_TMPDIR`, so `CARGO_TARGET_DIR` and `--target-dir` are honoured), never in
//! the source tree. Each test process gets one folder there, removed when the process
//! exits; folders of test processes that were killed are removed by the next run. Set
//! `AXENTRA_WORD_KEEP_TEST_FILES=1` to keep them for a look.

#![allow(dead_code)]

use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, Once, PoisonError};

/// Keep the scratch folders (set to anything).
pub const KEEP_ENV: &str = "AXENTRA_WORD_KEEP_TEST_FILES";

/// Longest folder [`short_temp_dir`] hands out: Unix socket paths (`sun_path`) hold 107
/// bytes, and tests put sockets a few levels below it.
const SHORT_MAX: usize = 64;

/// The scratch folders of this process, removed when it exits.
static ROOTS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// A fresh, empty folder for one test.
pub fn temp_dir(name: &str) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let root = process_root(&scratch_base().join("axentra-word-tests"));
    fresh(root.join(format!("{name}-{}", NEXT.fetch_add(1, Ordering::Relaxed))))
}

/// A fresh folder with a short absolute path, for Unix sockets (whose path must stay under
/// 108 bytes): in the target folder when its path is short enough, else in the system's
/// temporary folder (`TMPDIR`, else `/tmp`).
pub fn short_temp_dir(tag: &str) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    // SAFETY: geteuid has no preconditions.
    let uid = unsafe { libc::geteuid() };
    let tail = format!("/{}/{tag}{n}", std::process::id());
    let candidates = [
        scratch_base().join("awt"),
        std::env::temp_dir().join(format!("awt-{uid}")),
        PathBuf::from(format!("/tmp/awt-{uid}")),
    ];
    for base in candidates {
        if let Some(base) = private_dir(&base)
            && base.as_os_str().len() + tail.len() <= SHORT_MAX
        {
            return fresh(process_root(&base).join(format!("{tag}{n}")));
        }
    }
    panic!("no folder with a path short enough for Unix sockets");
}

/// Every `.rs` file of the app (`app/src`) that is built outside tests, as (path, code),
/// with comments and `#[cfg(test)]` items blanked out; line numbers stay as they are.
/// Files of `#[cfg(test)] mod name;` modules are left out. `keep_strings`: string and
/// character literals are kept, else blanked too.
pub fn app_sources_without_tests(keep_strings: bool) -> Vec<(PathBuf, String)> {
    let mut files = Vec::new();
    let mut todo = vec![PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src")];
    while let Some(dir) = todo.pop() {
        for entry in std::fs::read_dir(&dir).expect("app sources").flatten() {
            let path = entry.path();
            if path.is_dir() {
                todo.push(path);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let code = std::fs::read_to_string(&path).expect("source");
                files.push((path, code));
            }
        }
    }
    // Test-only module files: `#[cfg(test)] mod x;` in `a/b.rs` is `a/b/x.rs` (or
    // `a/b/x/mod.rs`); in `lib.rs`, `main.rs` or `mod.rs` it is beside it.
    let mut test_only: Vec<PathBuf> = Vec::new();
    for (path, code) in &files {
        let blank = strip_literals_and_comments(code);
        let dir = match path.file_name().and_then(|n| n.to_str()) {
            Some("lib.rs" | "main.rs" | "mod.rs") => path.parent().unwrap().to_path_buf(),
            _ => path.with_extension(""),
        };
        let mut rest = blank.as_str();
        while let Some(at) = rest.find("#[cfg(test)]") {
            rest = &rest[at + "#[cfg(test)]".len()..];
            let item = rest.trim_start();
            let item = item.strip_prefix("pub(crate) ").unwrap_or(item);
            if let Some(decl) = item.strip_prefix("mod ")
                && let Some((name, _)) = decl.split_once(';')
                && name.trim().chars().all(|c| c.is_alphanumeric() || c == '_')
            {
                test_only.push(dir.join(format!("{}.rs", name.trim())));
                test_only.push(dir.join(name.trim()));
            }
        }
    }
    let mut out: Vec<(PathBuf, String)> = files
        .into_iter()
        .filter(|(p, _)| !test_only.iter().any(|t| p == t || p.starts_with(t)))
        .map(|(p, code)| {
            let code = strip_rust(&code, keep_strings);
            (p, code)
        })
        .collect();
    out.sort();
    out
}

/// `code` with literals and comments blanked (all items stay).
fn strip_literals_and_comments(code: &str) -> String {
    strip(code, false, false)
}

/// `code` with comments and `#[cfg(test)]` items (a `mod tests { ... }`, a function, a
/// statement) replaced by spaces, newlines kept. Literals are kept when `keep_strings`.
pub fn strip_rust(code: &str, keep_strings: bool) -> String {
    strip(code, keep_strings, true)
}

fn strip(code: &str, keep_strings: bool, drop_test_items: bool) -> String {
    let src: Vec<char> = code.chars().collect();
    // `blank`: comments and literals blanked (to find attributes and braces in);
    // `kept`: only comments blanked.
    let mut blank = src.clone();
    let mut kept = src.clone();
    let wipe = |v: &mut [char], from: usize, to: usize| {
        let to = to.min(v.len());
        for c in &mut v[from..to] {
            if *c != '\n' {
                *c = ' ';
            }
        }
    };
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    let mut i = 0;
    while i < src.len() {
        let c = src[i];
        let next = src.get(i + 1).copied();
        let end = if c == '/' && next == Some('/') {
            let end = (i..src.len())
                .find(|&j| src[j] == '\n')
                .unwrap_or(src.len());
            wipe(&mut kept, i, end);
            end
        } else if c == '/' && next == Some('*') {
            let (mut depth, mut j) = (1, i + 2);
            while j < src.len() && depth > 0 {
                if src[j] == '/' && src.get(j + 1) == Some(&'*') {
                    depth += 1;
                    j += 2;
                } else if src[j] == '*' && src.get(j + 1) == Some(&'/') {
                    depth -= 1;
                    j += 2;
                } else {
                    j += 1;
                }
            }
            wipe(&mut kept, i, j);
            j
        } else if let Some(end) = (c == 'r' || (c == 'b' && next == Some('r')))
            .then_some(())
            .filter(|()| i == 0 || !ident(src[i - 1]))
            .and_then(|()| raw_string_end(&src, i))
        {
            end
        } else if c == '"' {
            let mut j = i + 1;
            while j < src.len() && src[j] != '"' {
                j += if src[j] == '\\' { 2 } else { 1 };
            }
            j + 1
        } else if c == '\'' && next == Some('\\') {
            // A character literal with an escape ('\n', '\'', '\u{7b}').
            let mut j = i + 2;
            while j < src.len() && src[j] != '\'' {
                j += if src[j] == '\\' { 2 } else { 1 };
            }
            j + 1
        } else if c == '\'' && src.get(i + 2) == Some(&'\'') {
            // 'x' (a lifetime such as 'a or 'static has no closing quote).
            i + 3
        } else {
            i += 1;
            continue;
        };
        wipe(&mut blank, i, end);
        i = end;
    }
    // `#[cfg(test)]` items, found where literals and comments cannot fake them.
    let attr: Vec<char> = "#[cfg(test)]".chars().collect();
    let mut i = 0;
    while drop_test_items && i + attr.len() <= blank.len() {
        if blank[i..i + attr.len()] != attr[..] {
            i += 1;
            continue;
        }
        let mut depth = 0usize;
        let mut end = blank.len();
        for (j, &c) in blank.iter().enumerate().skip(i + attr.len()) {
            match c {
                ';' if depth == 0 => {
                    end = j + 1;
                    break;
                }
                '{' => depth += 1,
                '}' if depth <= 1 => {
                    end = j + 1;
                    break;
                }
                '}' => depth -= 1,
                _ => {}
            }
        }
        wipe(&mut blank, i, end);
        wipe(&mut kept, i, end);
        i = end;
    }
    let out = if keep_strings { kept } else { blank };
    out.into_iter().collect()
}

/// The end of a raw string literal (`r"..."`, `r#"..."#`, `br#"..."#`) starting at `i`.
fn raw_string_end(src: &[char], i: usize) -> Option<usize> {
    let mut j = i + if src[i] == 'b' { 2 } else { 1 };
    let mut hashes = 0;
    while src.get(j) == Some(&'#') {
        hashes += 1;
        j += 1;
    }
    if src.get(j) != Some(&'"') {
        return None;
    }
    j += 1;
    while j < src.len() {
        if src[j] == '"' && (1..=hashes).all(|h| src.get(j + h) == Some(&'#')) {
            return Some(j + 1 + hashes);
        }
        j += 1;
    }
    Some(src.len())
}

/// `<target>/tmp` of the test binary that is running (`<target>/<profile>/deps/<test>`),
/// else the system's temporary folder.
fn scratch_base() -> PathBuf {
    if let Some(dir) = option_env!("CARGO_TARGET_TMPDIR") {
        return PathBuf::from(dir);
    }
    std::env::current_exe()
        .ok()
        .and_then(|exe| {
            let deps = exe.parent()?;
            if deps.file_name()? != "deps" {
                return None;
            }
            Some(deps.parent()?.parent()?.join("tmp"))
        })
        .unwrap_or_else(std::env::temp_dir)
}

/// Make `path` a folder only this user can write to (it may sit in a shared `/tmp`) and
/// return its canonical path; `None` when that is not possible.
fn private_dir(path: &Path) -> Option<PathBuf> {
    match std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
    {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(_) => return None,
    }
    let meta = std::fs::symlink_metadata(path).ok()?;
    // SAFETY: geteuid has no preconditions.
    let mine = meta.uid() == unsafe { libc::geteuid() };
    if !meta.is_dir() || !mine || meta.mode() & 0o022 != 0 {
        return None;
    }
    std::fs::canonicalize(path).ok()
}

/// `<base>/<pid>`: this process's scratch folder under `base`. It is made on first use,
/// which also removes the folders of test processes that are gone, and removed when this
/// process exits.
fn process_root(base: &Path) -> PathBuf {
    static AT_EXIT: Once = Once::new();
    extern "C" fn remove_roots() {
        if std::env::var_os(KEEP_ENV).is_some() {
            return;
        }
        let roots = ROOTS.lock().unwrap_or_else(PoisonError::into_inner);
        for root in roots.iter() {
            let _ = std::fs::remove_dir_all(root);
        }
    }
    let root = base.join(std::process::id().to_string());
    let mut roots = ROOTS.lock().unwrap_or_else(PoisonError::into_inner);
    if !roots.contains(&root) {
        remove_stale(base);
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&root)
            .expect("create test folder");
        roots.push(root.clone());
        // SAFETY: registers a plain function that only removes folders.
        AT_EXIT.call_once(|| unsafe {
            libc::atexit(remove_roots);
        });
    }
    root
}

/// Remove `<base>/<pid>` folders whose process has ended (a test process that was killed
/// never ran its exit hook).
fn remove_stale(base: &Path) {
    let Ok(entries) = std::fs::read_dir(base) else {
        return;
    };
    for entry in entries.flatten() {
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<libc::pid_t>().ok())
            .filter(|&p| p > 0)
        else {
            continue;
        };
        // SAFETY: signal 0 only checks whether the process exists.
        let gone = unsafe { libc::kill(pid, 0) } != 0
            && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH);
        if gone {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

fn fresh(dir: PathBuf) -> PathBuf {
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create test folder");
    dir
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The suite used to write into the source tree (`target/app-test-tmp`, whatever
    /// `CARGO_TARGET_DIR` said) and never clean up: 395 MB after a few rounds.
    #[test]
    fn scratch_folders_are_in_the_builds_target_folder() {
        let exe = std::env::current_exe().unwrap();
        let target = exe.ancestors().nth(3).unwrap();
        let target = std::fs::canonicalize(target).unwrap();
        let dir = std::fs::canonicalize(temp_dir("where")).unwrap();
        assert!(
            dir.starts_with(target.join("tmp")),
            "{} is not in the build's target folder {}",
            dir.display(),
            target.display()
        );
        assert!(!dir.starts_with(std::fs::canonicalize(env!("CARGO_MANIFEST_DIR")).unwrap()));
        let short = short_temp_dir("w");
        assert!(short.as_os_str().len() <= SHORT_MAX, "{}", short.display());
    }

    #[test]
    fn folders_of_ended_test_processes_are_removed() {
        let base = temp_dir("stale-base");
        let dead = base.join((i32::MAX - 3).to_string());
        std::fs::create_dir_all(dead.join("left/over")).unwrap();
        let live = base.join("1"); // pid 1 runs
        std::fs::create_dir_all(&live).unwrap();
        let other = base.join("notes");
        std::fs::create_dir_all(&other).unwrap();
        let mine = process_root(&base);
        assert!(!dead.exists(), "a killed test process's folder is removed");
        assert!(live.is_dir() && other.is_dir() && mine.is_dir());
    }

    /// The folders go when the test process exits (checked in a child test process).
    #[test]
    fn scratch_folders_are_removed_when_the_tests_end() {
        const CHILD: &str = "AXENTRA_WORD_TEST_SUPPORT_CHILD";
        if let Ok(out) = std::env::var(CHILD) {
            let dirs = [temp_dir("child-a"), short_temp_dir("c")];
            for d in &dirs {
                std::fs::write(d.join("file"), b"x").unwrap();
            }
            let list: Vec<String> = dirs.iter().map(|d| d.display().to_string()).collect();
            std::fs::write(out, list.join("\n")).unwrap();
            return;
        }
        let report = temp_dir("child-report").join("dirs");
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "test_support::tests::scratch_folders_are_removed_when_the_tests_end",
                "--exact",
                "--test-threads=1",
            ])
            .env(CHILD, &report)
            .env_remove(KEEP_ENV)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
        let text = std::fs::read_to_string(&report).unwrap();
        let dirs: Vec<&str> = text.lines().collect();
        assert_eq!(dirs.len(), 2, "{text}");
        for d in dirs {
            // The child's whole per-process folder went, not only the test's own.
            let root = Path::new(d).parent().unwrap();
            assert!(!root.exists(), "{} was left behind", root.display());
        }
    }

    #[test]
    fn test_code_comments_and_literals_are_blanked() {
        let code = "fn a() { run(\"x\"); } // Command::new(\"y\")\n\
                    #[cfg(test)]\nmod tests {\n    fn b() { Command::new(\"dbus-daemon\"); let c = '{'; }\n}\n\
                    /* Command::new(\"z\") */ fn c() { let s = r#\"#[cfg(test)] {\"#; }\n\
                    #[cfg(test)]\nuse std::fmt;\nfn d<'a>(x: &'a str) { let b = b'}'; }\n";
        let kept = strip_rust(code, true);
        assert_eq!(kept.lines().count(), code.lines().count(), "{kept}");
        assert!(kept.contains("run(\"x\")"), "{kept}");
        assert!(!kept.contains("\"y\"") && !kept.contains("\"z\""), "{kept}");
        assert!(
            !kept.contains("dbus-daemon") && !kept.contains("mod tests"),
            "{kept}"
        );
        assert!(
            kept.contains("fn c()") && kept.contains("r#\"#[cfg(test)] {\"#"),
            "{kept}"
        );
        assert!(!kept.contains("use std::fmt"), "{kept}");
        assert!(
            kept.contains("fn d<'a>(x: &'a str) { let b = b'}'; }"),
            "{kept}"
        );
        let blank = strip_rust(code, false);
        assert!(
            blank.contains("run(") && !blank.contains("\"x\""),
            "{blank}"
        );
    }
}
