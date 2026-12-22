//! One process per document window (ARCHITECTURE.md; research/GAPS.md §2.10).
//!
//! Each window listens on `$XDG_RUNTIME_DIR/axentra-word/<pid>.sock` (a private 0700
//! folder). Before a file is opened, the other windows are asked "do you have this file?";
//! the owner is told to come to the front instead of a second copy opening. The protocol
//! is one JSON line each way:
//!
//! ```text
//! -> {"has":"/abs/path.docx"}       <- {"has":true}
//! -> {"focus":true}                 <- {"ok":true}
//! ```
//!
//! Sockets whose process is gone are removed when found.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// A request from another window.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub has: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub focus: bool,
}

/// The reply.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reply {
    #[serde(default)]
    pub has: bool,
    #[serde(default)]
    pub ok: bool,
}

/// Longest request line a window accepts (a path plus JSON framing).
pub const MAX_REQUEST: u64 = 64 * 1024;

/// What another window asked this one to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    Focus,
}

/// This window's listener.
pub struct InstanceServer {
    socket: PathBuf,
    current: Arc<Mutex<Option<PathBuf>>>,
    rx: mpsc::Receiver<Event>,
    /// Remove the (then empty) folder with the socket: true for per-profile folders.
    remove_dir_on_drop: bool,
}

/// Whether `dir` is a per-profile runtime folder (`axentra-word-<hash>`, made by
/// [`crate::paths::Paths`] for long `AXENTRA_WORD_HOME` paths) rather than the shared
/// `axentra-word` folder or a profile's own `run` folder.
pub fn is_profile_runtime_dir(dir: &Path) -> bool {
    dir.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with(&format!("{}-", crate::identity::APP_ID)))
}

fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

impl InstanceServer {
    /// Bind `<runtime>/<pid>.sock`; `wake` runs after each request (to repaint).
    pub fn start(runtime: &Path, wake: impl Fn() + Send + 'static) -> std::io::Result<Self> {
        let socket = runtime.join(format!("{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&socket);
        let listener = match UnixListener::bind(&socket) {
            // The last window of a per-profile folder removes the empty folder when it
            // closes (see `Drop`); if that raced with this start-up, make it again.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                crate::paths::private_dir(runtime)?;
                UnixListener::bind(&socket)?
            }
            other => other?,
        };
        std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600))?;
        let current: Arc<Mutex<Option<PathBuf>>> = Arc::new(Mutex::new(None));
        let (tx, rx) = mpsc::channel();
        let shared = Arc::clone(&current);
        std::thread::Builder::new()
            .name("instance-server".into())
            .spawn(move || {
                for stream in listener.incoming() {
                    let stream = match stream {
                        Ok(stream) => stream,
                        Err(e) => {
                            // Persistent accept errors (EMFILE, ENFILE...) would otherwise
                            // spin this thread at 100% CPU.
                            log::debug!("window socket accept: {e}");
                            std::thread::sleep(Duration::from_millis(200));
                            continue;
                        }
                    };
                    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                    let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
                    // One request line, bounded: a peer that never sends a newline cannot
                    // make this thread buffer without limit.
                    let mut reader = BufReader::new(Read::take(&stream, MAX_REQUEST));
                    let mut line = String::new();
                    if reader.read_line(&mut line).is_err() || !line.ends_with('\n') {
                        continue;
                    }
                    let Ok(request) = serde_json::from_str::<Request>(line.trim()) else {
                        continue;
                    };
                    let mut reply = Reply::default();
                    if let Some(path) = &request.has {
                        let mine = shared.lock().ok().and_then(|g| g.clone());
                        reply.has = mine.is_some_and(|m| canonical(&m) == canonical(path));
                    }
                    if request.focus {
                        reply.ok = tx.send(Event::Focus).is_ok();
                        wake();
                    }
                    if let Ok(mut text) = serde_json::to_string(&reply) {
                        text.push('\n');
                        let _ = (&stream).write_all(text.as_bytes());
                    }
                }
            })?;
        Ok(Self {
            socket,
            current,
            rx,
            remove_dir_on_drop: is_profile_runtime_dir(runtime),
        })
    }

    /// Record which file this window shows.
    pub fn set_current(&self, path: Option<&Path>) {
        if let Ok(mut g) = self.current.lock()
            && g.as_deref() != path
        {
            *g = path.map(Path::to_path_buf);
        }
    }

    /// Requests received since the last call.
    pub fn poll(&self) -> Vec<Event> {
        self.rx.try_iter().collect()
    }
}

impl Drop for InstanceServer {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.socket);
        // A per-profile folder (`$XDG_RUNTIME_DIR/axentra-word-<hash>`, used for long
        // `AXENTRA_WORD_HOME` paths) is removed with its last socket so test profiles do
        // not pile up in the runtime directory. `remove_dir` only removes empty folders;
        // the shared `axentra-word` folder is left alone.
        if self.remove_dir_on_drop
            && let Some(dir) = self.socket.parent()
        {
            let _ = std::fs::remove_dir(dir);
        }
    }
}

fn ask(socket: &Path, request: &Request) -> std::io::Result<Reply> {
    let stream = UnixStream::connect(socket)?;
    stream.set_read_timeout(Some(Duration::from_millis(400)))?;
    stream.set_write_timeout(Some(Duration::from_millis(400)))?;
    let mut text = serde_json::to_string(request).map_err(std::io::Error::other)?;
    text.push('\n');
    (&stream).write_all(text.as_bytes())?;
    let mut line = String::new();
    BufReader::new(Read::take(&stream, MAX_REQUEST)).read_line(&mut line)?;
    serde_json::from_str(line.trim()).map_err(std::io::Error::other)
}

/// Start-up routing for `AxentraWord FILE...` (research/GAPS.md §2.10): every file that
/// another window already shows is brought to the front there; the files that are left
/// are returned, in order, for this process to open. When files were given and none are
/// left, the caller should exit without opening a window.
pub fn route_startup_files(runtime: &Path, files: &[PathBuf]) -> Vec<PathBuf> {
    files
        .iter()
        .filter(|f| !focus_owner(runtime, &crate::desktop::absolute_path(f)))
        .cloned()
        .collect()
}

fn pid_alive(pid: i32) -> bool {
    // SAFETY: signal 0 only checks that the process exists and may be signalled.
    pid > 0 && unsafe { libc::kill(pid, 0) } == 0
}

/// Ask every other window whether it has `path` open; the owner (if any) is brought to
/// the front. Returns whether another window already shows the file.
pub fn focus_owner(runtime: &Path, path: &Path) -> bool {
    let me = std::process::id();
    let Ok(entries) = std::fs::read_dir(runtime) else {
        return false;
    };
    let path = canonical(path);
    for entry in entries.flatten() {
        let socket = entry.path();
        let Some(pid) = socket
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| s.parse::<u32>().ok())
        else {
            continue;
        };
        if socket.extension().is_none_or(|e| e != "sock") || pid == me {
            continue;
        }
        match ask(
            &socket,
            &Request {
                has: Some(path.clone()),
                focus: false,
            },
        ) {
            Ok(reply) if reply.has => {
                let _ = ask(
                    &socket,
                    &Request {
                        has: None,
                        focus: true,
                    },
                );
                return true;
            }
            Ok(_) => {}
            Err(_) => {
                if !pid_alive(pid as i32) {
                    let _ = std::fs::remove_file(&socket);
                }
            }
        }
    }
    false
}

/// File in the runtime folder that numbers untitled documents across windows.
pub const UNTITLED_FILE: &str = "untitled";

/// The number of this window's new document: Word's Document1, Document2 ... across
/// all windows of the session. The count starts again at 1 when no other window that
/// took a number is still running (as when Word is started again).
pub fn next_untitled_number(runtime: &Path) -> u32 {
    next_untitled_in(runtime, std::process::id())
}

/// [`next_untitled_number`] for the process `me` (tests pass made-up ids).
pub fn next_untitled_in(runtime: &Path, me: u32) -> u32 {
    use std::os::fd::AsRawFd;
    let path = runtime.join(UNTITLED_FILE);
    let Ok(mut file) = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
    else {
        return 1;
    };
    let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
    // SAFETY: `file` stays open for the whole function; the lock goes with it.
    let locked = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } == 0;
    let mut text = String::new();
    let _ = file.read_to_string(&mut text);
    let mut lines = text.lines();
    let last: u32 = lines
        .next()
        .and_then(|l| l.trim().parse().ok())
        .unwrap_or(0);
    let mut pids: Vec<u32> = lines
        .next()
        .unwrap_or("")
        .split_whitespace()
        .filter_map(|p| p.parse().ok())
        .filter(|&p| p != me && i32::try_from(p).is_ok_and(pid_alive))
        .collect();
    let n = if pids.is_empty() {
        1
    } else {
        last.saturating_add(1).max(1)
    };
    pids.push(me);
    let list: Vec<String> = pids.iter().map(u32::to_string).collect();
    let out = format!("{n}\n{}\n", list.join(" "));
    if file.set_len(0).is_ok() {
        use std::io::Seek;
        let _ = file.seek(std::io::SeekFrom::Start(0));
        let _ = file.write_all(out.as_bytes());
    }
    if locked {
        // SAFETY: as above.
        unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_UN) };
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn untitled_documents_are_numbered_across_windows() {
        let dir = crate::test_support::short_temp_dir("u");
        // The first window of a session: Document1. This test process stands in for a
        // window that stays open.
        assert_eq!(next_untitled_in(&dir, std::process::id()), 1);
        // Two more windows while it runs: Document2, Document3 (pids above pid_max are
        // never alive, like windows that closed since).
        assert_eq!(next_untitled_in(&dir, 4_194_301), 2);
        assert_eq!(next_untitled_in(&dir, 4_194_302), 3);
        // Every numbered window has closed: the count starts again.
        std::fs::write(dir.join(UNTITLED_FILE), "7\n4194301 4194302\n").unwrap();
        assert_eq!(next_untitled_in(&dir, 4_194_303), 1);
        // A damaged file never stops a window from opening.
        std::fs::write(dir.join(UNTITLED_FILE), "garbage").unwrap();
        assert_eq!(next_untitled_in(&dir, 4_194_304), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn protocol_round_trip_between_windows() {
        let dir = crate::test_support::short_temp_dir("i");
        let runtime = dir.join("r");
        crate::paths::private_dir(&runtime).unwrap();
        // A fake "other window" bound under a different pid name.
        let other = runtime.join("4000000.sock");
        let listener = UnixListener::bind(&other).unwrap();
        let doc = dir.join("Report.docx");
        std::fs::write(&doc, b"x").unwrap();
        let doc_for_thread = doc.clone();
        let handle = std::thread::spawn(move || {
            let mut focused = false;
            for stream in listener.incoming().take(2).flatten() {
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).unwrap();
                let req: Request = serde_json::from_str(line.trim()).unwrap();
                let reply = Reply {
                    has: req.has.as_deref().map(canonical) == Some(canonical(&doc_for_thread)),
                    ok: req.focus,
                };
                focused |= req.focus;
                let mut text = serde_json::to_string(&reply).unwrap();
                text.push('\n');
                (&stream).write_all(text.as_bytes()).unwrap();
            }
            focused
        });
        assert!(focus_owner(&runtime, &doc));
        assert!(handle.join().unwrap(), "the owner was asked to focus");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stale_sockets_are_removed() {
        let dir = crate::test_support::short_temp_dir("s");
        let runtime = dir.join("r");
        crate::paths::private_dir(&runtime).unwrap();
        // pid 2^22+ is above Linux's pid_max default; nothing listens on it.
        let stale = runtime.join("4194399.sock");
        drop(UnixListener::bind(&stale).unwrap());
        assert!(!focus_owner(&runtime, &dir.join("x.docx")));
        assert!(!stale.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn oversized_requests_are_dropped_and_the_server_keeps_answering() {
        let dir = crate::test_support::short_temp_dir("o");
        let runtime = dir.join("r");
        crate::paths::private_dir(&runtime).unwrap();
        let server = InstanceServer::start(&runtime, || {}).unwrap();
        let socket = runtime.join(format!("{}.sock", std::process::id()));
        // A request without a newline, longer than the limit.
        {
            let stream = UnixStream::connect(&socket).unwrap();
            stream
                .set_write_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let junk = vec![b'x'; (MAX_REQUEST as usize) * 2];
            let _ = (&stream).write_all(&junk);
            let _ = stream.shutdown(std::net::Shutdown::Write);
            let mut reply = String::new();
            let _ = BufReader::new(&stream).read_line(&mut reply);
            assert!(reply.is_empty(), "no reply to a malformed request");
        }
        let doc = dir.join("b.docx");
        std::fs::write(&doc, b"x").unwrap();
        server.set_current(Some(&doc));
        let reply = ask(
            &socket,
            &Request {
                has: Some(doc.clone()),
                focus: false,
            },
        )
        .unwrap();
        assert!(reply.has, "still serving after the bad request");
        drop(server);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn startup_routing_keeps_only_files_nobody_has_open() {
        let dir = crate::test_support::short_temp_dir("p");
        let runtime = dir.join("r");
        crate::paths::private_dir(&runtime).unwrap();
        let owned = dir.join("Owned.docx");
        let free = dir.join("Free.docx");
        std::fs::write(&owned, b"x").unwrap();
        std::fs::write(&free, b"x").unwrap();
        // Another window (a fake pid) that has `owned` open.
        let listener = UnixListener::bind(runtime.join("4000001.sock")).unwrap();
        let owned_for_thread = owned.clone();
        let handle = std::thread::spawn(move || {
            let mut focused = 0;
            for stream in listener.incoming().flatten() {
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).unwrap();
                let req: Request = serde_json::from_str(line.trim()).unwrap();
                if req.has.is_none() && !req.focus {
                    break; // the test's "stop" request
                }
                focused += usize::from(req.focus);
                let reply = Reply {
                    has: req.has.as_deref().map(canonical) == Some(canonical(&owned_for_thread)),
                    ok: req.focus,
                };
                let mut text = serde_json::to_string(&reply).unwrap();
                text.push('\n');
                (&stream).write_all(text.as_bytes()).unwrap();
            }
            focused
        });
        let left = route_startup_files(&runtime, &[owned.clone(), free.clone()]);
        assert_eq!(left, vec![free.clone()]);
        assert!(route_startup_files(&runtime, std::slice::from_ref(&owned)).is_empty());
        let _ = ask(&runtime.join("4000001.sock"), &Request::default());
        assert_eq!(handle.join().unwrap(), 2, "the owner was focused each time");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn per_profile_runtime_folder_is_removed_with_its_last_socket() {
        assert!(is_profile_runtime_dir(Path::new(
            "/run/user/1000/axentra-word-8b6e01abfb070b43"
        )));
        assert!(!is_profile_runtime_dir(Path::new(
            "/run/user/1000/axentra-word"
        )));
        assert!(!is_profile_runtime_dir(Path::new("/tmp/profile/run")));
        // (Socket paths under this project are long, so the folders here are short; the
        // flag is what `start` derives from the name above.)
        let dir = crate::test_support::short_temp_dir("q");
        let profile = dir.join("p");
        crate::paths::private_dir(&profile).unwrap();
        let mut server = InstanceServer::start(&profile, || {}).unwrap();
        assert!(!server.remove_dir_on_drop);
        server.remove_dir_on_drop = true;
        drop(server);
        assert!(!profile.exists(), "empty per-profile folder removed");
        // A folder that still holds another window's socket stays.
        crate::paths::private_dir(&profile).unwrap();
        let other = profile.join("4000002.sock");
        let _keep = UnixListener::bind(&other).unwrap();
        let mut server = InstanceServer::start(&profile, || {}).unwrap();
        server.remove_dir_on_drop = true;
        drop(server);
        assert!(profile.exists() && other.exists());
        // A folder removed under a starting window is made again.
        let gone = dir.join("g");
        let server = InstanceServer::start(&gone, || {}).unwrap();
        assert!(gone.join(format!("{}.sock", std::process::id())).exists());
        drop(server);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn server_answers_for_its_current_file() {
        let dir = crate::test_support::short_temp_dir("v");
        let runtime = dir.join("r");
        crate::paths::private_dir(&runtime).unwrap();
        let server = InstanceServer::start(&runtime, || {}).unwrap();
        let doc = dir.join("a.docx");
        std::fs::write(&doc, b"x").unwrap();
        server.set_current(Some(&doc));
        let socket = runtime.join(format!("{}.sock", std::process::id()));
        let reply = ask(
            &socket,
            &Request {
                has: Some(doc.clone()),
                focus: false,
            },
        )
        .unwrap();
        assert!(reply.has);
        let reply = ask(
            &socket,
            &Request {
                has: None,
                focus: true,
            },
        )
        .unwrap();
        assert!(reply.ok);
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(server.poll(), vec![Event::Focus]);
        drop(server);
        assert!(!socket.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
