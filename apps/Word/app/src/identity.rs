//! Product identity. Every name and ID is defined once here and derived from
//! [`PRODUCT_NAME`] (research/suite-conventions.md §2.2): the product name may have to
//! change, so nothing else in the code base spells it out.

/// Window title suffix, About box and menus.
pub const PRODUCT_NAME: &str = "Axentra Word";
/// Wayland `app_id`, X11 `WM_CLASS` class, `.desktop` id, `Icon=` and `StartupWMClass`.
pub const APP_ID: &str = "axentra-word";
/// Debian package name, `/usr/bin` symlink and doc directory.
pub const PACKAGE: &str = "axentra-word";
/// Axentra Command manifest id (also the `/opt/axentra/<id>` folder).
pub const COMMAND_ID: &str = "word";
/// Cargo `[[bin]]` name and Command `process` name.
pub const BINARY: &str = "AxentraWord";
/// Install prefix of the system package.
pub const INSTALL_DIR: &str = "/opt/axentra/word";
/// AppStream component id.
pub const APPSTREAM_ID: &str = "io.github.MECMwithShawn.AxentraWord";
/// Test/profile override: `AXENTRA_WORD_HOME=<dir>` puts config, data, cache and
/// runtime files under one disposable folder.
pub const HOME_ENV: &str = "AXENTRA_WORD_HOME";
/// Suite window-chrome smoke-test hook (research/suite-conventions.md §8.3).
pub const CHROME_REPORT_ENV: &str = "AXENTRA_CHROME_REPORT";
/// `--ui-smoke` report path (research/suite-conventions.md §8.4).
pub const UI_SMOKE_REPORT_ENV: &str = "AXENTRA_UI_SMOKE_REPORT";
/// Log level override (`error`, `warn`, `info`, `debug`, `trace`).
pub const LOG_ENV: &str = "AXENTRA_WORD_LOG";
/// Suite subfolder under the XDG base directories (`~/.config/axentra/word`).
pub const XDG_SUITE_DIR: &str = "axentra";
/// The application's folder inside [`XDG_SUITE_DIR`].
pub const XDG_APP_DIR: &str = COMMAND_ID;
/// Application version (the workspace version).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Debian package revision, set by `packaging/linux/package.py` at build time.
pub const PACKAGE_REVISION: Option<&str> = option_env!("AXENTRA_WORD_REVISION");

/// Version as the user sees it in About: the installed package version
/// (`0.1.0-3`) when built by the packager, else the plain app version.
pub fn display_version() -> String {
    match PACKAGE_REVISION {
        Some(rev) if !rev.is_empty() => format!("{VERSION}-{rev}"),
        _ => VERSION.to_string(),
    }
}
/// Name of the first untitled document, as in Word ("Document1").
pub const UNTITLED_PREFIX: &str = "Document";

/// The window title for a document: `"Document1 - Axentra Word"`, mirroring Word's
/// `"Document1 - Word"`.
pub fn window_title(document: &str) -> String {
    if document.is_empty() {
        PRODUCT_NAME.to_owned()
    } else {
        format!("{document} - {PRODUCT_NAME}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity_values_follow_the_suite() {
        assert_eq!(APP_ID, PACKAGE);
        assert_eq!(APP_ID, "axentra-word");
        assert_eq!(BINARY, "AxentraWord");
        assert_eq!(INSTALL_DIR, format!("/opt/axentra/{COMMAND_ID}"));
        assert!(APPSTREAM_ID.ends_with(BINARY));
    }

    #[test]
    fn window_title_matches_word_format() {
        assert_eq!(window_title("Document1"), "Document1 - Axentra Word");
        assert_eq!(window_title(""), "Axentra Word");
    }
}
