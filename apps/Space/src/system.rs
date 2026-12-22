//! System cleanup: things only an administrator can delete. Space never runs
//! them itself; it shows how much each holds and the command to copy into a
//! terminal, where `sudo` asks for the password.
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::Command;
use crate::cleanup::Advice;

pub struct SysItem {
    pub name: &'static str,
    pub note: &'static str,
    pub advice: Advice,
    /// `None` when it can't be measured without admin rights.
    pub size: Option<u64>,
    pub command: String,
}

/// Bytes on disk under `path` (blocks, like the scan), not following symlinks.
/// `None` if `path` itself can't be read.
fn dir_bytes(path: &Path) -> Option<u64> {
    let mut total = 0;
    let mut stack = vec![path.to_path_buf()];
    let mut first = true;
    while let Some(dir) = stack.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(e) => e,
            Err(_) if first => return None,
            Err(_) => continue,
        };
        first = false;
        for e in entries.flatten() {
            let Ok(md) = e.path().symlink_metadata() else { continue };
            if md.is_dir() {
                stack.push(e.path());
            } else {
                total += md.blocks() * 512;
            }
        }
    }
    Some(total)
}

fn installed(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|paths| std::env::split_paths(&paths).any(|d| d.join(program).is_file()))
}

/// Old Snap revisions: (name, revision) of the disabled ones.
fn disabled_snaps() -> Vec<(String, String)> {
    let Ok(out) = Command::new("snap").args(["list", "--all"]).output() else { return Vec::new() };
    parse_disabled_snaps(&String::from_utf8_lossy(&out.stdout))
}

fn parse_disabled_snaps(list: &str) -> Vec<(String, String)> {
    list.lines()
        .skip(1)
        .filter_map(|line| {
            let cols: Vec<&str> = line.split_whitespace().collect();
            let notes = cols.last()?;
            if cols.len() >= 4 && notes.split(',').any(|n| n == "disabled") {
                Some((cols[0].to_string(), cols[2].to_string()))
            } else {
                None
            }
        })
        .collect()
}

/// Looks at the system once. It takes a moment (it asks `snap`), so it runs
/// off the UI thread.
pub fn probe() -> Vec<SysItem> {
    let mut out = Vec::new();

    let apt = Path::new("/var/cache/apt/archives");
    if let Ok(entries) = fs::read_dir(apt) {
        let size: u64 = entries
            .flatten()
            .filter(|e| e.path().extension().is_some_and(|x| x == "deb"))
            .filter_map(|e| e.metadata().ok())
            .map(|m| m.blocks() * 512)
            .sum();
        if size > 0 {
            out.push(SysItem {
                name: "Downloaded packages",
                advice: Advice::Safe,
                note: "Installers apt already used. It downloads them again if it needs them.",
                size: Some(size),
                command: "sudo apt-get clean".into(),
            });
        }
    }

    let journal = Path::new("/var/log/journal");
    if journal.is_dir() {
        out.push(SysItem {
            name: "System logs",
            advice: Advice::Safe,
            note: "Keeps the last two weeks of logs and deletes older ones. Size shown is all logs.",
            size: dir_bytes(journal),
            command: "sudo journalctl --vacuum-time=2weeks".into(),
        });
    }

    if installed("snap") {
        let old = disabled_snaps();
        if !old.is_empty() {
            let size = old
                .iter()
                .filter_map(|(n, r)| fs::metadata(format!("/var/lib/snapd/snaps/{n}_{r}.snap")).ok())
                .map(|m| m.blocks() * 512)
                .sum();
            let command = old
                .iter()
                .map(|(n, r)| format!("sudo snap remove {n} --revision={r}"))
                .collect::<Vec<_>>()
                .join(" && ");
            out.push(SysItem {
                name: "Old Snap versions",
                advice: Advice::Safe,
                note: "Earlier versions Snap keeps after updating an app. The current ones stay.",
                size: Some(size),
                command,
            });
        }
    }

    if installed("flatpak") {
        out.push(SysItem {
            name: "Unused Flatpak runtimes",
            advice: Advice::Review,
            note: "Runtimes no installed app needs. Flatpak lists them and asks before removing.",
            size: None,
            command: "flatpak uninstall --unused".into(),
        });
    }

    let crash = Path::new("/var/crash");
    if let Some(size) = dir_bytes(crash)
        && size > 0
    {
        out.push(SysItem {
            name: "Crash reports",
            advice: Advice::Safe,
            note: "Reports saved when a program crashed.",
            size: Some(size),
            command: "sudo rm -f /var/crash/*".into(),
        });
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_disabled_snaps() {
        let list = "Name    Version  Rev    Tracking       Publisher   Notes\n\
                    core22  2024     1621   latest/stable  canonical✓  base,disabled\n\
                    core22  2025     1748   latest/stable  canonical✓  base\n\
                    firefox 140.0    6400   latest/stable  mozilla✓    disabled\n\
                    snapd   2.68     24505  latest/stable  canonical✓  snapd\n";
        assert_eq!(
            parse_disabled_snaps(list),
            vec![("core22".into(), "1621".into()), ("firefox".into(), "6400".into())]
        );
    }
}
