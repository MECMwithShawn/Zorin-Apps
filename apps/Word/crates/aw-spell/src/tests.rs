//! Behaviour tests against a small built-in dictionary, so they do not depend on the
//! system's Hunspell packages. tests/system_dictionary.rs covers the real en_US list.

use std::fs;
use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::*;
use crate::test_support::TempDir;

const MINI_AFF: &str = "SET UTF-8
TRY esianrtolcdugmphbyfvkwzESIANRTOLCDUGMPHBYFVKWZ'
ICONV 1
ICONV ’ '
WORDCHARS 0123456789’

SFX S Y 1
SFX S   0     s          .
";

const MINI_WORDS: &[&str] = &[
    "a", "the", "quick", "brown", "fox", "jump/S", "over", "lazy", "dog/S", "cat/S", "sat", "is",
    "it", "had", "here", "see", "and", "don't", "O'Brien", "receive", "relieve", "John", "NASA",
    "well", "known", "spell", "spelling", "check", "word/S", "etc.", "Ph", "PhD", "naïve", "café",
];

/// A speller over the mini dictionary with a custom dictionary in the same temp folder.
fn mini() -> (TempDir, Speller) {
    let dir = TempDir::new("mini");
    let speller = mini_in(&dir);
    (dir, speller)
}

fn mini_in(dir: &TempDir) -> Speller {
    let aff = dir.path().join("en_US.aff");
    let dic = dir.path().join("en_US.dic");
    if !aff.exists() {
        fs::write(&aff, MINI_AFF).unwrap();
        let mut words = format!("{}\n", MINI_WORDS.len());
        for w in MINI_WORDS {
            words.push_str(w);
            words.push('\n');
        }
        fs::write(&dic, words).unwrap();
    }
    let custom = custom_path(dir);
    Speller::load_with_paths(&aff, &dic, Some(&custom)).unwrap()
}

fn custom_path(dir: &TempDir) -> PathBuf {
    dir.path().join("config/custom.dic")
}

/// The flagged slices of `text`, checking the ranges' invariants on the way.
fn flagged<'t>(speller: &Speller, text: &'t str, caret: Option<usize>) -> Vec<(&'t str, Issue)> {
    let issues = speller.check_text(text, caret);
    let mut end = 0;
    for (range, _) in &issues {
        assert!(range.start >= end, "ranges overlap or are out of order");
        assert!(range.start < range.end, "empty range");
        assert!(text.is_char_boundary(range.start) && text.is_char_boundary(range.end));
        end = range.end;
    }
    issues
        .into_iter()
        .map(|(range, issue)| (&text[range], issue))
        .collect()
}

fn misspelled(words: &[&'static str]) -> Vec<(&'static str, Issue)> {
    words.iter().map(|w| (*w, Issue::Misspelled)).collect()
}

#[test]
fn known_and_misspelled_words() {
    let (_dir, s) = mini();
    assert_eq!(s.lang(), "en-US");
    for ok in [
        "the",
        "The",
        "THE",
        "John",
        "JOHN",
        "jumps",
        "dogs",
        "  quick  ",
        "",
        "...",
        "don't",
        "don’t",
        "O'Brien",
        "O’Brien",
        "etc.",
        "e.g.",
        "e.g",
        "U.S.",
        "U.S",
        "Ph.D.",
        "naïve",
        "NASA",
    ] {
        assert!(s.check_word(ok), "{ok:?} should be correct");
    }
    for bad in [
        "teh", "john", "o'brien", "etc", "Mr.X", "quikc", "recieve", "nasa", "jumpss",
    ] {
        assert!(!s.check_word(bad), "{bad:?} should be misspelled");
    }
}

#[test]
fn misspellings_get_byte_ranges() {
    let (_dir, s) = mini();
    assert_eq!(
        flagged(&s, "The quikc brown fox", None),
        misspelled(&["quikc"])
    );
    let text = "“teh” — quikc! café naïf";
    let issues = s.check_text(text, None);
    assert_eq!(issues.len(), 3);
    assert_eq!(&text[issues[0].0.clone()], "teh");
    assert_eq!(issues[0].0, 3..6);
    assert_eq!(&text[issues[1].0.clone()], "quikc");
    assert_eq!(&text[issues[2].0.clone()], "naïf");
    assert!(s.check_text("", None).is_empty());
    assert!(s.check_text("   \t ", Some(0)).is_empty());
}

#[test]
fn word_under_the_caret_is_skipped() {
    let (_dir, s) = mini();
    let text = "the quikc";
    assert_eq!(flagged(&s, text, None), misspelled(&["quikc"]));
    for caret in [4, 6, 9] {
        assert!(flagged(&s, text, Some(caret)).is_empty(), "caret {caret}");
    }
    // The caret at the end of "the" does not touch "quikc".
    assert_eq!(flagged(&s, text, Some(3)), misspelled(&["quikc"]));
    // Only the word being typed is skipped.
    assert_eq!(flagged(&s, "teh quikc", Some(9)), misspelled(&["teh"]));
    // Once a delimiter follows, the word is complete.
    assert_eq!(flagged(&s, "quikc.", Some(6)), misspelled(&["quikc"]));
    assert_eq!(flagged(&s, "quikc ", Some(6)), misspelled(&["quikc"]));
}

#[test]
fn apostrophe_or_hyphen_before_the_caret_is_still_typing() {
    let (_dir, s) = mini();
    // On the way to "dpn't" / "dpn’t": the half-typed word is not flagged yet.
    assert!(flagged(&s, "dpn'", Some(4)).is_empty());
    assert!(flagged(&s, "dpn\u{2019}", Some(6)).is_empty());
    assert!(flagged(&s, "the dpn'", Some(8)).is_empty());
    // On the way to a compound.
    assert!(flagged(&s, "quikc-", Some(6)).is_empty());
    assert!(flagged(&s, "well-knwon-", Some(11)).is_empty());
    // Without the caret there, or once a space follows, the word is checked.
    assert_eq!(flagged(&s, "dpn'", None), misspelled(&["dpn"]));
    assert_eq!(flagged(&s, "dpn' ", Some(5)), misspelled(&["dpn"]));
    assert_eq!(flagged(&s, "quikc-", None), misspelled(&["quikc"]));
    assert_eq!(flagged(&s, "well-knwon-", None), misspelled(&["knwon"]));
    // Other punctuation ends the word.
    assert_eq!(flagged(&s, "quikc,", Some(6)), misspelled(&["quikc"]));
    // Only the word right before the caret is affected.
    assert_eq!(flagged(&s, "teh' quikc'", Some(11)), misspelled(&["teh"]));
}

#[test]
fn repeated_words() {
    let (_dir, s) = mini();
    let repeated = |text| flagged(&s, text, None);
    assert_eq!(repeated("the the"), vec![("the", Issue::RepeatedWord)]);
    assert_eq!(
        s.check_text("see the the dog", None),
        vec![(8..11, Issue::RepeatedWord)]
    );
    assert_eq!(repeated("The the"), vec![("the", Issue::RepeatedWord)]);
    assert_eq!(repeated("the THE"), vec![("THE", Issue::RepeatedWord)]);
    assert_eq!(repeated("the\tthe"), vec![("the", Issue::RepeatedWord)]);
    assert_eq!(
        repeated("the  \u{B} the"),
        vec![("the", Issue::RepeatedWord)]
    );
    // Three in a row: the second and third are flagged.
    assert_eq!(
        repeated("it it it"),
        vec![("it", Issue::RepeatedWord), ("it", Issue::RepeatedWord)]
    );
    // Only whitespace may separate them.
    for text in [
        "the, the",
        "the. The",
        "the\u{FFFC}the",
        "the\u{E}the",
        "the - the",
        "the 1 the",
        "the-the",
        "the “the”",
        "theme the",
        "the http://x.org the",
    ] {
        assert!(
            !repeated(text)
                .iter()
                .any(|(_, i)| *i == Issue::RepeatedWord),
            "{text:?}"
        );
    }
    // A misspelled repeat is reported once, as a repeat.
    assert_eq!(
        repeated("teh teh"),
        vec![("teh", Issue::Misspelled), ("teh", Issue::RepeatedWord)]
    );
    // While typing the second word it is not flagged.
    assert!(flagged(&s, "the the", Some(7)).is_empty());
    assert_eq!(
        flagged(&s, "the the", Some(3)),
        vec![("the", Issue::RepeatedWord)]
    );

    let mut s = s;
    s.set_options(SpellOptions {
        flag_repeated_words: false,
        ..SpellOptions::default()
    });
    assert!(flagged(&s, "the the", None).is_empty());
}

#[test]
fn apostrophes_and_quotes() {
    let (_dir, s) = mini();
    assert!(flagged(&s, "don't don’t O'Brien O’Brien", None).is_empty());
    // An inner apostrophe stays part of the word.
    assert_eq!(
        flagged(&s, "dpn't stop", None)[0],
        ("dpn't", Issue::Misspelled)
    );
    assert_eq!(
        s.check_text("'quikc'", None),
        vec![(1..6, Issue::Misspelled)]
    );
    for text in [
        "\"quikc\"",
        "“quikc”",
        "‘quikc’",
        "(quikc)",
        "[quikc]",
        "«quikc»",
        "quikc,",
        "quikc;",
        "quikc?!",
        "…quikc…",
    ] {
        assert_eq!(flagged(&s, text, None), misspelled(&["quikc"]), "{text}");
    }
    assert!(flagged(&s, "“the” (fox) [dog], ‘cat’…", None).is_empty());
}

#[test]
fn addresses_are_skipped() {
    let (_dir, mut s) = mini();
    let text = "see http://teh.example/qwzx and www.qwzx.com and me@qwzx.org and \
                /usr/share/qwzx and C:\\qwzx\\x and ~/qwzx and qwzx.txt (https://qwzx.io/teh).";
    assert!(flagged(&s, text, None).is_empty());
    s.set_options(SpellOptions {
        ignore_internet_and_file_addresses: false,
        ..SpellOptions::default()
    });
    let found = flagged(&s, text, None);
    assert!(found.contains(&("qwzx", Issue::Misspelled)));
    assert!(found.contains(&("teh", Issue::Misspelled)));
}

#[test]
fn uppercase_and_numbers() {
    let (_dir, mut s) = mini();
    assert!(flagged(&s, "QWZX is it", None).is_empty());
    assert!(flagged(&s, "abc123 2026 3rd 1,000.50 x86-64 COVID-19", None).is_empty());
    s.set_options(SpellOptions {
        ignore_uppercase: false,
        ignore_words_with_numbers: false,
        ..SpellOptions::default()
    });
    assert_eq!(flagged(&s, "QWZX is it", None), misspelled(&["QWZX"]));
    assert_eq!(flagged(&s, "NASA THE", None), vec![]);
    // Plain numbers are never flagged.
    assert_eq!(
        flagged(&s, "abc123 2026 3rd", None),
        misspelled(&["abc123", "3rd"])
    );
    assert!(!s.options().ignore_uppercase);
}

#[test]
fn abbreviations() {
    let (_dir, s) = mini();
    assert!(flagged(&s, "see e.g. the U.S. and i.e. a Ph.D. etc. here", None).is_empty());
    // "etc." is in this word list only with its period.
    assert_eq!(flagged(&s, "etc here", None), misspelled(&["etc"]));
    // Built-in English abbreviations need their period.
    assert!(flagged(&s, "Messrs. Fox", None).is_empty());
    assert!(flagged(&s, "the Messrs. here", None).is_empty());
    assert_eq!(
        flagged(&s, "the Messrs here", None),
        misspelled(&["Messrs"])
    );
    // A dotted token whose parts are not initials is checked as written.
    assert_eq!(flagged(&s, "quikc.brwn", None), misspelled(&["quikc.brwn"]));
}

#[test]
fn hyphenated_compounds() {
    let (_dir, s) = mini();
    assert!(flagged(&s, "well-known lazy-dog", None).is_empty());
    assert!(flagged(&s, "well\u{2011}known", None).is_empty());
    assert_eq!(flagged(&s, "well-knwon", None), misspelled(&["knwon"]));
    assert_eq!(
        flagged(&s, "quikc-fox-brwn", None),
        misspelled(&["quikc", "brwn"])
    );
    // The compound being typed is skipped whole.
    assert!(flagged(&s, "quikc-fo", Some(8)).is_empty());
    assert_eq!(flagged(&s, "quikc-fo", None), misspelled(&["quikc", "fo"]));
    // A trailing hyphen does not make a compound.
    assert_eq!(flagged(&s, "quikc- fox", None), misspelled(&["quikc"]));
}

#[test]
fn soft_hyphens_and_separators() {
    let (_dir, s) = mini();
    assert!(flagged(&s, "qu\u{AD}ick", None).is_empty());
    assert_eq!(
        flagged(&s, "qu\u{AD}ikc", None),
        misspelled(&["qu\u{AD}ikc"])
    );
    let text = "the\u{FFFC}quikc\tteh\u{C}fox";
    assert_eq!(flagged(&s, text, None), misspelled(&["quikc", "teh"]));
}

#[test]
fn other_scripts_and_symbols() {
    let (_dir, s) = mini();
    assert!(flagged(&s, "漢字 ひらがな カタカナ ภาษาไทย 😀 👍🏽 → © the", None).is_empty());
    // Scripts with spaces are checked like any other word.
    assert_eq!(flagged(&s, "the привет", None), misspelled(&["привет"]));
}

#[test]
fn ignore_all() {
    let (_dir, mut s) = mini();
    assert_eq!(
        flagged(&s, "quikc and Quikc", None),
        misspelled(&["quikc", "Quikc"])
    );
    s.ignore_all("Quikc");
    assert!(s.is_ignored("quikc"));
    assert!(s.check_word("QUIKC"));
    assert!(flagged(&s, "quikc and Quikc", None).is_empty());
    s.ignore_all("  ");
    s.clear_ignored();
    assert!(!s.is_ignored("quikc"));
    assert_eq!(flagged(&s, "quikc", None), misspelled(&["quikc"]));
    s.ignore_all("don’tt");
    assert!(s.check_word("don'tt"));
}

#[test]
fn custom_dictionary_persists() {
    let dir = TempDir::new("persist");
    let mut s = mini_in(&dir);
    let path = custom_path(&dir);
    assert_eq!(s.custom_dictionary_path(), Some(path.as_path()));
    assert!(!s.check_word("Axentra"));

    s.add_to_dictionary("Axentra").unwrap();
    s.add_to_dictionary(" zorbix ").unwrap();
    assert!(s.check_word("Axentra"));
    assert_eq!(fs::read_to_string(&path).unwrap(), "Axentra\nzorbix\n");
    assert_eq!(
        s.custom_words().collect::<Vec<_>>(),
        vec!["Axentra", "zorbix"]
    );
    assert!(flagged(&s, "Axentra and AXENTRA and zorbix and Zorbix", None).is_empty());
    assert_eq!(flagged(&s, "axentra", None), misspelled(&["axentra"]));

    // A new session (another window) sees the words.
    let mut again = mini_in(&dir);
    assert!(again.check_word("Axentra"));
    assert!(again.check_word("Zorbix"));
    assert!(!again.check_word("axentra"));

    // Words added elsewhere show up after a reload.
    s.add_to_dictionary("quuxify").unwrap();
    assert!(!again.check_word("quuxify"));
    again.reload_custom_dictionary().unwrap();
    assert!(again.check_word("quuxify"));

    assert!(again.remove_from_dictionary("zorbix").unwrap());
    assert!(!again.check_word("zorbix"));
    assert_eq!(fs::read_to_string(&path).unwrap(), "Axentra\nquuxify\n");
    assert!(!again.remove_from_dictionary("zorbix").unwrap());

    for bad in ["", "   ", "two words", "a\nb"] {
        let e = s.add_to_dictionary(bad).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidInput, "{bad:?}");
    }
    assert_eq!(fs::read_to_string(&path).unwrap(), "Axentra\nquuxify\n");
}

#[test]
fn custom_dictionary_without_a_location() {
    let dir = TempDir::new("nopath");
    let aff = dir.path().join("en_US.aff");
    let dic = dir.path().join("en_US.dic");
    fs::write(&aff, MINI_AFF).unwrap();
    fs::write(&dic, "1\nthe\n").unwrap();
    let mut s = Speller::load_with_paths(&aff, &dic, None).unwrap();
    assert_eq!(s.custom_dictionary_path(), None);
    let e = s.add_to_dictionary("Axentra").unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::NotFound);
    assert!(s.check_word("Axentra"));
}

#[test]
fn suggestions() {
    let (_dir, mut s) = mini();
    let teh = s.suggest("teh", 5);
    assert_eq!(teh.first().map(String::as_str), Some("the"), "{teh:?}");
    assert!(teh.len() <= 5);
    assert_eq!(s.suggest("Teh", 5).first().map(String::as_str), Some("The"));
    assert_eq!(s.suggest("TEH", 5).first().map(String::as_str), Some("THE"));
    let recieve = s.suggest("recieve", 5);
    assert_eq!(
        recieve.first().map(String::as_str),
        Some("receive"),
        "{recieve:?}"
    );
    assert!(s.suggest("speling", 5).contains(&"spelling".to_owned()));
    assert_eq!(s.suggest("teh", 1).len(), 1);
    assert!(s.suggest("teh", 0).is_empty());
    assert!(s.suggest("", 5).is_empty());
    assert!(s.suggest("   ", 5).is_empty());
    assert!(!s.suggest("quikc", 5).contains(&"quikc".to_owned()));

    // Custom words are suggested, closest first.
    s.add_to_dictionary("Axentra").unwrap();
    assert_eq!(
        s.suggest("Axentar", 5).first().map(String::as_str),
        Some("Axentra")
    );

    // Over-long input returns quickly with no dictionary suggestions.
    let long = "q".repeat(500);
    let start = Instant::now();
    assert!(s.suggest(&long, 5).is_empty());
    assert!(start.elapsed() < Duration::from_secs(1));
}

#[test]
fn suggestions_respect_the_deadline() {
    let (_dir, s) = mini();
    let start = Instant::now();
    let _ = s.suggest_with_timeout("qwzxqwzxqwzxqwzxqwzxqwzx", 5, Duration::ZERO);
    let _ = s.suggest_with_timeout("qwzxqwzxqwzxqwzxqwzxqwzx", 5, Duration::from_millis(1));
    assert!(start.elapsed() < Duration::from_millis(500));
}

#[test]
fn loading_errors() {
    let dir = TempDir::new("errors");
    let missing = dir.path().join("none_XX.aff");
    let e = Speller::load_with_paths(&missing, &dir.path().join("none_XX.dic"), None).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::NotFound);

    let aff = dir.path().join("bad_XX.aff");
    let dic = dir.path().join("bad_XX.dic");
    fs::write(&aff, "FLAG bogus\n").unwrap();
    fs::write(&dic, "1\nword\n").unwrap();
    let e = Speller::load_with_paths(&aff, &dic, None).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::InvalidData);

    fs::write(&aff, "SET UTF-8\n").unwrap();
    fs::write(&dic, b"1\ncaf\xE9\n").unwrap();
    let e = Speller::load_with_paths(&aff, &dic, None).unwrap_err();
    assert_eq!(e.kind(), io::ErrorKind::InvalidData);

    assert!(Speller::load("zz-ZZ").is_none());
    assert!(Speller::load("../../etc/passwd").is_none());
}

#[test]
fn latin1_dictionaries() {
    let dir = TempDir::new("latin1");
    let aff = dir.path().join("fr_FR.aff");
    let dic = dir.path().join("fr_FR.dic");
    fs::write(&aff, b"SET ISO8859-1\nTRY esaitnrul\n").unwrap();
    fs::write(&dic, b"2\ncaf\xE9\nna\xEFf\n").unwrap();
    let s = Speller::load_with_paths(&aff, &dic, None).unwrap();
    assert_eq!(s.lang(), "fr-FR");
    assert!(s.check_word("café"));
    assert!(s.check_word("naïf"));
    assert!(flagged(&s, "café naïf", None).is_empty());
}

/// A speller over `words` saved as `<stem>.aff`/`.dic` (MINI_AFF rules), no custom file.
fn speller_with_words(dir: &TempDir, stem: &str, words: &[&str]) -> Speller {
    let aff = dir.path().join(format!("{stem}.aff"));
    let dic = dir.path().join(format!("{stem}.dic"));
    fs::write(&aff, MINI_AFF).unwrap();
    let mut list = format!("{}\n", words.len());
    for w in words {
        list.push_str(w);
        list.push('\n');
    }
    fs::write(&dic, list).unwrap();
    Speller::load_with_paths(&aff, &dic, None).unwrap()
}

#[test]
fn english_accepts_accented_loanwords() {
    // hunspell-en-us is ASCII only: "cafe", "naive", "resume".
    let dir = TempDir::new("accents");
    let words = ["the", "cafe", "naive", "resume", "facade", "oeuvre", "Zoe"];
    let s = speller_with_words(&dir, "en_US", &words);
    for ok in [
        "café", "Café", "CAFÉ", "naïve", "résumé", "façade", "œuvre", "Zoë",
    ] {
        assert!(s.check_word(ok), "{ok:?} should be accepted");
    }
    assert!(flagged(&s, "the café the naïve résumé", None).is_empty());
    // Folding only removes marks; the base word must still be right.
    for bad in ["cafës", "naïf", "qüick"] {
        assert!(!s.check_word(bad), "{bad:?} should be misspelled");
    }
    assert_eq!(flagged(&s, "the naïf", None), misspelled(&["naïf"]));

    // Other languages keep their accents exactly.
    let fr = TempDir::new("accents-fr");
    let s = speller_with_words(&fr, "fr_FR", &words);
    assert!(s.check_word("cafe"));
    assert!(!s.check_word("café"));
}

#[test]
fn soft_hyphens_in_ignore_and_remove() {
    let (_dir, mut s) = mini();
    s.ignore_all("qu\u{AD}ikc");
    assert!(s.is_ignored("quikc"));
    assert!(s.is_ignored("qu\u{AD}ikc"));
    assert!(s.is_ignored(" Quikc "));
    assert!(flagged(&s, "qu\u{AD}ikc quikc", None).is_empty());

    s.add_to_dictionary("zor\u{AD}bix").unwrap();
    assert!(s.check_word("zorbix"));
    assert!(s.remove_from_dictionary("zor\u{AD}bix ").unwrap());
    assert!(!s.check_word("zorbix"));
    assert!(!s.remove_from_dictionary("  ").unwrap());
    assert!(!s.remove_from_dictionary("\u{AD}").unwrap());
}

#[test]
fn debug_output_and_thread_safety() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<Speller>();
    let (_dir, s) = mini();
    let shown = format!("{s:?}");
    assert!(shown.contains("en-US"), "{shown}");
}

#[test]
fn malformed_input_never_panics() {
    let (_dir, s) = mini();
    let nasty = [
        "\u{0}\u{1}\u{FEFF}\u{200B}\u{200D}",
        "'''''",
        "-----",
        "a-",
        "-a",
        "....",
        "e..g",
        ".e.g",
        "@@@",
        "http://",
        "www.",
        "\u{301}\u{301}",
        "a\u{301}b",
        "🏳️‍🌈",
        "Ⅻ",
        "ǅungla",
        "ß",
        "İstanbul",
        "\u{AD}\u{AD}",
        "\u{2011}\u{2011}",
        "x\u{2011}",
        "a\u{FFFC}\u{FFFC}b",
    ];
    for text in nasty {
        for caret in [None, Some(0), Some(text.len()), Some(usize::MAX)] {
            let _ = flagged(&s, text, caret);
        }
        let _ = s.check_word(text);
        let _ = s.suggest_with_timeout(text, 3, Duration::from_millis(20));
    }
    let long = "abc ".repeat(10_000) + &"x".repeat(100_000);
    let _ = s.check_text(&long, Some(5));
}

#[test]
fn english_knows_common_computing_words() {
    // Words Word accepts that Hunspell's en_US list lacks, in running text.
    let dir = TempDir::new("supplement");
    let s = speller_with_words(&dir, "en_US", &["the", "and", "in", "of", "for"]);
    let text = "Cybersecurity and the rollout of VMware vSphere in PowerShell for LANs, \
                Wi-Fi and macOS; the nginx timeframe.";
    assert!(
        flagged(&s, text, None).is_empty(),
        "{:?}",
        flagged(&s, text, None)
    );
    assert!(s.check_word("VMware's"));
    // Brand names keep their capitals; misspellings stay flagged.
    assert_eq!(
        flagged(&s, "vmware and the rolout", None),
        misspelled(&["vmware", "rolout"])
    );
    // Not for other languages.
    let fr = TempDir::new("supplement-fr");
    let s = speller_with_words(&fr, "fr_FR", &["le"]);
    assert!(!s.check_word("cybersecurity"));
    assert!(!s.check_word("VMware"));
}
