//! Small Windows helpers: file versions, running processes, services, uninstall entries,
//! opening things with the shell, and running console tools without a window.

use std::collections::HashSet;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;

use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ};
use winreg::RegKey;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// "a.b.c" from the exe's VERSIONINFO (a 4th part only when it isn't 0).
pub fn file_version(path: &Path) -> Option<String> {
    use windows_sys::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW, VS_FIXEDFILEINFO};
    let p = wide(&path.display().to_string());
    unsafe {
        let mut handle = 0u32;
        let size = GetFileVersionInfoSizeW(p.as_ptr(), &mut handle);
        if size == 0 {
            return None;
        }
        let mut buf = vec![0u8; size as usize];
        if GetFileVersionInfoW(p.as_ptr(), 0, size, buf.as_mut_ptr().cast()) == 0 {
            return None;
        }
        let mut info: *mut core::ffi::c_void = std::ptr::null_mut();
        let mut len = 0u32;
        if VerQueryValueW(buf.as_ptr().cast(), wide("\\").as_ptr(), &mut info, &mut len) == 0 || info.is_null() {
            return None;
        }
        let fi = &*(info as *const VS_FIXEDFILEINFO);
        let (a, b, c, d) = (fi.dwFileVersionMS >> 16, fi.dwFileVersionMS & 0xffff, fi.dwFileVersionLS >> 16, fi.dwFileVersionLS & 0xffff);
        if a == 0 && b == 0 && c == 0 && d == 0 {
            return None;
        }
        Some(if d == 0 { format!("{a}.{b}.{c}") } else { format!("{a}.{b}.{c}.{d}") })
    }
}

/// Lower-case exe names of every running process, with a count of each.
pub fn processes() -> std::collections::HashMap<String, usize> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS};
    let mut out = std::collections::HashMap::new();
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return out;
        }
        let mut e: PROCESSENTRY32W = std::mem::zeroed();
        e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        if Process32FirstW(snap, &mut e) != 0 {
            loop {
                let n = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
                *out.entry(String::from_utf16_lossy(&e.szExeFile[..n]).to_lowercase()).or_insert(0) += 1;
                if Process32NextW(snap, &mut e) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
    }
    out
}

/// "running" | "stopped" | "starting" | "stopping" | "paused" | "missing" (not installed) | "unknown".
pub fn service_state(name: &str) -> &'static str {
    use windows_sys::Win32::System::Services::*;
    unsafe {
        let scm = OpenSCManagerW(std::ptr::null(), std::ptr::null(), SC_MANAGER_CONNECT);
        if scm.is_null() {
            return "unknown";
        }
        let svc = OpenServiceW(scm, wide(name).as_ptr(), SERVICE_QUERY_STATUS);
        if svc.is_null() {
            CloseServiceHandle(scm);
            return "missing";
        }
        let mut st: SERVICE_STATUS = std::mem::zeroed();
        let ok = QueryServiceStatus(svc, &mut st) != 0;
        CloseServiceHandle(svc);
        CloseServiceHandle(scm);
        if !ok {
            return "unknown";
        }
        match st.dwCurrentState {
            SERVICE_RUNNING => "running",
            SERVICE_STOPPED => "stopped",
            SERVICE_START_PENDING => "starting",
            SERVICE_STOP_PENDING => "stopping",
            SERVICE_PAUSED => "paused",
            _ => "unknown",
        }
    }
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct UninstallEntry {
    pub display_name: String,
    pub version: Option<String>,
    pub location: Option<String>,
    /// "machine" | "user"
    pub scope: &'static str,
}

const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";
const UNINSTALL32: &str = r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall";

fn roots() -> [(RegKey, &'static str, &'static str); 3] {
    [
        (RegKey::predef(HKEY_LOCAL_MACHINE), UNINSTALL, "machine"),
        (RegKey::predef(HKEY_LOCAL_MACHINE), UNINSTALL32, "machine"),
        (RegKey::predef(HKEY_CURRENT_USER), UNINSTALL, "user"),
    ]
}

fn entry(k: &RegKey, scope: &'static str) -> Option<UninstallEntry> {
    let display_name: String = k.get_value("DisplayName").ok()?;
    let version: Option<String> = k.get_value("DisplayVersion").ok().filter(|v: &String| !v.is_empty());
    let location: Option<String> = k.get_value("InstallLocation").ok().filter(|v: &String| !v.is_empty());
    Some(UninstallEntry { display_name, version, location, scope })
}

pub fn uninstall_by_key(subkey: &str) -> Option<UninstallEntry> {
    for (root, path, scope) in roots() {
        if let Ok(k) = root.open_subkey_with_flags(format!(r"{path}\{subkey}"), KEY_READ) {
            if let Some(e) = entry(&k, scope) {
                return Some(e);
            }
        }
    }
    None
}

/// Exact DisplayName, or a prefix match when `pattern` ends with '*'.
pub fn uninstall_by_name(pattern: &str) -> Option<UninstallEntry> {
    let (prefix, exact) = match pattern.strip_suffix('*') {
        Some(p) => (p.to_lowercase(), false),
        None => (pattern.to_lowercase(), true),
    };
    for (root, path, scope) in roots() {
        let Ok(base) = root.open_subkey_with_flags(path, KEY_READ) else { continue };
        for name in base.enum_keys().flatten() {
            if let Ok(k) = base.open_subkey_with_flags(&name, KEY_READ) {
                if let Some(e) = entry(&k, scope) {
                    let n = e.display_name.to_lowercase();
                    if (exact && n == prefix) || (!exact && n.starts_with(&prefix)) {
                        return Some(e);
                    }
                }
            }
        }
    }
    None
}

/// ShellExecute "open": a program (with arguments), a folder, a document or a URL.
pub fn shell_open(target: &str, args: &str, verb: &str) -> Result<(), String> {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    use windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let dir = Path::new(target).parent().filter(|p| p.is_dir()).map(|p| p.display().to_string());
    let dir_w = dir.as_deref().map(wide);
    let args_w = wide(args);
    let rc = unsafe {
        ShellExecuteW(
            std::ptr::null_mut(),
            wide(verb).as_ptr(),
            wide(target).as_ptr(),
            if args.is_empty() { std::ptr::null() } else { args_w.as_ptr() },
            dir_w.as_ref().map_or(std::ptr::null(), |d| d.as_ptr()),
            SW_SHOWNORMAL,
        )
    } as isize;
    match rc {
        r if r > 32 => Ok(()),
        2 | 3 => Err(format!("Couldn't find {target}")),
        5 => Err("Windows refused (access denied or cancelled)".into()),
        1223 => Err("Cancelled".into()),
        r => Err(format!("Couldn't open {target} (code {r})")),
    }
}

/// Show a file selected in Explorer.
pub fn reveal(path: &Path) -> Result<(), String> {
    if path.is_dir() {
        return shell_open(&path.display().to_string(), "", "open");
    }
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    shell_open(&format!(r"{root}\explorer.exe"), &format!("/select,\"{}\"", path.display()), "open")
}

/// The name of a Run entry (HKCU or HKLM) that starts this exe at sign-in, if any. Matches
/// on the exe file name, so a moved install still counts.
pub fn own_startup_entry(exe_name: &str) -> Option<String> {
    let want = exe_name.to_lowercase();
    let run = r"Software\Microsoft\Windows\CurrentVersion\Run";
    for root in [RegKey::predef(HKEY_CURRENT_USER), RegKey::predef(HKEY_LOCAL_MACHINE)] {
        let Ok(k) = root.open_subkey_with_flags(run, KEY_READ) else { continue };
        for (name, value) in k.enum_values().flatten() {
            let v = value.to_string().to_lowercase();
            if v.contains(&format!("\\{want}")) || v.starts_with(&format!("\"{want}")) || v.starts_with(&want) {
                return Some(name);
            }
        }
    }
    None
}

/// Run a console tool with no window; stdout on success.
pub fn run_quiet(exe: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(exe).args(args).creation_flags(CREATE_NO_WINDOW).env("GIT_TERMINAL_PROMPT", "0").output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim_end().to_string())
}

/// Process names, case-insensitive set helper.
pub fn any_running(procs: &std::collections::HashMap<String, usize>, names: &[String]) -> usize {
    let wanted: HashSet<String> = names.iter().map(|n| n.to_lowercase()).collect();
    wanted.iter().filter_map(|n| procs.get(n)).sum()
}

/// While this is alive, Axentra apps hide their own tray icons and Command's icon stands
/// in for them (docs/TRAY-HOST.md). Dropping it (or Command exiting) brings them back.
pub struct TrayHost(windows_sys::Win32::Foundation::HANDLE);

// The handle is only created and closed; nothing else touches it.
unsafe impl Send for TrayHost {}

pub const TRAY_HOST_NAME: &str = r"Local\Axentra.TrayHost";
pub const TRAY_HOST_TEST_NAME: &str = r"Local\Axentra.TrayHost.Test";

impl TrayHost {
    pub fn claim(name: &str) -> Option<TrayHost> {
        use windows_sys::Win32::System::Threading::CreateMutexW;
        let h = unsafe { CreateMutexW(std::ptr::null(), 0, wide(name).as_ptr()) };
        (!h.is_null()).then_some(TrayHost(h))
    }
}

impl Drop for TrayHost {
    fn drop(&mut self) {
        unsafe { windows_sys::Win32::Foundation::CloseHandle(self.0) };
    }
}
