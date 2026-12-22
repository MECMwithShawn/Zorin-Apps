//! Spell checking for Axentra Word.
//!
//! CONTRACT (implemented by the packaging/spell agent; signatures fixed — add, don't change):
//! research/editing-behaviours.md §12 + rust-stack.md §7: spellbook 0.4.2 with
//! /usr/share/hunspell/en_US.{aff,dic}; custom dictionary at
//! $XDG_CONFIG_HOME/axentra/word/custom.dic (one word per line; AXENTRA_WORD_HOME override);
//! skip ALL-CAPS words, words with digits, URLs/e-mail addresses; retry with a trailing
//! period for abbreviations; flag repeated words ("the the").
//!
//! # Using it
//!
//! A [`Speller`] owns one language's dictionary. Loading takes about 15 ms; checking a word
//! about a microsecond; suggestions up to [`DEFAULT_SUGGEST_TIMEOUT`]. The app keeps the
//! speller on its proofing thread, sends paragraph text there and draws the returned ranges.
//!
//! ```no_run
//! let speller = aw_spell::Speller::load("en-US").expect("no en-US dictionary");
//! for (range, issue) in speller.check_text("Teh cat sat sat.", None) {
//!     println!("{range:?} {issue:?}");
//! }
//! ```
//!
//! # What gets checked
//!
//! [`Speller::check_text`] splits text at whitespace and control characters, skips Internet
//! addresses, e-mail addresses and file paths, then splits words at Unicode word boundaries
//! (an apostrophe between letters stays inside the word). Words in scripts written without
//! spaces (Chinese, Japanese, Thai, …) and numbers are never flagged. [`SpellOptions`]
//! mirrors Word's proofing options for upper-case words, words with numbers, addresses and
//! repeated words. Hyphenated compounds are accepted whole when the dictionary allows them,
//! otherwise each part is checked. English dictionaries are supplemented with everyday
//! computing words and product names that Word accepts and Hunspell's en_US list lacks
//! ("cybersecurity", "rollout", "VMware", "PowerShell").

#![forbid(unsafe_code)]

mod custom;
mod dictfile;
mod paths;
mod segment;
mod suggest;
mod supplement;
mod text;

#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;

use std::borrow::Cow;
use std::collections::HashSet;
use std::fmt;
use std::io;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use spellbook::Dictionary;
use unicode_segmentation::UnicodeSegmentation;

pub use paths::{
    CUSTOM_DICTIONARY_FILE, DictionaryFiles, HOME_ENV, SYSTEM_DICTIONARY_DIRS, available_languages,
    available_languages_in, default_custom_dictionary_path, dictionary_search_path,
    find_dictionary,
};

use custom::CustomDictionary;
use text::Casing;

/// How long [`Speller::suggest`] waits for spellbook before returning what it has.
pub const DEFAULT_SUGGEST_TIMEOUT: Duration = Duration::from_millis(100);

/// Abbreviations missing from common English word lists, accepted when followed by a period.
const ENGLISH_ABBREVIATIONS: &[&str] = &[
    "appt", "appts", "Assoc", "assoc", "Intl", "intl", "Messrs", "Mmes", "wks",
];

/// A spell checker for one language: a Hunspell dictionary, the user's custom dictionary
/// and this session's "Ignore All" list.
pub struct Speller {
    /// BCP 47-style tag of the loaded dictionary, e.g. "en-US".
    lang: String,
    /// Shared with suggestion workers that outlive a timed-out call; never mutated.
    dict: Arc<Dictionary>,
    custom: CustomDictionary,
    /// "Ignore All" words, case-folded.
    ignored: HashSet<String>,
    options: SpellOptions,
    /// Enables the built-in English abbreviation list.
    english: bool,
}

/// A problem found by [`Speller::check_text`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Issue {
    /// The word is not in the dictionary (red wavy underline).
    Misspelled,
    /// The word repeats the previous word ("the the"); Word offers "Delete Repeated Word".
    RepeatedWord,
}

/// Word's proofing options (File > Options > Proofing) that affect what is flagged.
/// All are on by default, as in Word.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SpellOptions {
    /// "Ignore words in UPPERCASE": words with no lower-case letters are not checked.
    pub ignore_uppercase: bool,
    /// "Ignore words that contain numbers" ("abc123", "3rd"). Plain numbers are never
    /// flagged.
    pub ignore_words_with_numbers: bool,
    /// "Ignore Internet and file addresses": URLs, `www.` hosts, e-mail addresses, paths and
    /// file names with a known extension.
    pub ignore_internet_and_file_addresses: bool,
    /// "Flag repeated words".
    pub flag_repeated_words: bool,
}

impl Default for SpellOptions {
    fn default() -> Self {
        SpellOptions {
            ignore_uppercase: true,
            ignore_words_with_numbers: true,
            ignore_internet_and_file_addresses: true,
            flag_repeated_words: true,
        }
    }
}

/// How a word token takes part in checking.
enum WordClass {
    /// Numbers, words with digits (when ignored) and spaceless scripts: never flagged and
    /// never counted as a repeated word.
    Unproofed,
    /// Takes part in repeated-word detection; spelling is checked when `check_spelling`.
    Proofed { check_spelling: bool },
}

impl Speller {
    /// Load the default dictionary for `lang` ("en-US"); None when no dictionary exists.
    ///
    /// Dictionaries are searched on [`dictionary_search_path`]; the custom dictionary is
    /// [`default_custom_dictionary_path`]. A dictionary that cannot be parsed also gives
    /// `None` (and a log warning). A custom dictionary that cannot be read is logged and
    /// treated as empty; it is not overwritten later.
    pub fn load(lang: &str) -> Option<Speller> {
        let files = find_dictionary(lang, &dictionary_search_path())?;
        let custom = default_custom_dictionary_path();
        match Speller::load_files(&files, custom) {
            Ok(speller) => Some(speller),
            Err(e) => {
                log::warn!("spell checking unavailable for {lang}: {e}");
                None
            }
        }
    }

    /// Loads an explicit dictionary pair and custom dictionary path, for tests and for
    /// callers that manage their own locations. The language tag comes from the `.aff` file
    /// name ("en_US.aff" gives "en-US"). `custom_dic` need not exist yet; `None` keeps
    /// "Add to Dictionary" words in memory only.
    pub fn load_with_paths(
        aff: &Path,
        dic: &Path,
        custom_dic: Option<&Path>,
    ) -> io::Result<Speller> {
        let stem = aff.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
        let lang = paths::hunspell_stem(stem)
            .map(|s| paths::tag_from_stem(&s))
            .unwrap_or_else(|| stem.to_owned());
        let files = DictionaryFiles {
            lang,
            aff: aff.to_path_buf(),
            dic: dic.to_path_buf(),
        };
        Speller::load_files(&files, custom_dic.map(Path::to_path_buf))
    }

    fn load_files(files: &DictionaryFiles, custom_dic: Option<PathBuf>) -> io::Result<Speller> {
        let dict = dictfile::load_dictionary(&files.aff, &files.dic)?;
        let (custom, custom_error) = CustomDictionary::load(custom_dic);
        if let Some(e) = custom_error {
            log::warn!("custom dictionary not loaded: {e}");
        }
        let english = files.lang == "en" || files.lang.starts_with("en-");
        Ok(Speller {
            lang: files.lang.clone(),
            dict: Arc::new(dict),
            custom,
            ignored: HashSet::new(),
            options: SpellOptions::default(),
            english,
        })
    }

    /// Language tag of the loaded dictionary, e.g. "en-US".
    pub fn lang(&self) -> &str {
        &self.lang
    }

    /// The proofing options in effect.
    pub fn options(&self) -> SpellOptions {
        self.options
    }

    /// Changes the proofing options (callers recheck their paragraphs afterwards).
    pub fn set_options(&mut self, options: SpellOptions) {
        self.options = options;
    }

    /// Where "Add to Dictionary" saves words, if anywhere.
    pub fn custom_dictionary_path(&self) -> Option<&Path> {
        self.custom.path()
    }

    /// The custom dictionary's words, in file order (for an "Edit Word List" dialog).
    pub fn custom_words(&self) -> impl Iterator<Item = &str> {
        self.custom.words()
    }

    /// True when `word` is spelled correctly: it is in the dictionary, the custom dictionary
    /// or the "Ignore All" list, or it is an abbreviation (see [`Speller::check_text`]).
    ///
    /// Surrounding whitespace is ignored and an empty word is correct. A trailing period is
    /// treated as an abbreviation mark ("etc.", "e.g."). The [`SpellOptions`] skips do not
    /// apply here: `check_word("NASSA")` is `false` even though `check_text` ignores it.
    pub fn check_word(&self, word: &str) -> bool {
        let word = word.trim();
        if !word.chars().any(char::is_alphanumeric) {
            return true;
        }
        match word.strip_suffix('.') {
            Some(stem) if !stem.is_empty() && !stem.ends_with('.') => self.token_ok(stem, true),
            _ => self.token_ok(word, false),
        }
    }

    /// Up to `max` suggestions, best first.
    ///
    /// Waits at most [`DEFAULT_SUGGEST_TIMEOUT`]; see [`Speller::suggest_with_timeout`].
    pub fn suggest(&self, word: &str, max: usize) -> Vec<String> {
        self.suggest_with_timeout(word, max, DEFAULT_SUGGEST_TIMEOUT)
    }

    /// Up to `max` suggestions, best first, waiting at most `timeout` for the dictionary.
    ///
    /// When the full search does not finish in time, the quick edit-based suggestions are
    /// returned instead (possibly none). Custom-dictionary words within one or two edits are
    /// included. Words longer than 64 characters only get custom-dictionary matches.
    pub fn suggest_with_timeout(&self, word: &str, max: usize, timeout: Duration) -> Vec<String> {
        let word = text::strip_soft_hyphens(word.trim());
        if max == 0 || word.is_empty() {
            return Vec::new();
        }
        let custom = suggest::custom_candidates(&word, self.custom.words());
        let from_dictionary = if word.chars().count() <= suggest::MAX_SUGGEST_CHARS {
            suggest::dictionary_suggestions(&self.dict, &word, timeout)
        } else {
            Vec::new()
        };
        // A custom word one edit away is very likely what was meant; put it first.
        let mut merged = Vec::with_capacity(custom.len() + from_dictionary.len());
        let (near, far): (Vec<_>, Vec<_>) = custom.into_iter().partition(|(d, _)| *d <= 1);
        merged.extend(near.into_iter().map(|(_, w)| w));
        merged.extend(from_dictionary);
        merged.extend(far.into_iter().map(|(_, w)| w));
        suggest::rank(&word, merged, max)
    }

    /// Add to the custom dictionary (persisted).
    ///
    /// The word is accepted for the rest of the session even when saving fails; the error
    /// is returned so the UI can say so, and the next change retries the save. Words with
    /// whitespace or control characters, empty words and words over 256 bytes are rejected
    /// with [`io::ErrorKind::InvalidInput`].
    pub fn add_to_dictionary(&mut self, word: &str) -> std::io::Result<()> {
        let word = text::strip_soft_hyphens(word.trim());
        if !custom::is_valid_word(&word) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a custom dictionary entry must be one word of at most 256 bytes",
            ));
        }
        self.custom.add(&word)
    }

    /// Removes a word from the custom dictionary (persisted). Returns whether it was there.
    ///
    /// The word is cleaned the way [`Speller::add_to_dictionary`] cleans it (surrounding
    /// whitespace and soft hyphens removed), so a word can be removed as it was added.
    pub fn remove_from_dictionary(&mut self, word: &str) -> io::Result<bool> {
        let word = text::strip_soft_hyphens(word.trim());
        if word.is_empty() {
            return Ok(false);
        }
        self.custom.remove(&word)
    }

    /// Re-reads the custom dictionary, picking up words added in other windows.
    pub fn reload_custom_dictionary(&mut self) -> io::Result<()> {
        self.custom.reload()
    }

    /// Ignore All for this session.
    ///
    /// Matching ignores case and apostrophe style, so ignoring "Teh" also ignores "teh".
    pub fn ignore_all(&mut self, word: &str) {
        let word = text::strip_soft_hyphens(word.trim());
        if !word.is_empty() {
            self.ignored.insert(text::fold_key(&word));
        }
    }

    /// True when `word` is on the "Ignore All" list (case, apostrophe style, surrounding
    /// whitespace and soft hyphens do not matter, as in [`Speller::ignore_all`]).
    pub fn is_ignored(&self, word: &str) -> bool {
        !self.ignored.is_empty()
            && self
                .ignored
                .contains(&text::fold_key(&text::strip_soft_hyphens(word.trim())))
    }

    /// Clears the "Ignore All" list (Word's "Recheck Document").
    pub fn clear_ignored(&mut self) {
        self.ignored.clear();
    }

    /// Check a paragraph's text; returns byte ranges of problems. Only complete words
    /// are reported: a word touching `caret` (byte offset) is skipped while typing.
    ///
    /// "Touching" includes both ends of the word, and of a whole hyphenated compound, plus
    /// an apostrophe or hyphen typed straight after it (the caret after "isn'" or "e-" is
    /// still in the word being typed).
    ///
    /// Ranges are in text order, never overlap and lie on char boundaries. A repeated word
    /// is the second of two equal words (ignoring case) separated only by whitespace; it is
    /// reported as [`Issue::RepeatedWord`] instead of any spelling problem it also has.
    pub fn check_text(&self, text: &str, caret: Option<usize>) -> Vec<(Range<usize>, Issue)> {
        let mut issues = Vec::new();
        let mut segments: Vec<(usize, &str)> = Vec::new();
        // The last word that can be repeated, as a byte range into `text`.
        let mut previous: Option<Range<usize>> = None;

        for chunk in segment::chunks(text) {
            if self.options.ignore_internet_and_file_addresses
                && segment::is_address(segment::trim_punctuation(chunk.text))
            {
                continue;
            }
            segments.clear();
            segments.extend(
                chunk
                    .text
                    .split_word_bound_indices()
                    .map(|(i, s)| (chunk.start + i, s)),
            );

            let mut i = 0;
            while i < segments.len() {
                let (start, word) = segments[i];
                if !segment::is_word(word) {
                    i += 1;
                    continue;
                }
                // word ( hyphen word )* forms a compound.
                let mut last = i;
                while last + 2 < segments.len()
                    && segment::is_hyphen(segments[last + 1].1)
                    && segment::is_word(segments[last + 2].1)
                {
                    last += 2;
                }
                let followed_by_period = segments.get(last + 1).is_some_and(|(_, s)| *s == ".");
                // The word being typed also owns a trailing apostrophe or hyphen right before
                // the caret ("isn'" on the way to "isn't", "e-" on the way to "e-mail").
                let (last_start, last_word) = segments[last];
                let typing = match segments.get(last + 1) {
                    Some(&(s, joiner)) if segment::is_joiner(joiner) => start..s + joiner.len(),
                    _ => start..last_start + last_word.len(),
                };
                let being_typed = segment::touches(caret, &typing);
                if last > i {
                    if !being_typed {
                        self.check_compound(
                            text,
                            &segments[i..=last],
                            followed_by_period,
                            &mut issues,
                        );
                    }
                    previous = None;
                    i = last + 1;
                    continue;
                }

                let range = start..start + word.len();
                if let WordClass::Proofed { check_spelling } = self.classify(word) {
                    let repeated = self.options.flag_repeated_words
                        && previous
                            .as_ref()
                            .is_some_and(|p| is_repetition(text, p, &range));
                    if !being_typed {
                        if repeated {
                            issues.push((range.clone(), Issue::RepeatedWord));
                        } else if check_spelling && !self.token_ok(word, followed_by_period) {
                            issues.push((range.clone(), Issue::Misspelled));
                        }
                    }
                    previous = Some(range);
                }
                i += 1;
            }
        }
        issues
    }

    /// Checks a hyphenated compound: accepted whole when the dictionary allows it (spellbook
    /// applies the `BREAK` rules), otherwise each part is checked on its own. The caller
    /// skips the compound while the caret touches any part of it.
    fn check_compound(
        &self,
        text: &str,
        parts: &[(usize, &str)],
        followed_by_period: bool,
        issues: &mut Vec<(Range<usize>, Issue)>,
    ) {
        let (first_start, _) = parts[0];
        let (last_start, last_word) = parts[parts.len() - 1];
        let whole = &text[first_start..last_start + last_word.len()];
        let normalized: Cow<'_, str> = if whole.contains(['\u{2010}', '\u{2011}']) {
            Cow::Owned(whole.replace(['\u{2010}', '\u{2011}'], "-"))
        } else {
            Cow::Borrowed(whole)
        };
        if self.token_ok(&normalized, followed_by_period) {
            return;
        }
        let words = parts.iter().step_by(2);
        let count = parts.len().div_ceil(2);
        for (n, &(start, word)) in words.enumerate() {
            if let WordClass::Proofed {
                check_spelling: true,
            } = self.classify(word)
            {
                let period = followed_by_period && n + 1 == count;
                if !self.token_ok(word, period) {
                    issues.push((start..start + word.len(), Issue::Misspelled));
                }
            }
        }
    }

    /// Decides whether a word token is checked, following [`SpellOptions`].
    fn classify(&self, word: &str) -> WordClass {
        let mut digits = false;
        let mut letters = 0usize;
        for c in word.chars() {
            if c.is_numeric() {
                digits = true;
            } else if c.is_alphabetic() {
                if segment::is_spaceless_script(c) {
                    return WordClass::Unproofed;
                }
                letters += 1;
            }
        }
        if letters == 0 || (digits && self.options.ignore_words_with_numbers) {
            return WordClass::Unproofed;
        }
        let upper = text::casing(word) == Casing::Upper;
        WordClass::Proofed {
            check_spelling: !(upper && self.options.ignore_uppercase),
        }
    }

    /// The spelling decision for one token (no option-based skipping).
    fn token_ok(&self, word: &str, followed_by_period: bool) -> bool {
        let word = text::strip_soft_hyphens(word);
        if word.is_empty() {
            return true;
        }
        if self.known(&word) {
            return true;
        }
        // English word lists are ASCII ("cafe", "naive", "resume"), but English text keeps
        // the accents of loanwords and Word accepts both spellings.
        if self.english
            && let Some(folded) = text::fold_latin_diacritics(&word)
            && self.known(&folded)
        {
            return true;
        }
        if followed_by_period {
            // Dictionaries such as de_DE list abbreviations with their period ("z.B.").
            let mut with_period = String::with_capacity(word.len() + 1);
            with_period.push_str(&word);
            with_period.push('.');
            if self.known(&with_period) {
                return true;
            }
            if self.english && ENGLISH_ABBREVIATIONS.contains(&word.as_ref()) {
                return true;
            }
        }
        word.contains('.') && self.dotted_abbreviation_ok(&word)
    }

    /// Dictionary, custom dictionary, "Ignore All" or (English) the built-in supplement of
    /// computing words Word's dictionary has and Hunspell's en_US list lacks.
    fn known(&self, word: &str) -> bool {
        self.dict.check(word)
            || self.custom.accepts(word)
            || self.is_ignored(word)
            || (self.english && supplement::accepts(word))
    }

    /// Accepts dotted abbreviations the word list cannot hold: initialisms of single letters
    /// ("e.g", "i.e", "U.S", "J.R.R") and forms whose undotted spelling is a word ("Ph.D").
    fn dotted_abbreviation_ok(&self, word: &str) -> bool {
        let mut joined = String::with_capacity(word.len());
        let mut all_single = true;
        for part in word.split('.') {
            let mut chars = part.chars();
            match (chars.next(), chars.next()) {
                (None, _) => return false,
                (Some(c), None) if c.is_alphabetic() => {}
                _ => all_single = false,
            }
            if !part.chars().all(char::is_alphabetic) {
                return false;
            }
            joined.push_str(part);
        }
        all_single || self.known(&joined)
    }
}

/// True when `current` repeats `previous` with only whitespace between them.
fn is_repetition(text: &str, previous: &Range<usize>, current: &Range<usize>) -> bool {
    if previous.end >= current.start {
        return false;
    }
    let gap = &text[previous.end..current.start];
    gap.chars().all(char::is_whitespace)
        && text::eq_ignore_case(&text[previous.clone()], &text[current.clone()])
}

impl fmt::Debug for Speller {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Speller")
            .field("lang", &self.lang)
            .field("custom_dictionary", &self.custom.path())
            .field("custom_words", &self.custom.words().count())
            .field("ignored", &self.ignored.len())
            .field("options", &self.options)
            .finish_non_exhaustive()
    }
}
