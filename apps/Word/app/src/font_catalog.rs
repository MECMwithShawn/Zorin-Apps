//! Installed font families for the Font box, read from fontconfig on a worker thread
//! (`fc-list`), so start-up never waits for it. The document engine's own font system
//! (aw-text) can replace this source later without touching the ribbon.

use std::sync::mpsc;

/// Parse `fc-list --format '%{family[0]}\n'` output: unique names, sorted
/// case-insensitively, hidden (dot-prefixed) families dropped.
pub fn parse_fc_list(out: &str) -> Vec<String> {
    let mut names: Vec<String> = out
        .lines()
        .map(|l| l.split(',').next().unwrap_or("").trim().replace("\\-", "-"))
        .filter(|n| !n.is_empty() && !n.starts_with('.'))
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    names
}

/// The family list, loading in the background.
pub struct FontCatalog {
    families: Vec<String>,
    rx: Option<mpsc::Receiver<Vec<String>>>,
}

impl FontCatalog {
    /// Start loading; `wake` runs when the list is ready (to request a repaint).
    pub fn load(wake: impl Fn() + Send + 'static) -> Self {
        let (tx, rx) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("font-catalog".into())
            .spawn(move || {
                let out = crate::desktop::run("fc-list", &["--format", "%{family[0]}\n"])
                    .unwrap_or_default();
                let mut list = parse_fc_list(&out);
                if list.is_empty() {
                    // No fontconfig tools (fc-list missing or failing): the families the
                    // document engine finds in the system font folders itself.
                    list = aw_text::FontSystem::new().families();
                }
                let _ = tx.send(list);
                wake();
            });
        Self {
            families: Vec::new(),
            rx: spawned.is_ok().then_some(rx),
        }
    }

    /// A fixed list (tests, screenshots).
    pub fn fixed(families: Vec<String>) -> Self {
        Self { families, rx: None }
    }

    /// Pick up the background result, if it has arrived.
    pub fn poll(&mut self) {
        if let Some(rx) = &self.rx
            && let Ok(list) = rx.try_recv()
        {
            self.families = list;
            self.rx = None;
        }
    }

    /// Families found so far.
    pub fn families(&self) -> &[String] {
        &self.families
    }

    /// The list is still being read (the Font box says "Loading fonts..."; an empty list
    /// after that says no fonts were found).
    pub fn loading(&self) -> bool {
        self.rx.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fixed_list_is_not_loading() {
        let c = FontCatalog::fixed(Vec::new());
        assert!(!c.loading());
        assert!(c.families().is_empty());
    }

    #[test]
    fn fc_list_output_is_cleaned() {
        let out = "DejaVu Sans\nCarlito\ncarlito\n.Hidden\n\nNoto Sans,Noto Sans Regular\nIntos\\-Display\n";
        assert_eq!(
            parse_fc_list(out),
            ["Carlito", "DejaVu Sans", "Intos-Display", "Noto Sans"]
        );
    }
}
