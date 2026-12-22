//! Where dictionaries and the custom dictionary live.
//!
//! Follows the suite rules (research/GAPS.md §2.6): XDG variables are honoured only when they
//! hold absolute paths, and `AXENTRA_WORD_HOME=<dir>` moves every per-user location under
//! `<dir>` (`<dir>/config`, `<dir>/data`) for tests and disposable profiles.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

/// Environment variable that relocates all per-user Axentra Word folders.
pub const HOME_ENV: &str = "AXENTRA_WORD_HOME";

/// System folders searched for Hunspell dictionaries, after the per-user folder and `DICPATH`.
pub const SYSTEM_DICTIONARY_DIRS: &[&str] = &[
    "/usr/share/hunspell",
    "/usr/share/myspell",
    "/usr/share/myspell/dicts",
];

/// File name of the custom dictionary inside the config folder.
pub const CUSTOM_DICTIONARY_FILE: &str = "custom.dic";

/// The `.aff`/`.dic` pair found for a language.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DictionaryFiles {
    /// Language tag in BCP 47 form, taken from the file name ("en_US.aff" gives "en-US").
    pub lang: String,
    /// The affix file.
    pub aff: PathBuf,
    /// The word list.
    pub dic: PathBuf,
}

/// Reads an environment variable, keeping it only when it is a non-empty absolute path.
fn absolute(value: Option<OsString>) -> Option<PathBuf> {
    let path = PathBuf::from(value?);
    path.is_absolute().then_some(path)
}

/// `$XDG_CONFIG_HOME/axentra/word` (or `<AXENTRA_WORD_HOME>/config`) for a given environment.
pub(crate) fn config_dir_with(env: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    if let Some(home) = absolute(env(HOME_ENV)) {
        return Some(home.join("config"));
    }
    if let Some(xdg) = absolute(env("XDG_CONFIG_HOME")) {
        return Some(xdg.join("axentra/word"));
    }
    absolute(env("HOME")).map(|home| home.join(".config/axentra/word"))
}

/// `$XDG_DATA_HOME/axentra/word` (or `<AXENTRA_WORD_HOME>/data`) for a given environment.
pub(crate) fn data_dir_with(env: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    if let Some(home) = absolute(env(HOME_ENV)) {
        return Some(home.join("data"));
    }
    if let Some(xdg) = absolute(env("XDG_DATA_HOME")) {
        return Some(xdg.join("axentra/word"));
    }
    absolute(env("HOME")).map(|home| home.join(".local/share/axentra/word"))
}

/// The dictionary search path for a given environment: the per-user folder, then each
/// absolute `DICPATH` entry (Hunspell's own variable), then [`SYSTEM_DICTIONARY_DIRS`].
pub(crate) fn search_path_with(env: &dyn Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(data) = data_dir_with(env) {
        dirs.push(data.join("dictionaries"));
    }
    if let Some(dicpath) = env("DICPATH") {
        dirs.extend(std::env::split_paths(&dicpath).filter(|p| p.is_absolute()));
    }
    dirs.extend(SYSTEM_DICTIONARY_DIRS.iter().map(PathBuf::from));
    let mut seen = std::collections::HashSet::new();
    dirs.retain(|d| seen.insert(d.clone()));
    dirs
}

fn process_env(name: &str) -> Option<OsString> {
    std::env::var_os(name)
}

/// Where "Add to Dictionary" saves words: `~/.config/axentra/word/custom.dic`
/// (`$XDG_CONFIG_HOME`, or `<AXENTRA_WORD_HOME>/config/custom.dic`). `None` when neither
/// `AXENTRA_WORD_HOME`, `XDG_CONFIG_HOME` nor `HOME` is an absolute path.
pub fn default_custom_dictionary_path() -> Option<PathBuf> {
    config_dir_with(&process_env).map(|dir| dir.join(CUSTOM_DICTIONARY_FILE))
}

/// Folders searched for `<lang>.aff`/`<lang>.dic`, in priority order. The first entry is the
/// per-user folder `~/.local/share/axentra/word/dictionaries` (moved by
/// `AXENTRA_WORD_HOME`), so a dictionary placed there overrides the system one.
pub fn dictionary_search_path() -> Vec<PathBuf> {
    search_path_with(&process_env)
}

/// Splits a language tag into Hunspell file-name form: "en-us" gives "en_US",
/// "sr-latn-rs" gives "sr_Latn_RS". `None` for anything that is not a plausible tag, which
/// also keeps path separators and ".." out of file names.
pub(crate) fn hunspell_stem(lang: &str) -> Option<String> {
    let lang = lang.trim();
    if lang.is_empty() || lang.len() > 35 {
        return None;
    }
    let mut parts = Vec::new();
    for (i, part) in lang.split(['-', '_']).enumerate() {
        if part.is_empty() || part.len() > 8 || !part.chars().all(|c| c.is_ascii_alphanumeric()) {
            return None;
        }
        let part = if i == 0 {
            if !part.chars().all(|c| c.is_ascii_alphabetic()) {
                return None;
            }
            part.to_ascii_lowercase()
        } else if part.len() == 4 && part.chars().all(|c| c.is_ascii_alphabetic()) {
            let lower = part.to_ascii_lowercase();
            let mut script = lower[..1].to_ascii_uppercase();
            script.push_str(&lower[1..]);
            script
        } else if part.len() == 2 || (part.len() == 3 && part.chars().all(|c| c.is_ascii_digit())) {
            part.to_ascii_uppercase()
        } else {
            part.to_owned()
        };
        parts.push(part);
    }
    Some(parts.join("_"))
}

/// Converts a Hunspell file stem to a BCP 47-style tag ("en_US" gives "en-US").
pub(crate) fn tag_from_stem(stem: &str) -> String {
    stem.replace('_', "-")
}

/// The dictionary in `dir` whose file stem normalises to `stem` (already in
/// [`hunspell_stem`] form). The canonical name (`en_US.aff`) is tried first; other spellings
/// of the same tag (`en_us.aff`, `sr-Latn.aff`) are found by listing the folder. The result
/// is labelled with the normalised tag, so it matches what [`available_languages_in`]
/// reports.
fn pair_in(dir: &Path, stem: &str) -> Option<DictionaryFiles> {
    pair_named(dir, stem, stem).or_else(|| {
        stems_in(dir)
            .into_iter()
            .find(|file_stem| {
                file_stem != stem && hunspell_stem(file_stem).as_deref() == Some(stem)
            })
            .and_then(|file_stem| pair_named(dir, &file_stem, stem))
    })
}

/// The pair `<dir>/<file_stem>.aff` + `<dir>/<file_stem>.dic`, when both are files,
/// labelled with the tag of the normalised `stem`.
fn pair_named(dir: &Path, file_stem: &str, stem: &str) -> Option<DictionaryFiles> {
    let aff = dir.join(format!("{file_stem}.aff"));
    let dic = dir.join(format!("{file_stem}.dic"));
    (aff.is_file() && dic.is_file()).then(|| DictionaryFiles {
        lang: tag_from_stem(stem),
        aff,
        dic,
    })
}

/// Stems of every complete dictionary pair in `dir`, sorted.
fn stems_in(dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut stems: Vec<String> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let stem = name.strip_suffix(".aff")?;
            (!stem.is_empty()
                && !stem.starts_with('.')
                && dir.join(format!("{stem}.dic")).is_file())
            .then(|| stem.to_owned())
        })
        .collect();
    stems.sort();
    stems
}

/// Finds the dictionary for `lang` in `dirs` (earlier folders win).
///
/// An exact match ("en-US" → `en_US`) is preferred. A tag without a region ("en", "de")
/// also accepts the main regional dictionary (`en_US`, `de_DE`) and then any other one for
/// that language. A tag with a region never falls back to another region: Word shows no
/// spelling marks for a language whose dictionary is missing.
pub fn find_dictionary(lang: &str, dirs: &[PathBuf]) -> Option<DictionaryFiles> {
    let stem = hunspell_stem(lang)?;
    for dir in dirs {
        if let Some(found) = pair_in(dir, &stem) {
            return Some(found);
        }
    }
    if stem.contains('_') {
        return None;
    }
    let main_region = match stem.as_str() {
        "en" => "en_US".to_owned(),
        "pt" => "pt_PT".to_owned(),
        "sv" => "sv_SE".to_owned(),
        "da" => "da_DK".to_owned(),
        "nb" => "nb_NO".to_owned(),
        "el" => "el_GR".to_owned(),
        "cs" => "cs_CZ".to_owned(),
        "uk" => "uk_UA".to_owned(),
        other => format!("{other}_{}", other.to_ascii_uppercase()),
    };
    for dir in dirs {
        if let Some(found) = pair_in(dir, &main_region) {
            return Some(found);
        }
    }
    let prefix = format!("{stem}_");
    for dir in dirs {
        let other = stems_in(dir).into_iter().find_map(|file_stem| {
            let normalized = hunspell_stem(&file_stem)?;
            normalized
                .starts_with(&prefix)
                .then_some((file_stem, normalized))
        });
        if let Some((file_stem, normalized)) = other {
            return pair_named(dir, &file_stem, &normalized);
        }
    }
    None
}

/// Language tags of every dictionary in `dirs`, sorted and without duplicates.
///
/// Tags are normalised the way [`find_dictionary`] reads them, so every tag listed here
/// loads: `en_us.aff` is listed as "en-US" and `sr-Latn.aff` as "sr-Latn".
pub fn available_languages_in(dirs: &[PathBuf]) -> Vec<String> {
    let mut tags: Vec<String> = dirs
        .iter()
        .flat_map(|dir| stems_in(dir))
        .filter_map(|stem| hunspell_stem(&stem))
        .map(|stem| tag_from_stem(&stem))
        .collect();
    tags.sort();
    tags.dedup();
    tags
}

/// Language tags of every dictionary on [`dictionary_search_path`].
pub fn available_languages() -> Vec<String> {
    available_languages_in(&dictionary_search_path())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;
    use std::collections::HashMap;

    fn env_of(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let map: HashMap<String, OsString> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), OsString::from(*v)))
            .collect();
        move |name| map.get(name).cloned()
    }

    #[test]
    fn config_and_data_dirs_follow_the_suite_rules() {
        let env = env_of(&[("HOME", "/home/u")]);
        assert_eq!(
            config_dir_with(&env),
            Some(PathBuf::from("/home/u/.config/axentra/word"))
        );
        assert_eq!(
            data_dir_with(&env),
            Some(PathBuf::from("/home/u/.local/share/axentra/word"))
        );

        let env = env_of(&[
            ("HOME", "/home/u"),
            ("XDG_CONFIG_HOME", "/cfg"),
            ("XDG_DATA_HOME", "/data"),
        ]);
        assert_eq!(
            config_dir_with(&env),
            Some(PathBuf::from("/cfg/axentra/word"))
        );
        assert_eq!(
            data_dir_with(&env),
            Some(PathBuf::from("/data/axentra/word"))
        );

        // Relative XDG values are ignored.
        let env = env_of(&[("HOME", "/home/u"), ("XDG_CONFIG_HOME", "relative/cfg")]);
        assert_eq!(
            config_dir_with(&env),
            Some(PathBuf::from("/home/u/.config/axentra/word"))
        );

        // AXENTRA_WORD_HOME wins over everything.
        let env = env_of(&[
            ("HOME", "/home/u"),
            ("XDG_CONFIG_HOME", "/cfg"),
            (HOME_ENV, "/tmp/profile"),
        ]);
        assert_eq!(
            config_dir_with(&env),
            Some(PathBuf::from("/tmp/profile/config"))
        );
        assert_eq!(
            data_dir_with(&env),
            Some(PathBuf::from("/tmp/profile/data"))
        );

        // A relative override is ignored too.
        let env = env_of(&[("HOME", "/home/u"), (HOME_ENV, "profile")]);
        assert_eq!(
            config_dir_with(&env),
            Some(PathBuf::from("/home/u/.config/axentra/word"))
        );

        assert_eq!(config_dir_with(&env_of(&[])), None);
        assert_eq!(config_dir_with(&env_of(&[("HOME", "")])), None);
    }

    #[test]
    fn search_path_order() {
        let env = env_of(&[
            (HOME_ENV, "/p"),
            (
                "DICPATH",
                "/extra/one:relative:/extra/two:/usr/share/hunspell",
            ),
        ]);
        let dirs = search_path_with(&env);
        assert_eq!(
            dirs,
            vec![
                PathBuf::from("/p/data/dictionaries"),
                PathBuf::from("/extra/one"),
                PathBuf::from("/extra/two"),
                PathBuf::from("/usr/share/hunspell"),
                PathBuf::from("/usr/share/myspell"),
                PathBuf::from("/usr/share/myspell/dicts"),
            ]
        );
        let dirs = search_path_with(&env_of(&[]));
        assert_eq!(dirs.len(), SYSTEM_DICTIONARY_DIRS.len());
    }

    #[test]
    fn tag_normalisation() {
        assert_eq!(hunspell_stem("en-US").as_deref(), Some("en_US"));
        assert_eq!(hunspell_stem("en_us").as_deref(), Some("en_US"));
        assert_eq!(hunspell_stem(" EN-gb ").as_deref(), Some("en_GB"));
        assert_eq!(hunspell_stem("de").as_deref(), Some("de"));
        assert_eq!(hunspell_stem("sr-latn-rs").as_deref(), Some("sr_Latn_RS"));
        assert_eq!(hunspell_stem("es-419").as_deref(), Some("es_419"));
        assert_eq!(hunspell_stem("ca-valencia").as_deref(), Some("ca_valencia"));
        assert_eq!(hunspell_stem(""), None);
        assert_eq!(hunspell_stem("../etc/passwd"), None);
        assert_eq!(hunspell_stem("en/US"), None);
        assert_eq!(hunspell_stem("en--US"), None);
        assert_eq!(hunspell_stem("1en"), None);
        assert_eq!(hunspell_stem("en-US."), None);
        assert_eq!(tag_from_stem("en_US"), "en-US");
    }

    fn touch_pair(dir: &Path, stem: &str) {
        fs::write(dir.join(format!("{stem}.aff")), "SET UTF-8\n").unwrap();
        fs::write(dir.join(format!("{stem}.dic")), "1\nword\n").unwrap();
    }

    #[test]
    fn finding_dictionaries() {
        let user = TempDir::new("find-user");
        let system = TempDir::new("find-system");
        touch_pair(system.path(), "en_US");
        touch_pair(system.path(), "en_GB");
        touch_pair(system.path(), "de_AT");
        touch_pair(system.path(), "de_DE");
        touch_pair(system.path(), "fr_CA");
        // An .aff without its .dic is not a dictionary.
        fs::write(system.path().join("it_IT.aff"), "").unwrap();
        let dirs = vec![user.path().to_path_buf(), system.path().to_path_buf()];

        let found = find_dictionary("en-US", &dirs).unwrap();
        assert_eq!(found.lang, "en-US");
        assert_eq!(found.aff, system.path().join("en_US.aff"));
        assert_eq!(found.dic, system.path().join("en_US.dic"));
        assert_eq!(find_dictionary("en_gb", &dirs).unwrap().lang, "en-GB");
        assert_eq!(find_dictionary("en", &dirs).unwrap().lang, "en-US");
        assert_eq!(find_dictionary("de", &dirs).unwrap().lang, "de-DE");
        assert_eq!(find_dictionary("fr", &dirs).unwrap().lang, "fr-CA");
        assert_eq!(find_dictionary("en-AU", &dirs), None);
        assert_eq!(find_dictionary("it-IT", &dirs), None);
        assert_eq!(find_dictionary("../en_US", &dirs), None);
        assert_eq!(find_dictionary("en-US", &[]), None);

        // The per-user folder overrides the system one.
        touch_pair(user.path(), "en_US");
        assert_eq!(
            find_dictionary("en-US", &dirs).unwrap().aff,
            user.path().join("en_US.aff")
        );

        assert_eq!(
            available_languages_in(&dirs),
            vec!["de-AT", "de-DE", "en-GB", "en-US", "fr-CA"]
        );
    }

    #[test]
    fn unusual_file_names_are_listed_as_loadable_tags() {
        let dir = TempDir::new("find-spellings");
        // Lower-case regions, a hyphenated script subtag (as Debian's hunspell-sr ships)
        // and a variant suffix (hunspell-de-de-frami).
        touch_pair(dir.path(), "en_us");
        touch_pair(dir.path(), "sr-Latn");
        touch_pair(dir.path(), "de_DE_frami");
        // Not a plausible tag: never listed, never loaded.
        touch_pair(dir.path(), "my dictionary");
        let dirs = vec![dir.path().to_path_buf()];

        let tags = available_languages_in(&dirs);
        assert_eq!(tags, vec!["de-DE-frami", "en-US", "sr-Latn"]);
        // Every listed tag can be loaded under exactly that tag.
        for tag in &tags {
            let found = find_dictionary(tag, &dirs).unwrap_or_else(|| panic!("{tag}"));
            assert_eq!(&found.lang, tag);
            assert!(found.aff.is_file() && found.dic.is_file());
        }
        let en = find_dictionary("en-US", &dirs).unwrap();
        assert_eq!(en.aff, dir.path().join("en_us.aff"));
        assert_eq!(en.dic, dir.path().join("en_us.dic"));
        // Language-only tags fall back to the variants too.
        assert_eq!(find_dictionary("en", &dirs).unwrap().lang, "en-US");
        assert_eq!(find_dictionary("de", &dirs).unwrap().lang, "de-DE-frami");
        assert_eq!(find_dictionary("sr", &dirs).unwrap().lang, "sr-Latn");
        assert_eq!(find_dictionary("my dictionary", &dirs), None);
    }
}
