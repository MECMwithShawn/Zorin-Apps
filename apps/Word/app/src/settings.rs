//! User settings: `$XDG_CONFIG_HOME/axentra/word/settings.json`.
//!
//! Every struct is `#[serde(default)]`, so files written by older or newer versions load
//! (missing keys take defaults, unknown keys are ignored). Writes are atomic. A file that
//! does not parse is moved aside as `settings.json.bad` and defaults are used, so a corrupt
//! file never stops the app from starting.

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::paths;

/// Current schema version written to new files.
pub const SETTINGS_VERSION: u32 = 1;

/// Office Theme choice (File > Account / Options > General).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    /// Follow the desktop (portal `color-scheme`, then GNOME's key).
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeMode {
    /// Parse `light`, `dark` or `system` (case-insensitive).
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "system" | "auto" => Some(Self::System),
            "light" => Some(Self::Light),
            "dark" => Some(Self::Dark),
            _ => None,
        }
    }

    /// Label shown in Options and Account.
    pub fn label(self) -> &'static str {
        match self {
            Self::System => "Use system setting",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }
}

/// "Show measurements in units of" (Options > Advanced > Display).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MeasurementUnit {
    #[default]
    Inches,
    Centimeters,
    Millimeters,
    Points,
    Picas,
}

impl MeasurementUnit {
    /// Every unit, in Word's menu order.
    pub const ALL: [MeasurementUnit; 5] = [
        Self::Inches,
        Self::Centimeters,
        Self::Millimeters,
        Self::Points,
        Self::Picas,
    ];

    /// Menu label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Inches => "Inches",
            Self::Centimeters => "Centimeters",
            Self::Millimeters => "Millimeters",
            Self::Points => "Points",
            Self::Picas => "Picas",
        }
    }

    /// Points per unit.
    pub fn points(self) -> f32 {
        match self {
            Self::Inches => 72.0,
            Self::Centimeters => 72.0 / 2.54,
            Self::Millimeters => 72.0 / 25.4,
            Self::Points => 1.0,
            Self::Picas => 12.0,
        }
    }

    /// Unit suffix as Word prints it (`1"`, `2.54 cm`).
    pub fn suffix(self) -> &'static str {
        match self {
            Self::Inches => "\"",
            Self::Centimeters => " cm",
            Self::Millimeters => " mm",
            Self::Points => " pt",
            Self::Picas => " pi",
        }
    }

    /// Format a length given in points.
    pub fn format(self, points: f32) -> String {
        let value = points / self.points();
        let mut text = format!("{value:.2}");
        while text.contains('.') && (text.ends_with('0') || text.ends_with('.')) {
            text.pop();
        }
        if text == "-0" {
            text = "0".into();
        }
        format!("{text}{}", self.suffix())
    }

    /// Parse a typed length into points, as Word's boxes accept it: a bare number is in
    /// this unit; `"`, `in`, `cm`, `mm`, `pt`, `pi` and `li` (lines, 12 pt) suffixes override.
    pub fn parse_length(self, text: &str) -> Option<f32> {
        let t = text.trim().to_ascii_lowercase();
        let split = t
            .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-' || c == '+' || c == ','))
            .unwrap_or(t.len());
        let (num, unit) = t.split_at(split);
        let value: f32 = num.replace(',', ".").parse().ok()?;
        let per = match unit.trim() {
            "" => self.points(),
            "\"" | "in" | "inch" | "inches" => 72.0,
            "cm" => 72.0 / 2.54,
            "mm" => 72.0 / 25.4,
            "pt" | "pts" | "point" | "points" => 1.0,
            "pi" | "pica" | "picas" => 12.0,
            "li" | "line" | "lines" => 12.0,
            _ => return None,
        };
        let points = value * per;
        points.is_finite().then_some(points)
    }
}

/// AutoCorrect and AutoFormat As You Type (Options > Proofing > AutoCorrect Options).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AutoCorrectSettings {
    /// Replace "straight quotes" with “smart quotes”.
    pub smart_quotes: bool,
    /// Hyphens (--) with dash (—).
    pub dashes: bool,
    /// Capitalize first letter of sentences.
    pub capitalize_sentences: bool,
    /// Correct TWo INitial CApitals.
    pub two_initial_capitals: bool,
    /// Capitalize names of days.
    pub capitalize_days: bool,
    /// Replace text as you type: (c) ©, (r) ®, (tm) ™, :) ☺ ...
    pub replace_text: bool,
    /// Ordinals (1st) with superscript.
    pub ordinals: bool,
    /// Fractions (1/2) with fraction character (½).
    pub fractions: bool,
    /// Internet and network paths with hyperlinks.
    pub hyperlinks: bool,
    /// Automatic bulleted lists ("* ", "- ").
    pub bulleted_lists: bool,
    /// Automatic numbered lists ("1. ", "a) ").
    pub numbered_lists: bool,
    /// Border lines (---, ===, *** then Enter).
    pub border_lines: bool,
}

impl Default for AutoCorrectSettings {
    fn default() -> Self {
        Self {
            smart_quotes: true,
            dashes: true,
            capitalize_sentences: true,
            two_initial_capitals: true,
            capitalize_days: true,
            replace_text: true,
            ordinals: true,
            fractions: true,
            hyperlinks: true,
            bulleted_lists: true,
            numbered_lists: true,
            border_lines: true,
        }
    }
}

/// Options > Proofing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProofingSettings {
    pub check_spelling_as_you_type: bool,
    pub ignore_uppercase_words: bool,
    pub ignore_words_with_numbers: bool,
    pub ignore_internet_addresses: bool,
    /// Proofing language tag (Hunspell dictionary name), e.g. `en_US`.
    pub language: String,
    /// Word Count's "Include textboxes, footnotes and endnotes" (off, as in Word); the
    /// status bar count follows it.
    pub word_count_include_notes: bool,
}

impl Default for ProofingSettings {
    fn default() -> Self {
        Self {
            check_spelling_as_you_type: true,
            ignore_uppercase_words: true,
            ignore_words_with_numbers: true,
            ignore_internet_addresses: true,
            language: "en_US".into(),
            word_count_include_notes: false,
        }
    }
}

/// Options > Save.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SaveSettings {
    /// "Save AutoRecover information every N minutes".
    pub autorecover_enabled: bool,
    pub autorecover_minutes: u32,
    /// "Keep the last AutoRecovered version if I close without saving".
    pub keep_last_autorecovered: bool,
    /// Default local file location; `None` means the Documents folder.
    pub default_local_folder: Option<PathBuf>,
    /// AutoSave for local files: off by default (ARCHITECTURE.md product decision).
    pub autosave_default: bool,
}

impl Default for SaveSettings {
    fn default() -> Self {
        Self {
            autorecover_enabled: true,
            autorecover_minutes: 10,
            keep_last_autorecovered: true,
            default_local_folder: None,
            autosave_default: false,
        }
    }
}

impl SaveSettings {
    /// Word accepts 1..=120 minutes.
    pub fn clamped_minutes(&self) -> u32 {
        self.autorecover_minutes.clamp(1, 120)
    }
}

/// Options > Display ("Always show these formatting marks on the screen") and Advanced.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DisplaySettings {
    /// Show/Hide ¶ (Ctrl+Shift+8).
    pub show_all_marks: bool,
    pub show_tab_characters: bool,
    pub show_spaces: bool,
    pub show_paragraph_marks: bool,
    pub show_hidden_text: bool,
    pub show_object_anchors: bool,
    /// "Show white space between pages in Print Layout view".
    pub show_white_space: bool,
    /// Advanced > "Show crop marks".
    pub show_crop_marks: bool,
    /// View > Ruler (off by default, as in Word, but remembered).
    pub show_ruler: bool,
    /// View > Gridlines (Word's drawing grid).
    pub show_gridlines: bool,
    /// Table Layout > View Gridlines: dashed lines on borderless table cell edges (on
    /// by default, as in Word).
    pub show_table_gridlines: bool,
    /// Advanced > "Show measurements in units of".
    pub units: MeasurementUnit,
    /// Use a dark page in dark mode (Word's "Switch Modes"); the file keeps real colours.
    pub dark_page_in_dark_mode: bool,
}

impl Default for DisplaySettings {
    fn default() -> Self {
        Self {
            show_all_marks: false,
            show_tab_characters: false,
            show_spaces: false,
            show_paragraph_marks: false,
            show_hidden_text: false,
            show_object_anchors: true,
            show_white_space: true,
            show_crop_marks: true,
            show_ruler: false,
            show_gridlines: false,
            show_table_gridlines: true,
            units: MeasurementUnit::Inches,
            dark_page_in_dark_mode: false,
        }
    }
}

/// Options > Advanced > Cut, copy, and paste / Editing options.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct EditingSettings {
    pub typing_replaces_selection: bool,
    pub drag_and_drop_text: bool,
    pub ctrl_click_follows_hyperlink: bool,
    pub use_insert_key_for_overtype: bool,
    pub smart_cut_and_paste: bool,
    pub show_paste_options_button: bool,
}

impl Default for EditingSettings {
    fn default() -> Self {
        Self {
            typing_replaces_selection: true,
            drag_and_drop_text: true,
            ctrl_click_follows_hyperlink: true,
            use_insert_key_for_overtype: false,
            smart_cut_and_paste: true,
            show_paste_options_button: true,
        }
    }
}

/// Items of the status bar ("Customize Status Bar" right-click menu).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StatusBarSettings {
    pub page_number: bool,
    pub section: bool,
    pub line_number: bool,
    pub column: bool,
    pub word_count: bool,
    pub character_count: bool,
    pub spelling: bool,
    pub language: bool,
    pub track_changes: bool,
    pub caps_lock: bool,
    pub overtype: bool,
    pub focus: bool,
    pub view_shortcuts: bool,
    pub zoom_slider: bool,
    pub zoom: bool,
}

impl Default for StatusBarSettings {
    fn default() -> Self {
        Self {
            page_number: true,
            section: false,
            line_number: false,
            column: false,
            word_count: true,
            character_count: false,
            spelling: true,
            language: true,
            track_changes: false,
            caps_lock: false,
            overtype: false,
            focus: true,
            view_shortcuts: true,
            zoom_slider: true,
            zoom: true,
        }
    }
}

/// Ribbon presentation.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RibbonSettings {
    /// "Show tabs only" (Ctrl+F1).
    pub collapsed: bool,
    /// Hide the Quick Access Toolbar.
    pub hide_quick_access: bool,
    /// Optional Quick Access Toolbar buttons (Save, Undo and Redo are always shown).
    pub qat_new: bool,
    pub qat_open: bool,
    pub qat_print: bool,
}

/// Remembered window geometry.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WindowSettings {
    /// Inner size in logical points.
    pub size: Option<[f32; 2]>,
    pub maximized: bool,
}

/// All persisted settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub version: u32,
    /// Options > General > User name / Initials (also the document author).
    pub user_name: String,
    pub user_initials: String,
    pub theme: ThemeMode,
    pub ribbon: RibbonSettings,
    pub display: DisplaySettings,
    pub proofing: ProofingSettings,
    pub autocorrect: AutoCorrectSettings,
    pub save: SaveSettings,
    pub editing: EditingSettings,
    pub status_bar: StatusBarSettings,
    pub window: WindowSettings,
    /// Font Color quick-apply colour (0xRRGGBB); Word starts with red.
    pub last_font_color: u32,
    /// Highlight quick-apply colour (`w:highlight` name); Word starts with yellow.
    pub last_highlight: String,
    /// Shading quick-apply colour (0xRRGGBB), or `None` for "No Color".
    pub last_shading: Option<u32>,
    /// Recently used fonts (newest first) for the Font box.
    pub recent_fonts: Vec<String>,
    /// Recently inserted symbols (newest first) for Insert > Symbol.
    pub recent_symbols: Vec<char>,
}

impl Default for Settings {
    fn default() -> Self {
        let user_name = default_user_name();
        let user_initials = initials_of(&user_name);
        Self {
            version: SETTINGS_VERSION,
            user_name,
            user_initials,
            theme: ThemeMode::System,
            ribbon: RibbonSettings::default(),
            display: DisplaySettings::default(),
            proofing: ProofingSettings::default(),
            autocorrect: AutoCorrectSettings::default(),
            save: SaveSettings::default(),
            editing: EditingSettings::default(),
            status_bar: StatusBarSettings::default(),
            window: WindowSettings::default(),
            last_font_color: 0xFF0000,
            last_highlight: "yellow".into(),
            last_shading: None,
            recent_fonts: Vec::new(),
            recent_symbols: Vec::new(),
        }
    }
}

/// Why loading fell back to defaults.
#[derive(Debug)]
pub enum LoadIssue {
    /// The file could not be read (other than "not found").
    Io(io::Error),
    /// The file is not valid settings JSON; it was moved to the given path.
    Corrupt {
        error: serde_json::Error,
        moved_to: Option<PathBuf>,
    },
}

impl std::fmt::Display for LoadIssue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "could not read settings: {e}"),
            Self::Corrupt {
                error,
                moved_to: Some(p),
            } => {
                write!(
                    f,
                    "settings were not valid ({error}); the file was moved to {}",
                    p.display()
                )
            }
            Self::Corrupt {
                error,
                moved_to: None,
            } => write!(f, "settings were not valid ({error})"),
        }
    }
}

impl Settings {
    /// Maximum entries kept in [`Settings::recent_fonts`].
    pub const MAX_RECENT_FONTS: usize = 10;
    /// Maximum entries kept in [`Settings::recent_symbols`] (Word's Symbol drop-down grid).
    pub const MAX_RECENT_SYMBOLS: usize = 20;
    /// Largest remembered window side in logical points (a GL surface limit, as `--size`).
    pub const MAX_WINDOW_SIDE: f32 = 16384.0;

    /// Load from `path`. A missing file gives defaults silently; other problems give
    /// defaults plus a [`LoadIssue`] to log.
    pub fn load(path: &Path) -> (Self, Option<LoadIssue>) {
        let bytes = match std::fs::read(path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return (Self::default(), None),
            Err(e) => return (Self::default(), Some(LoadIssue::Io(e))),
        };
        match serde_json::from_slice::<Settings>(&bytes) {
            Ok(mut settings) => {
                settings.sanitize();
                (settings, None)
            }
            Err(error) => {
                let bad = path.with_extension("json.bad");
                let moved_to = std::fs::rename(path, &bad).ok().map(|()| bad);
                (
                    Self::default(),
                    Some(LoadIssue::Corrupt { error, moved_to }),
                )
            }
        }
    }

    /// Save atomically to `path`.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let mut json = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        json.push(b'\n');
        paths::write_atomic(path, &json)
    }

    /// Save this window's changes without undoing other windows' changes.
    ///
    /// Every window is its own process and holds its own copy of the settings, so a plain
    /// [`Settings::save`] from one window would overwrite, say, a theme another window just
    /// chose. `base` is what this window last loaded or saved; only the values that differ
    /// from it (compared key by key, recursing into sections) are written over the file's
    /// current contents. Returns the merged settings, which become the window's new copy
    /// and the next `base`.
    pub fn save_merged(&self, path: &Path, base: &Settings) -> io::Result<Settings> {
        // A missing or unreadable file has nothing worth keeping: write our copy whole.
        let disk = match Settings::load(path) {
            (disk, None) if path.exists() => disk,
            _ => {
                self.save(path)?;
                return Ok(self.clone());
            }
        };
        let to_value = |s: &Settings| serde_json::to_value(s).map_err(io::Error::other);
        let mut merged = to_value(&disk)?;
        merge_changes(&mut merged, &to_value(base)?, &to_value(self)?);
        let mut merged: Settings = serde_json::from_value(merged).map_err(io::Error::other)?;
        merged.sanitize();
        merged.save(path)?;
        Ok(merged)
    }

    /// Clamp values that a hand-edited file could make unusable.
    pub fn sanitize(&mut self) {
        self.version = SETTINGS_VERSION;
        self.save.autorecover_minutes = self.save.clamped_minutes();
        self.recent_fonts.retain(|f| !f.trim().is_empty());
        self.recent_fonts.truncate(Self::MAX_RECENT_FONTS);
        self.recent_symbols.truncate(Self::MAX_RECENT_SYMBOLS);
        if let Some([w, h]) = self.window.size
            && !(w.is_finite()
                && h.is_finite()
                && (1.0..=Self::MAX_WINDOW_SIDE).contains(&w)
                && (1.0..=Self::MAX_WINDOW_SIDE).contains(&h))
        {
            self.window.size = None;
        }
        if self.user_initials.chars().count() > 9 {
            self.user_initials = self.user_initials.chars().take(9).collect();
        }
    }

    /// Record a font in the "Recently Used Fonts" list.
    pub fn note_recent_font(&mut self, name: &str) {
        let name = name.trim();
        if name.is_empty() {
            return;
        }
        self.recent_fonts.retain(|f| !f.eq_ignore_ascii_case(name));
        self.recent_fonts.insert(0, name.to_owned());
        self.recent_fonts.truncate(Self::MAX_RECENT_FONTS);
    }

    /// Record a symbol in the Symbol drop-down's recent grid.
    pub fn note_recent_symbol(&mut self, symbol: char) {
        self.recent_symbols.retain(|&c| c != symbol);
        self.recent_symbols.insert(0, symbol);
        self.recent_symbols.truncate(Self::MAX_RECENT_SYMBOLS);
    }
}

/// Three-way merge for [`Settings::save_merged`]: copy into `theirs` every value where
/// `mine` differs from `base`. Objects present on all three sides are merged key by key;
/// anything else (numbers, strings, lists) is replaced whole.
fn merge_changes(
    theirs: &mut serde_json::Value,
    base: &serde_json::Value,
    mine: &serde_json::Value,
) {
    use serde_json::Value;
    if mine == base {
        return;
    }
    match (theirs, base, mine) {
        (Value::Object(t), Value::Object(b), Value::Object(m)) => {
            for (key, mine_v) in m {
                match (t.get_mut(key), b.get(key)) {
                    (Some(t_v), Some(b_v)) => merge_changes(t_v, b_v, mine_v),
                    (None, _) | (_, None) => {
                        t.insert(key.clone(), mine_v.clone());
                    }
                }
            }
        }
        (t, _, m) => *t = m.clone(),
    }
}

/// The login's full name from the password database (GECOS), else the login name.
pub fn default_user_name() -> String {
    gecos_name()
        .or_else(|| std::env::var("USER").ok())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "User".into())
}

/// Word's initials rule: the first letter of each word of the name, upper-cased.
pub fn initials_of(name: &str) -> String {
    let initials: String = name
        .split(|c: char| c.is_whitespace() || c == '-' || c == '.')
        .filter_map(|word| word.chars().find(|c| c.is_alphabetic()))
        .flat_map(char::to_uppercase)
        .take(9)
        .collect();
    if initials.is_empty() {
        "U".into()
    } else {
        initials
    }
}

fn gecos_name() -> Option<String> {
    let mut buf = vec![0u8; 4096];
    let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
    let mut result: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: valid buffers for the call; strings point into `buf` on success.
    let rc = unsafe {
        libc::getpwuid_r(
            paths::euid(),
            &mut pwd,
            buf.as_mut_ptr().cast(),
            buf.len(),
            &mut result,
        )
    };
    if rc != 0 || result.is_null() || pwd.pw_gecos.is_null() {
        return None;
    }
    // SAFETY: pw_gecos is NUL-terminated inside `buf`.
    let gecos = unsafe { std::ffi::CStr::from_ptr(pwd.pw_gecos) }.to_string_lossy();
    let name = gecos.split(',').next().unwrap_or("").trim().to_owned();
    (!name.is_empty()).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::temp_dir;

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn round_trip_preserves_every_field() {
        let dir = temp_dir("settings-roundtrip");
        let path = dir.join("settings.json");
        let mut s = Settings::default();
        s.user_name = "Ada Lovelace".into();
        s.user_initials = "AL".into();
        s.theme = ThemeMode::Dark;
        s.ribbon.collapsed = true;
        s.display.show_ruler = true;
        s.display.units = MeasurementUnit::Centimeters;
        s.save.autorecover_minutes = 5;
        s.save.default_local_folder = Some(PathBuf::from("/srv/docs"));
        s.autocorrect.smart_quotes = false;
        s.status_bar.line_number = true;
        s.window.size = Some([1400.0, 900.0]);
        s.last_font_color = 0x0070C0;
        s.note_recent_font("Carlito");
        s.note_recent_symbol('€');
        s.save(&path).unwrap();
        let (loaded, issue) = Settings::load(&path);
        assert!(issue.is_none());
        assert_eq!(loaded, s);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[allow(clippy::field_reassign_with_default)]
    fn windows_merge_their_changes_instead_of_overwriting() {
        let dir = temp_dir("settings-merge");
        let path = dir.join("settings.json");
        let mut start = Settings::default();
        start.user_name = "Ada".into();
        start.save(&path).unwrap();
        let (base, _) = Settings::load(&path);

        // Window A switches to Dark and turns the ruler on.
        let mut a = base.clone();
        a.theme = ThemeMode::Dark;
        a.display.show_ruler = true;
        let a_saved = a.save_merged(&path, &base).unwrap();
        assert_eq!(a_saved.theme, ThemeMode::Dark);

        // Window B, still holding the old copy, only resizes and uses a font.
        let mut b = base.clone();
        b.window.size = Some([1500.0, 950.0]);
        b.note_recent_font("Carlito");
        let b_saved = b.save_merged(&path, &base).unwrap();

        let (on_disk, issue) = Settings::load(&path);
        assert!(issue.is_none());
        assert_eq!(on_disk, b_saved);
        assert_eq!(
            on_disk.theme,
            ThemeMode::Dark,
            "A's theme survives B's save"
        );
        assert!(
            on_disk.display.show_ruler,
            "nested sections merge key by key"
        );
        assert_eq!(on_disk.window.size, Some([1500.0, 950.0]));
        assert_eq!(on_disk.recent_fonts, ["Carlito"]);
        assert_eq!(on_disk.user_name, "Ada");

        // A setting changed back to its old value is written too.
        let mut b2 = b_saved.clone();
        b2.theme = ThemeMode::System;
        let merged = b2.save_merged(&path, &b_saved).unwrap();
        assert_eq!(merged.theme, ThemeMode::System);

        // A missing file is simply written.
        std::fs::remove_file(&path).unwrap();
        let fresh = b2.save_merged(&path, &b_saved).unwrap();
        assert_eq!(fresh, b2);
        assert_eq!(Settings::load(&path).0, b2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn absurd_window_sizes_are_dropped() {
        let mut s = Settings::default();
        s.window.size = Some([1e9, 900.0]);
        s.sanitize();
        assert_eq!(s.window.size, None);
        s.window.size = Some([0.0, 900.0]);
        s.sanitize();
        assert_eq!(s.window.size, None);
        s.window.size = Some([1280.0, 860.0]);
        s.sanitize();
        assert_eq!(s.window.size, Some([1280.0, 860.0]));
    }

    #[test]
    fn missing_file_gives_defaults_without_issue() {
        let dir = temp_dir("settings-missing");
        let (s, issue) = Settings::load(&dir.join("nope.json"));
        assert!(issue.is_none());
        assert_eq!(s.save.autorecover_minutes, 10);
        assert!(!s.save.autosave_default, "AutoSave is off by default");
        assert_eq!(s.last_font_color, 0xFF0000);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn partial_and_unknown_keys_load() {
        let dir = temp_dir("settings-partial");
        let path = dir.join("settings.json");
        std::fs::write(
            &path,
            r#"{"theme":"light","future_key":42,"save":{"autorecover_minutes":500}}"#,
        )
        .unwrap();
        let (s, issue) = Settings::load(&path);
        assert!(issue.is_none());
        assert_eq!(s.theme, ThemeMode::Light);
        assert_eq!(s.save.autorecover_minutes, 120, "clamped");
        assert!(
            s.save.autorecover_enabled,
            "missing nested keys take defaults"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_file_is_moved_aside() {
        let dir = temp_dir("settings-corrupt");
        let path = dir.join("settings.json");
        std::fs::write(&path, b"{not json").unwrap();
        let (s, issue) = Settings::load(&path);
        assert_eq!(
            s,
            Settings {
                ..Settings::default()
            }
        );
        match issue {
            Some(LoadIssue::Corrupt {
                moved_to: Some(p), ..
            }) => assert!(p.exists()),
            other => panic!("unexpected {other:?}"),
        }
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recent_lists_are_deduplicated_and_bounded() {
        let mut s = Settings::default();
        for i in 0..15 {
            s.note_recent_font(&format!("Font {i}"));
        }
        s.note_recent_font("font 3");
        assert_eq!(s.recent_fonts.len(), Settings::MAX_RECENT_FONTS);
        assert_eq!(s.recent_fonts[0], "font 3");
        assert_eq!(
            s.recent_fonts
                .iter()
                .filter(|f| f.eq_ignore_ascii_case("font 3"))
                .count(),
            1
        );
        for c in 'a'..='z' {
            s.note_recent_symbol(c);
        }
        s.note_recent_symbol('z');
        assert_eq!(s.recent_symbols.len(), Settings::MAX_RECENT_SYMBOLS);
        assert_eq!(s.recent_symbols[0], 'z');
    }

    #[test]
    fn initials_follow_word() {
        assert_eq!(initials_of("Ada K Lovelace"), "AKL");
        assert_eq!(initials_of("jean-luc picard"), "JLP");
        assert_eq!(initials_of(""), "U");
    }

    #[test]
    fn units_format_like_word() {
        assert_eq!(MeasurementUnit::Inches.format(72.0), "1\"");
        assert_eq!(MeasurementUnit::Inches.format(36.0), "0.5\"");
        assert_eq!(MeasurementUnit::Centimeters.format(72.0), "2.54 cm");
        assert_eq!(MeasurementUnit::Points.format(8.0), "8 pt");
        assert_eq!(MeasurementUnit::Inches.format(0.0), "0\"");
    }

    #[test]
    fn units_parse_like_word() {
        let inch = MeasurementUnit::Inches;
        assert_eq!(inch.parse_length("1"), Some(72.0));
        assert_eq!(inch.parse_length("0.5\""), Some(36.0));
        assert_eq!(inch.parse_length("12 pt"), Some(12.0));
        assert!((inch.parse_length("2.54 cm").unwrap() - 72.0).abs() < 1e-3);
        assert_eq!(MeasurementUnit::Points.parse_length("8"), Some(8.0));
        assert_eq!(inch.parse_length("1 li"), Some(12.0));
        assert_eq!(inch.parse_length("abc"), None);
        assert_eq!(inch.parse_length("3 furlongs"), None);
        assert_eq!(inch.parse_length(""), None);
    }

    #[test]
    fn theme_parse() {
        assert_eq!(ThemeMode::parse("Dark"), Some(ThemeMode::Dark));
        assert_eq!(ThemeMode::parse("system"), Some(ThemeMode::System));
        assert_eq!(ThemeMode::parse("blue"), None);
    }
}
