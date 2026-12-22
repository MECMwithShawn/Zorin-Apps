//! Linux process, package, startup and shell integration. Never invokes a shell.
use std::{collections::{HashMap,HashSet},path::{Path,PathBuf},process::Command};
pub fn file_version(path:&Path)->Option<String>{std::fs::read_to_string(path.parent()?.join("VERSION")).ok().map(|v|v.trim().to_owned())}
pub fn processes()->HashMap<String,usize>{
    let mut out=HashMap::new();
    if let Ok(rd)=std::fs::read_dir("/proc"){for e in rd.flatten(){
        if !e.file_name().to_string_lossy().chars().all(|c|c.is_ascii_digit()){continue}
        if let Ok(exe)=std::fs::read_link(e.path().join("exe")){if let Some(n)=exe.file_name(){*out.entry(n.to_string_lossy().to_lowercase()).or_insert(0)+=1;}}
        if let Ok(cmd)=std::fs::read(e.path().join("cmdline")) {
            let cmd=String::from_utf8_lossy(&cmd);
            if cmd.split('\0').any(|a|a.starts_with("--user-data-dir=")&&a.ends_with("/Axentra/Horizon/Browser"))
                && !cmd.split('\0').any(|a|a.starts_with("--type=")) {
                *out.entry("axentrahorizon".into()).or_insert(0)+=1;
            }
            for (folder,name) in [("spaces","AxentraSpaces"),("ghost","AxentraGhost"),("crystalwire","CrystalWire")] {
                if cmd.split('\0').any(|a|a.ends_with(&format!("/axentra/apps/{folder}/linux/main.py"))) {*out.entry(name.to_lowercase()).or_insert(0)+=1;}
            }
        }
    }}out
}
pub fn service_state(name:&str)->&'static str{
    let name=if name=="AxentraCrystalWire"{"axentra-crystalwire.service"}else{name};
    match run_quiet("systemctl", &["is-active",name]).as_deref(){Some("active")=>"running",Some("activating")=>"starting",Some("deactivating")=>"stopping",_=>"stopped"}
}
pub struct UninstallEntry{pub display_name:String,pub version:Option<String>,pub location:Option<String>,pub scope:&'static str}
// Windows uninstall IDs have no meaning in the Linux package database. Executable discovery
// and the package VERSION file are authoritative on Linux.
pub fn uninstall_by_key(_: &str)->Option<UninstallEntry>{None}
pub fn uninstall_by_name(_: &str)->Option<UninstallEntry>{None}
pub fn shell_open(target:&str,args:&str,verb:&str)->Result<(),String>{
    if verb=="runas" {return Err("Install system packages through Zorin Software or your package manager.".into())}
    let argv=shell_words::split(args).map_err(|e|e.to_string())?;
    let path=Path::new(target);
    let mut command=if target.starts_with("https://")||target.starts_with("http://")||path.is_dir(){let mut c=Command::new("xdg-open");c.arg(target);c}else{Command::new(target)};
    command.args(argv).spawn().map_err(|e|e.to_string())?;Ok(())
}
pub fn reveal(path:&Path)->Result<(),String>{
    let folder=if path.is_dir(){path}else{path.parent().ok_or("No parent folder")?};
    Command::new("xdg-open").arg(folder).spawn().map_err(|e|e.to_string())?;Ok(())
}
pub fn autostart_dir()->PathBuf{std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(||PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config")).join("autostart")}
pub fn own_startup_entry(exe_name:&str)->Option<String>{
    for entry in std::fs::read_dir(autostart_dir()).ok()?.flatten(){
        if entry.path().extension().is_some_and(|s|s=="desktop"){
            let text=std::fs::read_to_string(entry.path()).unwrap_or_default();
            if text.lines().any(|l|l.starts_with("Exec=")&&l.contains(exe_name))&&!text.lines().any(|l|l=="Hidden=true"){return Some(entry.file_name().to_string_lossy().into())}
        }
    }None
}
pub fn run_quiet(exe:&str,args:&[&str])->Option<String>{let o=Command::new(exe).args(args).env("GIT_TERMINAL_PROMPT","0").output().ok()?;o.status.success().then(||String::from_utf8_lossy(&o.stdout).trim_end().into())}
pub fn any_running(procs:&HashMap<String,usize>,names:&[String])->usize{let wanted:HashSet<_>=names.iter().map(|n|n.to_lowercase()).collect();wanted.iter().filter_map(|n|procs.get(n)).sum()}
pub struct TrayHost(std::fs::File);
pub const TRAY_HOST_NAME:&str="axentra-tray-host";
pub const TRAY_HOST_TEST_NAME:&str="axentra-tray-host-test";
impl TrayHost{pub fn claim(name:&str)->Option<Self>{use std::os::unix::{fs::OpenOptionsExt,io::AsRawFd};let dir=crate::registry::data_dir();std::fs::create_dir_all(&dir).ok()?;let f=std::fs::OpenOptions::new().create(true).write(true).mode(0o600).open(dir.join(format!("{name}.lock"))).ok()?;if unsafe{libc::flock(f.as_raw_fd(),libc::LOCK_EX|libc::LOCK_NB)}!=0{return None}Some(Self(f))}}
impl Drop for TrayHost{fn drop(&mut self){use std::os::fd::AsRawFd;unsafe{libc::flock(self.0.as_raw_fd(),libc::LOCK_UN);}}}

pub trait CommandExt{fn creation_flags(&mut self,flags:u32)->&mut Self;}
impl CommandExt for Command{fn creation_flags(&mut self,_:u32)->&mut Self{self}}
