// The Axentra Command mark and the suite icons shown on the app cards, both from the shared
// suite icon set in the Glass + Precision style (tools/suite-icons/src/suite.rs).
// Shared with build.rs through include!, so it uses only std.

include!("../tools/suite-icons/src/suite.rs");

/// n x n RGBA of Command's own mark (window, tray, .ico).
pub fn logo_rgba(n: usize) -> Vec<u8> {
    rgba("command", n)
}

/// The suite icon for an app id, when the set has one.
#[allow(dead_code)]
pub fn suite_rgba(id: &str, n: usize) -> Option<Vec<u8>> {
    APPS.contains(&id).then(|| rgba(id, n))
}
