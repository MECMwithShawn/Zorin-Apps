//! Pseudo-terminal sessions: one shell (or any command) per tab or pane.
//!
//! The child runs on the slave side of a fresh pty as a session leader. A reader thread moves
//! its output into a buffer that the page drains with long polls; while the page is behind, the
//! buffer is capped and the reader waits, which throttles the child the way a slow terminal does.
use std::collections::HashMap;
use std::ffi::CString;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;

/// The reader stops taking output once this much is waiting for the page.
const BUFFER_CAP: usize = 4 << 20;
/// One poll returns at most this much, so a flood still lets the page paint between polls.
const CHUNK: usize = 1 << 20;

#[derive(Default)]
struct Output {
    data: Vec<u8>,
    /// The reader hit EOF/EIO: no more output will come.
    eof: bool,
    /// The child's exit status once reaped: (code, signal), and when.
    status: Option<(i32, i32)>,
    reaped: Option<std::time::Instant>,
}

pub struct Session {
    master: OwnedFd,
    pub pid: libc::pid_t,
    out: Mutex<Output>,
    ready: Condvar,
}

pub struct Spawn {
    pub argv: Vec<String>,
    pub cwd: Option<String>,
    pub env: Vec<(String, String)>,
    pub cols: u16,
    pub rows: u16,
}

fn sessions() -> &'static Mutex<HashMap<u64, Arc<Session>>> {
    static S: OnceLock<Mutex<HashMap<u64, Arc<Session>>>> = OnceLock::new();
    S.get_or_init(Default::default)
}

pub fn get(id: u64) -> Option<Arc<Session>> {
    sessions().lock().unwrap().get(&id).cloned()
}

fn winsize(cols: u16, rows: u16) -> libc::winsize {
    libc::winsize { ws_row: rows.max(1), ws_col: cols.max(1), ws_xpixel: 0, ws_ypixel: 0 }
}

fn cstr(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap()
}

/// Variables the terminal itself sets or that belong to this process, not to the shell.
const DROP_ENV: &[&str] = &[
    "TERM", "COLORTERM", "TERM_PROGRAM", "TERM_PROGRAM_VERSION", "COLUMNS", "LINES", "VTE_VERSION", "GNOME_TERMINAL_SCREEN",
    "GNOME_TERMINAL_SERVICE", "WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS", "WEBKIT_DISABLE_COMPOSITING_MODE", "WEBKIT_DISABLE_DMABUF_RENDERER",
    "DESKTOP_STARTUP_ID", "XDG_ACTIVATION_TOKEN", "GIO_LAUNCHED_DESKTOP_FILE", "GIO_LAUNCHED_DESKTOP_FILE_PID", "AXENTRA_TERMINAL_HOME",
];

/// Starts `spec.argv` on a new pty. Returns the session id and the child's pid.
pub fn spawn(spec: Spawn) -> Result<(u64, libc::pid_t), String> {
    if spec.argv.is_empty() {
        return Err("No command to run".into());
    }
    // Everything the child needs is prepared before fork: after it only async-signal-safe calls.
    let prog = cstr(&spec.argv[0]);
    let argv: Vec<CString> = spec.argv.iter().map(|a| cstr(a)).collect();
    let mut argv_p: Vec<*const libc::c_char> = argv.iter().map(|a| a.as_ptr()).collect();
    argv_p.push(std::ptr::null());
    let mut env: Vec<(String, String)> =
        std::env::vars().filter(|(k, _)| !DROP_ENV.contains(&k.as_str())).collect();
    env.extend([
        ("TERM".into(), "xterm-256color".into()),
        ("COLORTERM".into(), "truecolor".into()),
        ("TERM_PROGRAM".into(), "AxentraTerminal".into()),
        ("TERM_PROGRAM_VERSION".into(), env!("CARGO_PKG_VERSION").into()),
    ]);
    for (k, v) in spec.env {
        env.retain(|(e, _)| *e != k);
        env.push((k, v));
    }
    let envs: Vec<CString> = env.iter().map(|(k, v)| cstr(&format!("{k}={v}"))).collect();
    let mut env_p: Vec<*const libc::c_char> = envs.iter().map(|a| a.as_ptr()).collect();
    env_p.push(std::ptr::null());
    let cwd = spec
        .cwd
        .filter(|d| std::path::Path::new(d).is_dir())
        .or_else(|| std::env::var("HOME").ok())
        .map(|d| cstr(&d));

    let (mut master, mut slave) = (-1, -1);
    let mut ws = winsize(spec.cols, spec.rows);
    // SAFETY: openpty fills two descriptors; the null name/termios pointers are allowed.
    if unsafe { libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null(), &mut ws) } != 0 {
        return Err(format!("openpty failed: {}", std::io::Error::last_os_error()));
    }
    // SAFETY: both descriptors were just opened and are owned here.
    let (master, slave) = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
    unsafe {
        libc::fcntl(master.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC);
        libc::fcntl(slave.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC);
    }
    // SAFETY: the child only calls async-signal-safe functions before exec, or _exit.
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        return Err(format!("fork failed: {}", std::io::Error::last_os_error()));
    }
    if pid == 0 {
        unsafe {
            let s = slave.as_raw_fd();
            libc::setsid();
            libc::ioctl(s, libc::TIOCSCTTY as _, 0);
            libc::dup2(s, 0);
            libc::dup2(s, 1);
            libc::dup2(s, 2);
            libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, 0u32);
            // Rust ignores SIGPIPE and the toolkit may block signals; the shell expects defaults.
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            libc::sigprocmask(libc::SIG_SETMASK, &set, std::ptr::null_mut());
            for sig in 1..32 {
                if sig != libc::SIGKILL && sig != libc::SIGSTOP {
                    libc::signal(sig, libc::SIG_DFL);
                }
            }
            if let Some(d) = &cwd {
                libc::chdir(d.as_ptr());
            }
            libc::execvpe(prog.as_ptr(), argv_p.as_ptr(), env_p.as_ptr());
            // exec failed: say why on the terminal, then leave without running atexit handlers.
            let msg = b"\r\n\x1b[31mAxentra Terminal: the command could not be started.\x1b[0m\r\n";
            libc::write(1, msg.as_ptr().cast(), msg.len());
            libc::_exit(127);
        }
    }
    drop(slave);
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let session = Arc::new(Session { master, pid, out: Mutex::new(Output::default()), ready: Condvar::new() });
    sessions().lock().unwrap().insert(id, session.clone());

    let reader = session.clone();
    std::thread::Builder::new().name(format!("pty-read-{id}")).spawn(move || reader.read_loop()).ok();
    let reaper = session.clone();
    std::thread::Builder::new()
        .name(format!("pty-wait-{id}"))
        .spawn(move || {
            let mut status = 0;
            // SAFETY: waits for our own child.
            let r = unsafe { libc::waitpid(reaper.pid, &mut status, 0) };
            let st = if r < 0 {
                (-1, 0)
            } else if libc::WIFSIGNALED(status) {
                (128 + libc::WTERMSIG(status), libc::WTERMSIG(status))
            } else {
                (libc::WEXITSTATUS(status), 0)
            };
            let mut out = reaper.out.lock().unwrap();
            out.status = Some(st);
            out.reaped = Some(std::time::Instant::now());
            drop(out);
            reaper.ready.notify_all();
        })
        .ok();
    Ok((id, pid))
}

impl Session {
    fn read_loop(&self) {
        let mut buf = vec![0u8; 64 << 10];
        loop {
            {
                let mut out = self.out.lock().unwrap();
                while out.data.len() >= BUFFER_CAP {
                    out = self.ready.wait(out).unwrap();
                }
            }
            // SAFETY: reads into our own buffer from the open master.
            let n = unsafe { libc::read(self.master.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
            if n < 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            let mut out = self.out.lock().unwrap();
            if n <= 0 {
                // EIO: every slave descriptor is closed (the child and anything it left behind).
                out.eof = true;
                self.ready.notify_all();
                return;
            }
            out.data.extend_from_slice(&buf[..n as usize]);
            self.ready.notify_all();
        }
    }

    /// Waits up to `timeout` for output. Returns the bytes and, once everything has been read and
    /// the child reaped, its exit status.
    pub fn poll(&self, timeout: Duration) -> (Vec<u8>, Option<(i32, i32)>) {
        // A child that exited while something it started still holds the pty never brings EOF,
        // so after a short grace (for output still in the kernel's buffer) its exit counts alone.
        let finished = |o: &Output| o.status.is_some() && (o.eof || o.reaped.is_some_and(|t| t.elapsed() > Duration::from_millis(300)));
        let out = self.out.lock().unwrap();
        let (mut out, _) = self
            .ready
            .wait_timeout_while(out, timeout, |o| o.data.is_empty() && !finished(o) && !(o.status.is_some() && !o.eof))
            .unwrap();
        if out.data.is_empty() && out.status.is_some() && !finished(&out) {
            drop(out);
            std::thread::sleep(Duration::from_millis(320));
            out = self.out.lock().unwrap();
        }
        let take = out.data.len().min(CHUNK);
        let data: Vec<u8> = out.data.drain(..take).collect();
        let done = if out.data.is_empty() && finished(&out) { out.status } else { None };
        self.ready.notify_all();
        (data, done)
    }

    pub fn write(&self, mut data: &[u8]) {
        while !data.is_empty() {
            // SAFETY: writes from a live slice to the open master.
            let n = unsafe { libc::write(self.master.as_raw_fd(), data.as_ptr().cast(), data.len()) };
            if n < 0 {
                if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return;
            }
            data = &data[n as usize..];
        }
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        let ws = winsize(cols, rows);
        // SAFETY: TIOCSWINSZ reads a winsize; the kernel sends SIGWINCH to the foreground group.
        unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ, &ws) };
    }

    /// The foreground process group on the terminal (the shell's own pid when it's idle).
    pub fn foreground(&self) -> libc::pid_t {
        // SAFETY: plain query on the open master.
        unsafe { libc::tcgetpgrp(self.master.as_raw_fd()) }
    }

    pub fn exited(&self) -> bool {
        self.out.lock().unwrap().status.is_some()
    }
}

/// Hang up: the shell and its job get SIGHUP, as when a terminal window closes.
pub fn close(id: u64) {
    let Some(s) = sessions().lock().unwrap().remove(&id) else { return };
    if !s.exited() {
        let fg = s.foreground();
        // SAFETY: signals our own child's process groups.
        unsafe {
            if fg > 0 && fg != s.pid {
                libc::kill(-fg, libc::SIGHUP);
            }
            libc::kill(-s.pid, libc::SIGHUP);
            libc::kill(s.pid, libc::SIGHUP);
        }
        let pid = s.pid;
        // Shells that ignore SIGHUP get SIGKILL a little later.
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(3));
            // SAFETY: the reaper hasn't collected the pid yet only if it's still our child.
            if s.out.lock().unwrap().status.is_none() {
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        });
    }
}

pub fn close_all() {
    let ids: Vec<u64> = sessions().lock().unwrap().keys().copied().collect();
    for id in ids {
        close(id);
    }
}

fn proc_name(pid: libc::pid_t) -> Option<String> {
    std::fs::read_to_string(format!("/proc/{pid}/comm")).ok().map(|s| s.trim().to_string())
}

/// What the page shows about a session: working directory, and the command in the foreground
/// when it isn't the shell itself.
pub fn info(id: u64) -> serde_json::Value {
    let Some(s) = get(id) else { return serde_json::json!({ "alive": false }) };
    let fg = s.foreground();
    let cwd = std::fs::read_link(format!("/proc/{}/cwd", s.pid)).ok().map(|p| p.display().to_string());
    let busy = fg > 0 && fg != s.pid;
    serde_json::json!({
        "alive": !s.exited(),
        "pid": s.pid,
        "cwd": cwd,
        "shell": proc_name(s.pid),
        "busy": busy,
        "foreground": if busy { proc_name(fg) } else { None },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(argv: &[&str]) -> (u64, String, Option<(i32, i32)>) {
        let (id, _) = spawn(Spawn { argv: argv.iter().map(|s| s.to_string()).collect(), cwd: Some("/".into()), env: vec![], cols: 90, rows: 20 }).unwrap();
        let s = get(id).unwrap();
        let mut text = Vec::new();
        for _ in 0..100 {
            let (d, done) = s.poll(Duration::from_millis(200));
            text.extend(d);
            if done.is_some() {
                return (id, String::from_utf8_lossy(&text).into_owned(), done);
            }
        }
        (id, String::from_utf8_lossy(&text).into_owned(), None)
    }

    #[test]
    fn runs_a_command_on_a_tty_with_size_and_env() {
        let (id, out, done) = run(&["sh", "-c", "pwd; stty size; echo $TERM; test -t 0 && echo tty; exit 3"]);
        assert!(out.contains("/\r\n"), "{out:?}");
        assert!(out.contains("20 90"), "{out:?}");
        assert!(out.contains("xterm-256color"), "{out:?}");
        assert!(out.contains("tty"), "{out:?}");
        assert_eq!(done, Some((3, 0)));
        close(id);
    }

    #[test]
    fn sigpipe_is_default_in_the_child() {
        let (id, out, done) = run(&["sh", "-c", "yes | head -n 2; echo ok"]);
        assert!(out.contains("y\r\ny\r\nok"), "{out:?}");
        assert_eq!(done, Some((0, 0)));
        close(id);
    }

    #[test]
    fn input_and_resize_reach_the_child() {
        let (id, _) = spawn(Spawn { argv: vec!["sh".into()], cwd: None, env: vec![("AXT_T".into(), "v1".into())], cols: 80, rows: 24 }).unwrap();
        let s = get(id).unwrap();
        s.resize(100, 40);
        s.write(b"echo $AXT_T; stty size; exit\n");
        let mut text = Vec::new();
        for _ in 0..50 {
            let (d, done) = s.poll(Duration::from_millis(200));
            text.extend(d);
            if done.is_some() {
                break;
            }
        }
        let out = String::from_utf8_lossy(&text);
        assert!(out.contains("v1\r\n") && out.contains("40 100"), "{out:?}");
        close(id);
    }

    #[test]
    fn closing_hangs_up_the_shell() {
        let (id, pid) = spawn(Spawn { argv: vec!["sh".into(), "-c".into(), "sleep 30".into()], cwd: None, env: vec![], cols: 80, rows: 24 }).unwrap();
        let s = get(id).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        close(id);
        for _ in 0..50 {
            if s.exited() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(s.exited(), "pid {pid} still running");
    }
}
