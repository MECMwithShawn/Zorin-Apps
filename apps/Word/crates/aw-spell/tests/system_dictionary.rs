//! Tests against the installed Hunspell en_US dictionary (package hunspell-en-us).
//! Each test prints a message and passes when the dictionary is not installed.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use aw_spell::{Issue, Speller, dictionary_search_path, find_dictionary};

/// A disposable folder inside Cargo's per-target temporary folder.
struct Scratch(PathBuf);

impl Scratch {
    fn new(label: &str) -> Scratch {
        static N: AtomicU64 = AtomicU64::new(0);
        let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
            "aw-spell-{label}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Scratch(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The system en_US speller with a private custom dictionary, or `None` (with a message).
fn en_us() -> Option<(Scratch, Speller)> {
    let Some(files) = find_dictionary("en-US", &dictionary_search_path()) else {
        eprintln!("SKIP: no en_US Hunspell dictionary installed (hunspell-en-us)");
        return None;
    };
    let scratch = Scratch::new("system");
    let custom = scratch.0.join("custom.dic");
    let speller = Speller::load_with_paths(&files.aff, &files.dic, Some(&custom))
        .expect("installed en_US dictionary should load");
    Some((scratch, speller))
}

#[test]
fn known_words_and_misspellings() {
    let Some((_scratch, s)) = en_us() else { return };
    assert_eq!(s.lang(), "en-US");
    for ok in [
        "the",
        "receive",
        "don't",
        "don’t",
        "O'Brien",
        "O’Brien",
        "HELLO",
        "Hello",
        "e.g.",
        "i.e.",
        "U.S.",
        "Ph.D.",
        "etc.",
        "Mr.",
        "Mrs.",
        "Messrs.",
        "well-known",
        "e-mail",
        // hunspell-en-us is ASCII only; accented loanwords are accepted as in Word.
        "café",
        "naïve",
        "résumé",
        "façade",
        "fiancée",
        "Zoë",
    ] {
        assert!(s.check_word(ok), "{ok:?} should be correct");
    }
    for bad in [
        "teh",
        "recieve",
        "definately",
        "accomodate",
        "speling",
        "colour",
    ] {
        assert!(!s.check_word(bad), "{bad:?} should be misspelled");
    }
}

#[test]
fn suggestions_contain_the_intended_word() {
    let Some((_scratch, s)) = en_us() else { return };
    let first = |word: &str| {
        let list = s.suggest_with_timeout(word, 5, Duration::from_secs(5));
        assert!(list.len() <= 5, "{word}: {list:?}");
        list
    };
    assert_eq!(first("teh")[0], "the");
    assert_eq!(first("Teh")[0], "The");
    assert_eq!(first("recieve")[0], "receive");
    assert_eq!(first("speling")[0], "spelling");
    assert!(first("definately").contains(&"definitely".to_owned()));
    assert!(first("accomodate").contains(&"accommodate".to_owned()));
    // "t eh"-style splits are filtered out.
    assert!(!first("teh").iter().any(|w| w.contains(' ')));
    // The default time limit is enough for ordinary words.
    assert!(s.suggest("recieve", 5).contains(&"receive".to_owned()));
}

#[test]
fn a_realistic_paragraph() {
    let Some((_scratch, s)) = en_us() else { return };
    let text = "Teh committee will recieve the the report from O’Brien’s team (see \
                https://example.com/reprot and ~/Documents/draft.docx) by 3pm, e.g. via \
                NASA's FTP server.";
    let issues = s.check_text(text, None);
    let found: Vec<(&str, Issue)> = issues.iter().map(|(r, i)| (&text[r.clone()], *i)).collect();
    assert_eq!(
        found,
        vec![
            ("Teh", Issue::Misspelled),
            ("recieve", Issue::Misspelled),
            ("the", Issue::RepeatedWord),
        ]
    );
    // While the caret is in "recieve" it is not reported.
    let caret = text.find("recieve").unwrap() + 3;
    assert!(
        !s.check_text(text, Some(caret))
            .iter()
            .any(|(r, _)| &text[r.clone()] == "recieve")
    );
}

#[test]
fn custom_words_persist_across_sessions() {
    let Some(files) = find_dictionary("en-US", &dictionary_search_path()) else {
        eprintln!("SKIP: no en_US Hunspell dictionary installed (hunspell-en-us)");
        return;
    };
    let scratch = Scratch::new("persist");
    let custom = scratch.0.join("config/custom.dic");
    let mut first = Speller::load_with_paths(&files.aff, &files.dic, Some(&custom)).unwrap();
    assert!(!first.check_word("Axentra"));
    first.add_to_dictionary("Axentra").unwrap();
    drop(first);
    let second = Speller::load_with_paths(&files.aff, &files.dic, Some(&custom)).unwrap();
    assert!(second.check_word("Axentra"));
    assert!(second.check_text("Axentra Word", None).is_empty());
    assert_eq!(fs::read_to_string(&custom).unwrap(), "Axentra\n");
}

/// Builds `words` words of ordinary prose with punctuation and a few misspellings.
fn sample_text(words: usize) -> String {
    const PROSE: &[&str] = &[
        "The",
        "quick",
        "brown",
        "fox",
        "jumps",
        "over",
        "the",
        "lazy",
        "dog,",
        "and",
        "then",
        "it",
        "runs",
        "into",
        "the",
        "forest.",
        "Meanwhile,",
        "a",
        "committee",
        "will",
        "recieve",
        "the",
        "report",
        "about",
        "teh",
        "budget;",
        "nobody",
        "knows",
        "why",
        "O’Brien",
        "didn't",
        "attend",
        "(again).",
        "Spelling",
        "matters",
        "in",
        "every",
        "document",
        "we",
        "write,",
        "especially",
        "formal",
        "letters",
        "and",
        "reports",
        "for",
        "the",
        "board.",
        "See",
        "e.g.",
        "section",
        "4",
        "of",
        "the",
        "U.S.",
        "guidelines",
        "at",
        "www.example.com",
        "today.",
    ];
    let mut out = String::new();
    for i in 0..words {
        if i > 0 {
            out.push(' ');
        }
        out.push_str(PROSE[i % PROSE.len()]);
    }
    out
}

/// Checks 10,000 words of prose and returns the best time of several runs (after a warm-up),
/// so other processes on the machine do not decide the result. Every run must find the same
/// issues.
fn best_time_for_ten_thousand_words(s: &Speller) -> Duration {
    let text = sample_text(10_000);
    let issues = s.check_text(&text, None);
    assert!(!issues.is_empty());
    let mut best = Duration::MAX;
    for _ in 0..7 {
        let start = Instant::now();
        let again = s.check_text(&text, None);
        best = best.min(start.elapsed());
        assert_eq!(again, issues);
    }
    eprintln!("check_text: 10,000 words in {best:?} (best of 7)");
    best
}

/// The product budget: 10,000 words in under 50 ms. Measured on an optimised build; in the
/// default (debug) test run this crate is unoptimised and other builds share the machine,
/// so the time there says little (it ranged from 17 to 53 ms on the same code).
#[test]
#[ignore = "timing; run with: cargo test --release -p aw-spell -- --ignored"]
fn ten_thousand_words_in_under_fifty_milliseconds() {
    let Some((_scratch, s)) = en_us() else { return };
    let best = best_time_for_ten_thousand_words(&s);
    assert!(
        best < Duration::from_millis(50),
        "10,000 words took {best:?}; the budget is 50 ms"
    );
}

/// The default test run still catches an order-of-magnitude slowdown (a quadratic scan, a
/// dictionary reload per word) with a budget no busy machine or debug build comes near.
#[test]
fn ten_thousand_words_without_a_large_slowdown() {
    let Some((_scratch, s)) = en_us() else { return };
    let best = best_time_for_ten_thousand_words(&s);
    assert!(
        best < Duration::from_secs(1),
        "10,000 words took {best:?}; even unoptimised this should be far below 1 s"
    );
}

#[test]
fn suggestion_timeouts_are_honoured() {
    let Some((_scratch, s)) = en_us() else { return };
    // Long nonsense makes spellbook's n-gram scan take 100 ms or more. Best of three, so one
    // run preempted on a busy machine does not fail the test; an ignored timeout makes
    // every run slow.
    let junk = "thisisaverylongwordthatdoesnotexistanywhereatall";
    let best = (0..3)
        .map(|_| {
            let start = Instant::now();
            let _ = s.suggest_with_timeout(junk, 5, Duration::from_millis(5));
            start.elapsed()
        })
        .min()
        .unwrap();
    assert!(best < Duration::from_millis(100), "took {best:?}");
}

#[test]
fn loading_by_language_tag() {
    if find_dictionary("en-US", &dictionary_search_path()).is_none() {
        eprintln!("SKIP: no en_US Hunspell dictionary installed (hunspell-en-us)");
        return;
    }
    assert!(aw_spell::available_languages().contains(&"en-US".to_owned()));
    assert_eq!(
        find_dictionary("en", &dictionary_search_path())
            .unwrap()
            .lang,
        "en-US"
    );
    assert!(Speller::load("zz-ZZ").is_none());
}
