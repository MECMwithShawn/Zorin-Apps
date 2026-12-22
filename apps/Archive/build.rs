// Embeds the Axentra Zip icon (Icon Kit: assets/zip.ico) and a VERSIONINFO built from the
// crate version, so Explorer, the installer and Axentra Command can read it.

fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") { return; }
    // The static WebView2 loader calls registry and ETW APIs from Advapi32.
    println!("cargo:rustc-link-lib=advapi32");
    let version = std::env::var("CARGO_PKG_VERSION").unwrap();
    let mut parts = version
        .split(['.', '-'])
        .map(|p| p.parse::<u16>().unwrap_or(0));
    let (a, b, c) = (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    );
    let manifest = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let icon = manifest
        .join("assets/zip.ico")
        .display()
        .to_string()
        .replace('\\', "/");
    let rc = format!(
        r#"1 ICON "{icon}"
1 VERSIONINFO
FILEVERSION {a},{b},{c},0
PRODUCTVERSION {a},{b},{c},0
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "Axentra\0"
      VALUE "FileDescription", "Axentra Zip\0"
      VALUE "FileVersion", "{version}\0"
      VALUE "InternalName", "AxentraZip.exe\0"
      VALUE "OriginalFilename", "AxentraZip.exe\0"
      VALUE "ProductName", "Axentra Zip\0"
      VALUE "ProductVersion", "{version}\0"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
    );
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("app.rc");
    std::fs::write(&out, rc).unwrap();
    println!("cargo:rerun-if-changed=assets/zip.ico");
    println!("cargo:rerun-if-changed=build.rs");
    embed_resource::compile(&out, embed_resource::NONE);
}
