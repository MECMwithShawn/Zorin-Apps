//! Disposable folders for tests (std only).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// A uniquely named folder, removed on drop.
pub(crate) struct TempDir {
    path: PathBuf,
}

/// Where test folders go: `TMPDIR` when it is set, otherwise Cargo's `<target>/tmp` (the
/// folder integration tests get as `CARGO_TARGET_TMPDIR`), so tests write inside the build
/// tree rather than the shared system temporary folder.
fn base_dir() -> PathBuf {
    if std::env::var_os("TMPDIR").is_some_and(|v| !v.is_empty()) {
        return std::env::temp_dir();
    }
    // Unit-test binaries live in <target>/<profile>/deps/.
    let target = std::env::current_exe().ok().and_then(|exe| {
        let deps = exe.parent()?;
        if deps.file_name()? != "deps" {
            return None;
        }
        Some(deps.parent()?.parent()?.join("tmp"))
    });
    target.unwrap_or_else(std::env::temp_dir)
}

impl TempDir {
    pub(crate) fn new(label: &str) -> TempDir {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        let path = base_dir().join(format!(
            "aw-spell-{label}-{}-{nanos:x}-{unique}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create test folder");
        TempDir { path }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}
