//! Small string helpers shared by the checker, the custom dictionary and the suggester.

use std::borrow::Cow;

/// RIGHT SINGLE QUOTATION MARK, the typographic apostrophe Word's AutoFormat produces.
pub(crate) const CURLY_APOSTROPHE: char = '\u{2019}';
/// SOFT HYPHEN, an optional hyphen that is invisible unless the line breaks there.
pub(crate) const SOFT_HYPHEN: char = '\u{00AD}';

/// Capitalisation pattern of a word, as Hunspell classifies it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Casing {
    /// No uppercase letters ("hello", also words without letters).
    Lower,
    /// First letter uppercase, no other uppercase letters ("Hello").
    Title,
    /// Uppercase letters and no lowercase letters ("HELLO", "NASA").
    Upper,
    /// Anything else ("iPhone", "McDonald").
    Mixed,
}

/// Classifies the capitalisation of `word`.
pub(crate) fn casing(word: &str) -> Casing {
    let mut upper = 0usize;
    let mut lower = 0usize;
    for c in word.chars() {
        if c.is_uppercase() {
            upper += 1;
        } else if c.is_lowercase() {
            lower += 1;
        }
    }
    if upper == 0 {
        return Casing::Lower;
    }
    let first_upper = word.chars().next().is_some_and(char::is_uppercase);
    if lower == 0 {
        // A single capital letter ("I", "A") counts as upper case, like Hunspell.
        Casing::Upper
    } else if first_upper && upper == 1 {
        Casing::Title
    } else {
        Casing::Mixed
    }
}

/// Replaces the typographic apostrophe with the ASCII one, as the en_US `ICONV` table does,
/// so "don’t" and "don't" are the same word everywhere in this crate.
pub(crate) fn normalize_apostrophes(word: &str) -> Cow<'_, str> {
    if word.contains(CURLY_APOSTROPHE) {
        Cow::Owned(word.replace(CURLY_APOSTROPHE, "'"))
    } else {
        Cow::Borrowed(word)
    }
}

/// Removes soft hyphens, which never change how a word is spelled.
pub(crate) fn strip_soft_hyphens(word: &str) -> Cow<'_, str> {
    if word.contains(SOFT_HYPHEN) {
        Cow::Owned(word.replace(SOFT_HYPHEN, ""))
    } else {
        Cow::Borrowed(word)
    }
}

/// The key used for case-insensitive sets: apostrophes normalised, then lower-cased.
pub(crate) fn fold_key(word: &str) -> String {
    normalize_apostrophes(word).to_lowercase()
}

/// Upper-cases the first character and lower-cases the rest ("hELLO" -> "Hello").
pub(crate) fn titlecase(word: &str) -> String {
    let mut chars = word.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out = String::with_capacity(word.len());
    out.extend(first.to_uppercase());
    for c in chars {
        out.extend(c.to_lowercase());
    }
    out
}

/// Replaces Latin letters with diacritics by their base letters ("café" -> "cafe",
/// "Naïve" -> "Naive", "œuvre" -> "oeuvre"). `None` when there is nothing to replace.
/// Letters that are not a base letter plus marks (ß, ð, þ, ł) are kept.
pub(crate) fn fold_latin_diacritics(word: &str) -> Option<String> {
    if word.is_ascii() {
        return None;
    }
    let mut out = String::with_capacity(word.len());
    let mut changed = false;
    for c in word.chars() {
        match latin_base(c) {
            Some(base) => {
                out.push_str(base);
                changed = true;
            }
            None => out.push(c),
        }
    }
    changed.then_some(out)
}

/// The base letters of a precomposed Latin-1 or Latin Extended-A letter.
fn latin_base(c: char) -> Option<&'static str> {
    Some(match c {
        'À'..='Å' | 'Ā' | 'Ă' | 'Ą' => "A",
        'à'..='å' | 'ā' | 'ă' | 'ą' => "a",
        'Æ' => "AE",
        'æ' => "ae",
        'Ç' | 'Ć' | 'Č' => "C",
        'ç' | 'ć' | 'č' => "c",
        'È'..='Ë' | 'Ē' | 'Ė' | 'Ę' | 'Ě' => "E",
        'è'..='ë' | 'ē' | 'ė' | 'ę' | 'ě' => "e",
        'Ì'..='Ï' | 'Ī' => "I",
        'ì'..='ï' | 'ī' => "i",
        'Ñ' | 'Ń' | 'Ň' => "N",
        'ñ' | 'ń' | 'ň' => "n",
        'Ò'..='Ö' | 'Ø' | 'Ō' | 'Ő' => "O",
        'ò'..='ö' | 'ø' | 'ō' | 'ő' => "o",
        'Œ' => "OE",
        'œ' => "oe",
        'Ś' | 'Š' | 'Ş' => "S",
        'ś' | 'š' | 'ş' => "s",
        'Ù'..='Ü' | 'Ū' | 'Ů' | 'Ű' => "U",
        'ù'..='ü' | 'ū' | 'ů' | 'ű' => "u",
        'Ý' | 'Ÿ' => "Y",
        'ý' | 'ÿ' => "y",
        'Ź' | 'Ż' | 'Ž' => "Z",
        'ź' | 'ż' | 'ž' => "z",
        _ => return None,
    })
}

/// Compares two words ignoring case (full Unicode lower-casing, no allocation).
pub(crate) fn eq_ignore_case(a: &str, b: &str) -> bool {
    a == b
        || a.chars()
            .flat_map(char::to_lowercase)
            .eq(b.chars().flat_map(char::to_lowercase))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn casing_classes() {
        assert_eq!(casing("hello"), Casing::Lower);
        assert_eq!(casing("don't"), Casing::Lower);
        assert_eq!(casing(""), Casing::Lower);
        assert_eq!(casing("Hello"), Casing::Title);
        assert_eq!(casing("O'brien"), Casing::Title);
        assert_eq!(casing("HELLO"), Casing::Upper);
        assert_eq!(casing("I"), Casing::Upper);
        assert_eq!(casing("iPhone"), Casing::Mixed);
        assert_eq!(casing("O'Brien"), Casing::Mixed);
        assert_eq!(casing("Здраво"), Casing::Title);
        assert_eq!(casing("ЗДРАВО"), Casing::Upper);
    }

    #[test]
    fn apostrophes_and_soft_hyphens() {
        assert_eq!(normalize_apostrophes("don\u{2019}t"), "don't");
        assert!(matches!(normalize_apostrophes("don't"), Cow::Borrowed(_)));
        assert_eq!(strip_soft_hyphens("hy\u{AD}phen"), "hyphen");
        assert!(matches!(strip_soft_hyphens("hyphen"), Cow::Borrowed(_)));
        assert_eq!(fold_key("Don\u{2019}T"), "don't");
    }

    #[test]
    fn case_helpers() {
        assert_eq!(titlecase("hELLO"), "Hello");
        assert_eq!(titlecase(""), "");
        assert_eq!(titlecase("élan"), "Élan");
        assert!(eq_ignore_case("The", "tHE"));
        assert!(eq_ignore_case("STRASSE", "strasse"));
        assert!(!eq_ignore_case("the", "then"));
    }

    #[test]
    fn diacritic_folding() {
        assert_eq!(fold_latin_diacritics("café").as_deref(), Some("cafe"));
        assert_eq!(fold_latin_diacritics("Naïve").as_deref(), Some("Naive"));
        assert_eq!(fold_latin_diacritics("RÉSUMÉ").as_deref(), Some("RESUME"));
        assert_eq!(fold_latin_diacritics("œuvre").as_deref(), Some("oeuvre"));
        assert_eq!(fold_latin_diacritics("façade").as_deref(), Some("facade"));
        assert_eq!(fold_latin_diacritics("Łódź").as_deref(), Some("Łodz"));
        // Nothing to fold.
        assert_eq!(fold_latin_diacritics("cafe"), None);
        assert_eq!(fold_latin_diacritics("Straße"), None);
        assert_eq!(fold_latin_diacritics("привет"), None);
        assert_eq!(fold_latin_diacritics("don’t"), None);
        // × and ÷ sit between the letter ranges and are not letters.
        assert_eq!(fold_latin_diacritics("a×b÷c"), None);
    }
}
