//! Output that never ends the program, and the stderr logger.
//!
//! `println!` and `eprintln!` panic when the write fails: a pipe whose reader went away
//! (`AxentraWord --screenshot x.png | head -1`), a closed terminal, a closed descriptor.
//! A panic there ended the QA modes (`--screenshot`, `--run-commands`) with exit code 101
//! before they saved anything, and ended a window at its first log line. Everything the
//! app prints goes through [`write_stdout`] / [`write_stderr`] (or the [`out!`] and
//! [`err!`] macros) instead, which drop text that cannot be written. The library and
//! the binary deny `clippy::print_stdout` and `clippy::print_stderr` outside tests.

use std::io::Write as _;

/// Write to stdout and flush, dropping the text when that fails.
pub fn write_stdout(text: &str) {
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(text.as_bytes()).and_then(|()| out.flush());
}

/// Write to stderr, dropping the text when that fails.
pub fn write_stderr(text: &str) {
    let _ = std::io::stderr().lock().write_all(text.as_bytes());
}

/// `println!` that never panics: a line on stdout, dropped when it cannot be written.
macro_rules! out {
    ($($arg:tt)*) => {
        $crate::stdio::write_stdout(&format!("{}\n", format_args!($($arg)*)))
    };
}

/// `eprintln!` that never panics: a line on stderr, dropped when it cannot be written.
macro_rules! err {
    ($($arg:tt)*) => {
        $crate::stdio::write_stderr(&format!("{}\n", format_args!($($arg)*)))
    };
}

pub(crate) use {err, out};

/// Minimal stderr logger; level from `AXENTRA_WORD_LOG` ([`crate::identity::LOG_ENV`],
/// default `warn`). Each record is written whole in one call, and a record that cannot be
/// written is dropped.
struct Logger(log::LevelFilter);

impl log::Log for Logger {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= self.0
            && (m.target().starts_with("axentra_word") || m.level() <= log::Level::Warn)
    }

    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            write_stderr(&format_record(record));
        }
    }

    fn flush(&self) {}
}

/// `[WARN target] message` and a newline.
pub fn format_record(record: &log::Record) -> String {
    format!(
        "[{} {}] {}\n",
        record.level(),
        record.target(),
        record.args()
    )
}

/// Install the stderr logger (once; later calls do nothing).
pub fn init_logging() {
    let level = std::env::var(crate::identity::LOG_ENV)
        .ok()
        .and_then(|v| v.parse::<log::LevelFilter>().ok())
        .unwrap_or(log::LevelFilter::Warn);
    if log::set_boxed_logger(Box::new(Logger(level))).is_ok() {
        log::set_max_level(level);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::FromRawFd as _;
    use std::process::{Command, Stdio};

    const CHILD_ENV: &str = "AXENTRA_WORD_STDIO_CHILD";

    /// A pipe whose read end is already closed: every write to it fails with EPIPE.
    fn closed_pipe() -> Stdio {
        let mut fds = [0; 2];
        // SAFETY: pipe fills `fds`; the read end is closed at once and the write end is
        // handed to the child (and owned by the Stdio).
        unsafe {
            assert_eq!(libc::pipe(fds.as_mut_ptr()), 0);
            libc::close(fds[0]);
            Stdio::from(std::os::fd::OwnedFd::from_raw_fd(fds[1]))
        }
    }

    /// Make fd 1 and fd 2 pipes nobody reads, as `--screenshot x.png | true` leaves them.
    fn close_stdout_and_stderr() {
        // SAFETY: fds 1 and 2 become the write end of a pipe whose read end is closed.
        unsafe {
            let mut fds = [0; 2];
            assert_eq!(libc::pipe(fds.as_mut_ptr()), 0);
            libc::close(fds[0]);
            libc::dup2(fds[1], 1);
            libc::dup2(fds[1], 2);
            libc::close(fds[1]);
        }
    }

    fn run_child(test: &str, mode: &str, stdout: Stdio, stderr: Stdio) -> std::process::Output {
        Command::new(std::env::current_exe().unwrap())
            .args([test, "--exact", "--nocapture", "--test-threads=1"])
            .env(CHILD_ENV, mode)
            .stdin(Stdio::null())
            .stdout(stdout)
            .stderr(stderr)
            .output()
            .expect("child test process")
    }

    /// The QA modes print a line per step ("qa: Bold", "qa: save ...: ok", "screenshot
    /// 1200x800 -> ..."). With stdout and stderr on a closed pipe each of those used to
    /// panic, so `--run-commands` stopped (exit code 101) before its save step.
    #[test]
    fn qa_lines_survive_a_closed_stdout_and_stderr() {
        if let Ok(mode) = std::env::var(CHILD_ENV)
            && let Some(marker) = mode.strip_prefix("qa:")
        {
            close_stdout_and_stderr();
            for i in 0..50 {
                out!("qa: step {i}: ok");
                err!("qa: step {i}: failed");
            }
            out!("screenshot {}x{} -> {}", 1200, 800, "/tmp/x.png");
            write_stdout("qa: done\n");
            // The later steps still run (here: the "save" the script asked for).
            std::fs::write(marker, b"saved").unwrap();
            // The test harness itself would now fail to report on the closed stdout.
            std::process::exit(0);
        }
        let dir = crate::test_support::temp_dir("stdio-qa");
        let marker = dir.join("saved");
        let out = run_child(
            "stdio::tests::qa_lines_survive_a_closed_stdout_and_stderr",
            &format!("qa:{}", marker.display()),
            Stdio::null(),
            Stdio::null(),
        );
        assert!(out.status.success(), "{:?}", out.status);
        assert_eq!(std::fs::read(&marker).unwrap(), b"saved");
    }

    /// Logging to a stderr nobody reads (a closed pipe, a terminal that went away) used to
    /// panic in `eprintln!` and end the window with exit code 101 at its first warning.
    #[test]
    fn logging_survives_a_closed_stderr() {
        if std::env::var(CHILD_ENV).as_deref() == Ok("stderr") {
            init_logging();
            for i in 0..50 {
                log::warn!("warning {i} to a closed pipe");
            }
            log::error!(target: "axentra_word::app", "AutoRecover failed: example");
            write_stderr("plain text to a closed pipe\n");
            write_stdout("child survived\n");
            return;
        }
        let out = run_child(
            "stdio::tests::logging_survives_a_closed_stderr",
            "stderr",
            Stdio::piped(),
            closed_pipe(),
        );
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{:?}\n{stdout}", out.status);
        assert!(stdout.contains("child survived"), "{stdout}");
    }

    #[test]
    fn records_are_written_as_one_line() {
        let args = format_args!("AutoRecover failed: disk full");
        let record = log::Record::builder()
            .level(log::Level::Warn)
            .target("axentra_word::app")
            .args(args)
            .build();
        assert_eq!(
            format_record(&record),
            "[WARN axentra_word::app] AutoRecover failed: disk full\n"
        );
    }

    /// No `println!` / `eprintln!` (or `print!` / `eprint!` / `dbg!`) in the app's own
    /// code outside tests: each is a panic waiting for a closed stdout. (Clippy's
    /// `print_stdout` / `print_stderr` lints say the same for builds it checks.)
    #[test]
    fn the_app_prints_only_through_the_writers_that_cannot_fail() {
        let mut found = Vec::new();
        for (path, code) in crate::test_support::app_sources_without_tests(false) {
            for (n, line) in code.lines().enumerate() {
                for mac in ["println!", "eprintln!", "print!", "eprint!", "dbg!"] {
                    let hit = line.match_indices(mac).any(|(at, _)| {
                        // `eprintln!` contains `println!`; `out!`/`err!` are fine.
                        let before = line[..at].chars().next_back();
                        !before.is_some_and(|c| c.is_alphanumeric() || c == '_')
                    });
                    if hit {
                        found.push(format!("{}:{}: {}", path.display(), n + 1, line.trim()));
                    }
                }
            }
        }
        assert!(
            found.is_empty(),
            "use crate::stdio::{{out, err}} (or write_stdout/write_stderr):\n{}",
            found.join("\n")
        );
    }
}
