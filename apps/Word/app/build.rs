//! Build-time asset embedding.
//!
//! * `icons.rs`: `icon_svg(name)` and `ICON_NAMES` for every `assets/icons/*.svg`, so adding
//!   an icon is just dropping a file into `assets/icons/` (suite pattern from Axentra
//!   Outlook's `crates/axentra-ui/build.rs`).
//! * `window_icon.rs`: `WINDOW_ICON_PNG`, the 256 px window icon. The packaging asset
//!   (`../assets/icons/hicolor/256x256/apps/axentra-word.png`, rendered from the suite icon
//!   master) wins when it exists at build time; otherwise the copy in `app/assets/` is used.
//!   `main.rs` falls back to a generated icon if neither decodes.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

fn main() {
    let manifest =
        PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    write_icons(&manifest.join("assets/icons"), &out_dir.join("icons.rs"));
    write_window_icon(&manifest, &out_dir.join("window_icon.rs"));
}

fn write_icons(dir: &Path, dest: &Path) {
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut names: Vec<(String, String)> = std::fs::read_dir(dir)
        .expect("assets/icons directory")
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "svg"))
        .filter_map(|path| {
            println!("cargo:rerun-if-changed={}", path.display());
            let stem = path.file_stem()?.to_str()?.to_owned();
            Some((stem, path.display().to_string()))
        })
        .collect();
    names.sort();

    let mut out = String::from(
        "/// SVG markup for an icon name such as `\"text_bold\"`, or `None` if unknown.\n\
         pub fn icon_svg(name: &str) -> Option<&'static str> {\n    match name {\n",
    );
    for (name, path) in &names {
        writeln!(out, "        {name:?} => Some(include_str!({path:?})),")
            .expect("write to String");
    }
    out.push_str("        _ => None,\n    }\n}\n\n/// Every embedded icon name, sorted.\npub const ICON_NAMES: &[&str] = &[\n");
    for (name, _) in &names {
        writeln!(out, "    {name:?},").expect("write to String");
    }
    out.push_str("];\n");
    std::fs::write(dest, out).expect("write icons.rs");
}

fn write_window_icon(manifest: &Path, dest: &Path) {
    let packaging = manifest.join("../assets/icons/hicolor/256x256/apps/axentra-word.png");
    let bundled = manifest.join("assets/axentra-word-256.png");
    let chosen = if packaging.is_file() {
        Some(packaging)
    } else {
        bundled.is_file().then_some(bundled)
    };
    let body = match chosen {
        Some(path) => {
            println!("cargo:rerun-if-changed={}", path.display());
            format!(
                "/// The 256 px window icon PNG chosen at build time.\n\
                 pub const WINDOW_ICON_PNG: Option<&[u8]> = Some(include_bytes!({:?}));\n",
                path.display().to_string()
            )
        }
        None => "/// No window icon PNG was available at build time.\npub const WINDOW_ICON_PNG: Option<&[u8]> = None;\n"
            .to_owned(),
    };
    std::fs::write(dest, body).expect("write window_icon.rs");
}
