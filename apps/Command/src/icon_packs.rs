//! The Linux icon picker uses the same per-user packs as the desktop switcher.
use serde_json::Value;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pack {
    Original,
    NeonEtching,
    Restore,
}

impl Pack {
    pub fn parse(id: &str) -> Option<Self> {
        match id {
            "original" => Some(Self::Original),
            "neon-etching" => Some(Self::NeonEtching),
            "restore" => Some(Self::Restore),
            _ => None,
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::Original => "original",
            Self::NeonEtching => "neon-etching",
            Self::Restore => "restore",
        }
    }
}

fn root() -> Option<PathBuf> {
    let from_env = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    if let Some(home) = from_env("AXENTRA_COMMAND_HOME") {
        return Some(home.join("icon-packs"));
    }
    // Follow the Linux installer. The older Command profile may use a different directory.
    let data = from_env("XDG_DATA_HOME")
        .or_else(|| from_env("HOME").map(|home| home.join(".local/share")))?;
    Some(data.join("axentra/command/icon-packs"))
}

fn active(dir: &Path) -> Pack {
    let Some(saved) = fs::read(dir.join("selection.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
    else {
        return Pack::Restore;
    };
    match saved["pack"].as_str() {
        Some(id) => Pack::parse(id).unwrap_or(Pack::Restore),
        // The first switcher stored the saved app entries directly and only applied Neon Etching.
        None if saved
            .as_object()
            .is_some_and(|entries| !entries.is_empty() && !entries.contains_key("entries")) =>
        {
            Pack::NeonEtching
        }
        None => Pack::Restore,
    }
}

pub fn installed_pack() -> Option<Pack> {
    let dir = root()?;
    [
        "switch-pack.py",
        "original/manifest.json",
        "neon-etching/manifest.json",
    ]
    .iter()
    .all(|file| dir.join(file).is_file())
    .then(|| active(&dir))
}

pub fn switch(pack: Pack) -> Result<Pack, String> {
    installed_pack().ok_or("Install Axentra Icon Packs before switching.")?;
    let dir = root().ok_or("Could not locate the Axentra icon packs.")?;
    let output = Command::new("/usr/bin/python3")
        .arg("-I")
        .arg(dir.join("switch-pack.py"))
        .arg(pack.id())
        .output()
        .map_err(|_| "Couldn't start the Axentra icon switcher.")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(stderr
            .lines()
            .find_map(|line| line.strip_prefix("Axentra Icon Packs: "))
            .unwrap_or("Couldn't apply the icon pack.")
            .to_owned());
    }
    let selected = active(&dir);
    if selected != pack {
        return Err("The icon pack selection could not be verified.".to_owned());
    }
    Ok(selected)
}

fn pack_asset(dir: &Path, pack: Pack, id: &str) -> Option<(&'static str, Vec<u8>)> {
    if pack == Pack::Restore {
        return None;
    }
    let pack_dir = dir.join(pack.id()).canonicalize().ok()?;
    let manifest: Value =
        serde_json::from_slice(&fs::read(pack_dir.join("manifest.json")).ok()?).ok()?;
    let asset = manifest["assets"]
        .as_array()?
        .iter()
        .find(|entry| entry["id"].as_str() == Some(id))?;
    let relative = match pack {
        Pack::Original => asset["hidpi"]["file"]
            .as_str()
            .or_else(|| asset["primary"]["file"].as_str())?,
        Pack::NeonEtching => asset["file"].as_str()?,
        Pack::Restore => return None,
    };
    let file = pack_dir.join(relative).canonicalize().ok()?;
    if !file.starts_with(pack_dir.join("icons")) && !file.starts_with(pack_dir.join("icons-hidpi"))
    {
        return None;
    }
    let mime = match file.extension()?.to_str()? {
        "png" => "image/png",
        "svg" => "image/svg+xml",
        _ => return None,
    };
    let mut bytes = Vec::new();
    const MAX_ICON_BYTES: u64 = 8 << 20;
    let mut file = fs::File::open(file).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    file.by_ref()
        .take(MAX_ICON_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() as u64 <= MAX_ICON_BYTES).then_some((mime, bytes))
}

pub fn icon(id: &str) -> Option<(&'static str, Vec<u8>)> {
    let dir = root()?;
    pack_asset(&dir, active(&dir), id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_pack_ids_are_accepted() {
        for pack in [Pack::Original, Pack::NeonEtching, Pack::Restore] {
            assert_eq!(Pack::parse(pack.id()), Some(pack));
        }
        assert_eq!(Pack::parse("--help"), None);
        assert_eq!(Pack::parse("../original"), None);
    }

    #[test]
    fn assets_must_be_inside_the_selected_pack_icon_folders() {
        let dir =
            std::env::temp_dir().join(format!("axentra-icon-pack-test-{}", std::process::id()));
        fs::create_dir_all(dir.join("neon-etching/icons")).unwrap();
        fs::write(dir.join("outside.png"), b"outside").unwrap();
        fs::write(dir.join("neon-etching/icons/test.svg"), b"<svg/>").unwrap();
        fs::write(
            dir.join("neon-etching/manifest.json"),
            br#"{"assets":[
            {"id":"vault","file":"icons/test.svg"}, {"id":"escape","file":"../outside.png"}
        ]}"#,
        )
        .unwrap();
        assert_eq!(
            pack_asset(&dir, Pack::NeonEtching, "vault"),
            Some(("image/svg+xml", b"<svg/>".to_vec()))
        );
        assert!(pack_asset(&dir, Pack::NeonEtching, "escape").is_none());
        assert!(pack_asset(&dir, Pack::Restore, "vault").is_none());
        fs::remove_dir_all(dir).unwrap();
    }
}
