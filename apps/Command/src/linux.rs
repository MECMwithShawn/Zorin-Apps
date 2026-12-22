//! Linux desktop integration. Commands always receive separate arguments, never shell input.
use std::{collections::{HashMap, HashSet}, fs::{self, File, OpenOptions}, path::{Path, PathBuf}, process::Command};
use std::os::unix::{fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt}, io::AsRawFd, net::UnixDatagram};
use sha2::{Digest, Sha256};

pub fn data_home() -> PathBuf { xdg("XDG_DATA_HOME", ".local/share").join("axentra") }
fn xdg(name: &str, fallback: &str) -> PathBuf {
    std::env::var_os(name).map(PathBuf::from).filter(|p|p.is_absolute())
        .unwrap_or_else(||PathBuf::from(std::env::var_os("HOME").expect("HOME is required")).join(fallback))
}
pub fn config_home() -> PathBuf { xdg("XDG_CONFIG_HOME", ".config") }
fn digest(v: &[u8])->String { Sha256::digest(v).iter().map(|b|format!("{b:02x}")).collect() }
fn private_dir(path: &Path) -> Result<(), String> {
    match fs::DirBuilder::new().mode(0o700).create(path) { Ok(())=>{}, Err(e) if e.kind()==std::io::ErrorKind::AlreadyExists=>{}, Err(e)=>return Err(e.to_string()) }
    let m=fs::symlink_metadata(path).map_err(|e|e.to_string())?;
    if !m.is_dir() || m.file_type().is_symlink() || m.uid()!=unsafe{libc::geteuid()} || m.mode()&0o077!=0 { return Err("Unsafe desktop runtime directory".into()); } Ok(())
}
fn runtime() -> Result<PathBuf, String> {
    let base=std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|p|p.is_absolute())
        .unwrap_or_else(||std::env::temp_dir().join(format!("axentra-{}",unsafe{libc::geteuid()})));
    private_dir(&base)?; Ok(base)
}
fn app_runtime() -> Result<PathBuf,String> {
    let hash=digest(crate::registry::data_dir().as_os_str().as_encoded_bytes());
    let path=runtime()?.join(format!("axc-{}",&hash[..20]));private_dir(&path)?;Ok(path)
}
fn lock(path: &Path)->Result<Option<File>,String> {
    let file=OpenOptions::new().read(true).write(true).create(true).truncate(false).mode(0o600)
        .custom_flags(libc::O_NOFOLLOW|libc::O_CLOEXEC).open(path).map_err(|e|e.to_string())?;
    if unsafe{libc::flock(file.as_raw_fd(),libc::LOCK_EX|libc::LOCK_NB)}!=0 {
        let e=std::io::Error::last_os_error();return if e.raw_os_error()==Some(libc::EWOULDBLOCK){Ok(None)}else{Err(e.to_string())};
    } Ok(Some(file))
}
pub fn lock_instance()->Result<bool,String> {
    static LOCK: std::sync::OnceLock<File>=std::sync::OnceLock::new();
    let Some(f)=lock(&app_runtime()?.join("instance.lock"))? else{return Ok(false)};
    LOCK.set(f).map_err(|_|"Instance already initialized")?;Ok(true)
}
pub fn listen_show()->Result<(),String> {
    let path=app_runtime()?.join("show");
    match fs::remove_file(&path){Ok(())=>{},Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},Err(e)=>return Err(e.to_string())}
    let sock=UnixDatagram::bind(&path).map_err(|e|e.to_string())?;
    fs::set_permissions(path,fs::Permissions::from_mode(0o600)).map_err(|e|e.to_string())?;
    std::thread::spawn(move||{let mut msg=[0u8;8];while let Ok(n)=sock.recv(&mut msg){if &msg[..n]==b"show" {crate::send(crate::UserEvent::Show);}}});Ok(())
}
pub fn signal_show()->Result<(),String>{UnixDatagram::unbound().and_then(|s|s.send_to(b"show",app_runtime().map_err(std::io::Error::other)?.join("show"))).map(|_|()).map_err(|e|e.to_string())}

pub const TRAY_HOST_NAME: &str="axentra-suite-tray.lock";
pub const TRAY_HOST_TEST_NAME: &str="axentra-suite-tray-test.lock";
pub struct TrayHost { _file: File }
impl TrayHost { pub fn claim(name:&str)->Option<Self>{lock(&runtime().ok()?.join(name)).ok()?.map(|file|Self{_file:file})} }

pub fn file_version(path:&Path)->Option<String>{
    let canonical=fs::canonicalize(path).ok()?;
    let v=fs::read_to_string(canonical.parent()?.join("VERSION")).ok()?;
    // Debian versions may carry '~' (pre-releases, e.g. 0.3.8~rust-preview.12) and an epoch.
    let v=v.trim();(!v.is_empty() && v.len()<80 && v.chars().all(|c|c.is_ascii_alphanumeric()||".-+~:".contains(c))).then(||v.to_owned())
}
pub fn processes()->HashMap<String,usize>{
    let mut out=HashMap::new();let Ok(entries)=fs::read_dir("/proc")else{return out};
    for entry in entries.flatten(){if !entry.file_name().to_string_lossy().chars().all(|c|c.is_ascii_digit()){continue}
        let name=fs::read_link(entry.path().join("exe")).ok().and_then(|p|p.file_name().map(|n|n.to_string_lossy().to_lowercase()));
        if let Some(name)=name{*out.entry(name).or_default()+=1;}
    }out
}
pub fn any_running(procs:&HashMap<String,usize>,names:&[String])->usize {names.iter().map(|n|n.to_lowercase()).collect::<HashSet<_>>().iter().filter_map(|n|procs.get(n)).sum()}
pub fn service_state(name:&str)->&'static str {
    let Some(output)=run_quiet("/usr/bin/systemctl", &["show","--property=LoadState,ActiveState","--",name])else{return "unknown"};
    if output.contains("LoadState=not-found"){return "missing"}
    match output.lines().find_map(|l|l.strip_prefix("ActiveState=")){Some("active")=>"running",Some("inactive"|"failed")=>"stopped",Some("activating")=>"starting",Some("deactivating")=>"stopping",_=>"unknown"}
}
#[derive(Debug,Clone,serde::Serialize)]
pub struct UninstallEntry{pub display_name:String,pub version:Option<String>,pub location:Option<String>,pub scope:&'static str}
pub fn uninstall_by_key(key:&str)->Option<UninstallEntry>{
    if !key.starts_with("axentra-") || !key.chars().all(|c|c.is_ascii_lowercase()||c=='-'){return None}
    let text=run_quiet("/usr/bin/dpkg-query", &["-W","-f=${db:Status-Status}\n${Version}","--",key])?;
    let mut lines=text.lines();if lines.next()!=Some("installed"){return None}
    Some(UninstallEntry{display_name:key.into(),version:lines.next().map(str::to_owned),location:Some(format!("/opt/axentra/{}",key.trim_start_matches("axentra-"))),scope:"machine"})
}
pub fn uninstall_by_name(name:&str)->Option<UninstallEntry>{uninstall_by_key(&name.trim().to_lowercase().replace(' ',"-"))}
pub fn shell_open(target:&str,args:&str,verb:&str)->Result<(),String>{
    if verb!="open"{return Err("Use the system package installer for privileged changes".into())}
    let argv=shell_words::split(args).map_err(|e|e.to_string())?;
    let path=Path::new(target);
    let open_document=target.contains("://")||path.is_dir()||path.extension().is_some_and(|s|matches!(s.to_str(),Some("deb"|"pdf"|"html"|"txt"|"md"|"zip")));
    let mut command=if open_document {
        if !argv.is_empty(){return Err("Documents and links do not accept launch arguments".into())}
        let mut c=Command::new("/usr/bin/xdg-open");c.arg(target);c
    }else{let mut c=Command::new(target);c.args(argv);c};
    command.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    let mut child=command.spawn().map_err(|e|format!("Couldn't open {target}: {e}"))?;
    std::thread::spawn(move||{let _=child.wait();});Ok(())
}
pub fn reveal(path:&Path)->Result<(),String>{let dir=if path.is_dir(){path}else{path.parent().ok_or("No parent folder")?};shell_open(&dir.display().to_string(),"","open")}
pub fn run_quiet(exe:&str,args:&[&str])->Option<String>{
    let out=Command::new(exe).args(args).env("GIT_TERMINAL_PROMPT","0").output().ok()?;
    out.status.success().then(||String::from_utf8_lossy(&out.stdout).trim_end().to_string())
}
pub fn own_startup_entry(exe:&str)->Option<String>{
    for dir in [config_home().join("autostart"),PathBuf::from("/etc/xdg/autostart")]{
        let Ok(rd)=fs::read_dir(dir)else{continue};for file in rd.flatten(){
            let Ok(text)=fs::read_to_string(file.path())else{continue};
            if text.lines().any(|l|l.trim()=="Hidden=true"){continue}
            if text.lines().filter_map(|l|l.strip_prefix("Exec=")).any(|line|shell_words::split(line).ok().is_some_and(|v|v.first().is_some_and(|v|Path::new(v).file_name().is_some_and(|n|n==exe)))){return Some(file.file_name().to_string_lossy().into_owned())}
        }
    }None
}
pub fn autostart_path()->PathBuf{config_home().join("autostart/axentra-command.desktop")}
fn desktop_quote(value:&str)->Result<String,String>{
    if value.chars().any(char::is_control){return Err("Executable path contains a control character".into())}
    let mut out=String::from("\"");for c in value.chars(){match c{'\\'=>out.push_str("\\\\\\\\"),'"'|'$'|'`'=>{out.push_str("\\\\");out.push(c)},'%'=>out.push_str("%%"),_=>out.push(c)}}out.push('"');Ok(out)
}
pub fn autostart(on:bool)->Result<(),String>{
    if std::env::var_os("AXENTRA_COMMAND_HOME").is_some(){return Err("Autostart is disabled for isolated test profiles".into())}
    let path=autostart_path();if on{
        let exe=desktop_quote(&std::env::current_exe().map_err(|e|e.to_string())?.display().to_string())?;
        fs::create_dir_all(path.parent().unwrap()).map_err(|e|e.to_string())?;
        fs::write(path,format!("[Desktop Entry]\nType=Application\nName=Axentra Command\nExec={exe} --background\nIcon=axentra-command\nTerminal=false\n")).map_err(|e|e.to_string())
    }else{match fs::remove_file(path){Ok(())=>Ok(()),Err(e)if e.kind()==std::io::ErrorKind::NotFound=>Ok(()),Err(e)=>Err(e.to_string())}}
}
pub fn terminal(source:&Path,build:bool)->Result<(),String>{
    if build&&!source.join("Cargo.toml").is_file(){return Err("No Cargo.toml in the source folder".into())}
    let mut c=Command::new("/usr/bin/x-terminal-emulator");c.current_dir(source);
    if build{c.args(["-e","/bin/sh","-c","cargo build --release; result=$?; printf '\\nBuild exited %s. Press Enter to close.\\n' \"$result\"; read answer; exit \"$result\""]);}
    let mut child=c.spawn().map_err(|e|e.to_string())?;std::thread::spawn(move||{let _=child.wait();});Ok(())
}
#[cfg(test)]mod tests{
    use super::*;
    #[test]fn literal_launch_arguments(){let values=vec!["a b".into(),"$(touch /tmp/no)".into(),"quote\"here".into(),"".into()];assert_eq!(shell_words::split(&crate::quote_args(&values)).unwrap(),values);}
    #[test]fn process_detection_reads_native_executable(){let name=std::env::current_exe().unwrap().file_name().unwrap().to_string_lossy().to_lowercase();assert!(processes().get(&name).is_some_and(|n|*n>0));}
    #[test]fn desktop_rejects_injected_entries(){assert!(desktop_quote("/tmp/app\nHidden=true").is_err());assert_eq!(desktop_quote("/opt/app name").unwrap(),"\"/opt/app name\"");assert_eq!(desktop_quote("/tmp/100%app").unwrap(),"\"/tmp/100%%app\"");}
}
