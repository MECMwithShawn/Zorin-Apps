//! Spelling suggestions with a time limit.
//!
//! spellbook finds suggestions in two stages: cheap edits (swapped, missing, extra or wrong
//! letters, the `REP` table) and, when those find nothing of high quality, an n-gram scan of
//! the whole word list. The scan takes 5–25 ms for normal words and over 100 ms for long
//! nonsense, and it cannot be interrupted. So the search runs on a short-lived worker thread
//! that reports the edit results first and the complete list second; the caller waits until
//! its deadline and keeps the best list that arrived. A late worker finishes on its own and
//! is discarded; it only reads the shared, immutable dictionary. A panic inside spellbook is
//! contained in the worker.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use spellbook::Dictionary;

use crate::text::{self, Casing};

/// Words longer than this (in characters) get no dictionary suggestions; Word behaves the
/// same, and the n-gram scan would take hundreds of milliseconds.
pub(crate) const MAX_SUGGEST_CHARS: usize = 64;

/// Edit and n-gram suggestions from spellbook, within `timeout`.
pub(crate) fn dictionary_suggestions(
    dict: &Arc<Dictionary>,
    word: &str,
    timeout: Duration,
) -> Vec<String> {
    let deadline = Instant::now() + timeout;
    let (tx, rx) = mpsc::channel::<(bool, Vec<String>)>();
    let cancelled = Arc::new(AtomicBool::new(false));
    let worker_dict = Arc::clone(dict);
    let worker_cancelled = Arc::clone(&cancelled);
    let worker_word = word.to_owned();
    let spawned = thread::Builder::new()
        .name("aw-spell-suggest".to_owned())
        .spawn(move || {
            let mut out = Vec::new();
            worker_dict
                .suggester()
                .with_ngram_suggestions(false)
                .suggest(&worker_word, &mut out);
            if tx.send((false, out.clone())).is_err() || worker_cancelled.load(Ordering::Relaxed) {
                return;
            }
            worker_dict.suggest(&worker_word, &mut out);
            let _ = tx.send((true, out));
        });
    if spawned.is_err() {
        // No thread available: fall back to the cheap edits on this thread.
        let mut out = Vec::new();
        dict.suggester()
            .with_ngram_suggestions(false)
            .suggest(word, &mut out);
        return out;
    }

    let mut best = Vec::new();
    // Stops at the deadline, on the complete list, or when the worker ended early (panic).
    while let Some(left) = deadline.checked_duration_since(Instant::now())
        && let Ok((complete, list)) = rx.recv_timeout(left)
    {
        best = list;
        if complete {
            break;
        }
    }
    cancelled.store(true, Ordering::Relaxed);
    best
}

/// Custom-dictionary words close to `word`: edit distance 1 for words of up to four
/// characters, 2 for longer ones. Returned closest first, with `word`'s capitalisation.
pub(crate) fn custom_candidates<'a>(
    word: &str,
    custom: impl Iterator<Item = &'a str>,
) -> Vec<(usize, String)> {
    let input: Vec<char> = word.chars().flat_map(char::to_lowercase).collect();
    let limit = if input.len() <= 4 { 1 } else { 2 };
    let mut found: Vec<(usize, String)> = custom
        .filter_map(|entry| {
            let candidate: Vec<char> = entry.chars().flat_map(char::to_lowercase).collect();
            if candidate.len().abs_diff(input.len()) > limit {
                return None;
            }
            let distance = osa_distance(&input, &candidate);
            (distance <= limit).then(|| (distance, adapt_casing(word, entry)))
        })
        .collect();
    found.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    found
}

/// Gives a custom-dictionary entry the capitalisation of what was typed.
fn adapt_casing(typed: &str, entry: &str) -> String {
    match (text::casing(typed), text::casing(entry)) {
        (Casing::Upper, _) if typed.chars().count() > 1 => entry.to_uppercase(),
        (Casing::Title, Casing::Lower) => text::titlecase(entry),
        _ => entry.to_owned(),
    }
}

/// Orders, filters and caps the merged suggestion list.
///
/// * drops the word itself, blanks, duplicates and two-word splits with a stray single
///   letter ("t eh" for "teh");
/// * moves the likeliest typing slips to the front, keeping spellbook's order otherwise:
///   first a different capitalisation only ("hELLO" → "Hello"), then one swapped pair of
///   neighbours ("teh" → "the") or one doubled or undoubled letter ("speling" → "spelling");
/// * writes the typographic apostrophe back when the word was typed with one.
pub(crate) fn rank(word: &str, candidates: Vec<String>, max: usize) -> Vec<String> {
    let input: Vec<char> = word.chars().flat_map(char::to_lowercase).collect();
    let curly = word.contains(text::CURLY_APOSTROPHE) && !word.contains('\'');
    let mut seen = HashSet::new();
    let mut ranked: Vec<(u8, String)> = Vec::with_capacity(candidates.len());
    for candidate in candidates {
        let candidate = if curly {
            candidate.replace('\'', "\u{2019}")
        } else {
            candidate
        };
        if candidate == word || candidate.trim().is_empty() || has_stray_letter(&candidate) {
            continue;
        }
        if !seen.insert(candidate.clone()) {
            continue;
        }
        let lowered: Vec<char> = candidate.chars().flat_map(char::to_lowercase).collect();
        let class = if lowered == input {
            0
        } else if is_adjacent_swap(&input, &lowered) || is_doubling(&input, &lowered) {
            1
        } else {
            2
        };
        ranked.push((class, candidate));
    }
    ranked.sort_by_key(|(class, _)| *class);
    ranked.truncate(max);
    ranked.into_iter().map(|(_, s)| s).collect()
}

/// True for multi-word suggestions with a one-letter part other than "a", "A" or "I".
fn has_stray_letter(candidate: &str) -> bool {
    candidate.contains(' ')
        && candidate
            .split(' ')
            .any(|part| part.chars().count() == 1 && !matches!(part, "a" | "A" | "I"))
}

/// `b` is `a` with exactly one pair of neighbouring characters swapped.
fn is_adjacent_swap(a: &[char], b: &[char]) -> bool {
    if a.len() != b.len() || a.len() < 2 {
        return false;
    }
    let Some(i) = a.iter().zip(b).position(|(x, y)| x != y) else {
        return false;
    };
    i + 1 < a.len() && a[i] == b[i + 1] && a[i + 1] == b[i] && a[i + 2..] == b[i + 2..]
}

/// One string is the other with one letter doubled ("speling" / "spelling").
fn is_doubling(a: &[char], b: &[char]) -> bool {
    let (short, long) = match a.len().cmp(&b.len()) {
        std::cmp::Ordering::Less => (a, b),
        std::cmp::Ordering::Greater => (b, a),
        std::cmp::Ordering::Equal => return false,
    };
    if long.len() != short.len() + 1 {
        return false;
    }
    let i = short
        .iter()
        .zip(long)
        .position(|(x, y)| x != y)
        .unwrap_or(short.len());
    short[i..] == long[i + 1..]
        && ((i > 0 && long[i] == long[i - 1]) || (i + 1 < long.len() && long[i] == long[i + 1]))
}

/// Optimal string alignment distance (Levenshtein plus adjacent transpositions).
pub(crate) fn osa_distance(a: &[char], b: &[char]) -> usize {
    if a.is_empty() {
        return b.len();
    }
    if b.is_empty() {
        return a.len();
    }
    let width = b.len() + 1;
    let mut prev2 = vec![0usize; width];
    let mut prev: Vec<usize> = (0..width).collect();
    let mut cur = vec![0usize; width];
    for i in 1..=a.len() {
        cur[0] = i;
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            let mut best = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                best = best.min(prev2[j - 2] + 1);
            }
            cur[j] = best;
        }
        std::mem::swap(&mut prev2, &mut prev);
        std::mem::swap(&mut prev, &mut cur);
    }
    prev[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chars(s: &str) -> Vec<char> {
        s.chars().collect()
    }

    #[test]
    fn distances() {
        assert_eq!(osa_distance(&chars(""), &chars("abc")), 3);
        assert_eq!(osa_distance(&chars("abc"), &chars("")), 3);
        assert_eq!(osa_distance(&chars("teh"), &chars("the")), 1);
        assert_eq!(osa_distance(&chars("recieve"), &chars("receive")), 1);
        assert_eq!(osa_distance(&chars("kitten"), &chars("sitting")), 3);
        assert_eq!(osa_distance(&chars("axentar"), &chars("axentra")), 1);
        assert_eq!(osa_distance(&chars("same"), &chars("same")), 0);
    }

    #[test]
    fn slip_detection() {
        assert!(is_adjacent_swap(&chars("teh"), &chars("the")));
        assert!(is_adjacent_swap(&chars("recieve"), &chars("receive")));
        assert!(!is_adjacent_swap(&chars("abc"), &chars("cba")));
        assert!(!is_adjacent_swap(&chars("abc"), &chars("abc")));
        assert!(!is_adjacent_swap(&chars("ab"), &chars("abc")));
        assert!(is_doubling(&chars("speling"), &chars("spelling")));
        assert!(is_doubling(&chars("untill"), &chars("until")));
        assert!(is_doubling(&chars("acomodate"), &chars("accomodate")));
        assert!(!is_doubling(&chars("speling"), &chars("spieling")));
        assert!(!is_doubling(&chars("abc"), &chars("abc")));
    }

    #[test]
    fn ranking() {
        let ranked = rank(
            "Teh",
            [
                "Eh", "Th", "Te", "T eh", "Te h", "The", "Teh", "Tech", "The",
            ]
            .map(String::from)
            .to_vec(),
            5,
        );
        assert_eq!(ranked, vec!["The", "Eh", "Th", "Te", "Tech"]);

        let ranked = rank(
            "speling",
            ["spieling", "spelling", "seeling"]
                .map(String::from)
                .to_vec(),
            5,
        );
        assert_eq!(ranked, vec!["spelling", "spieling", "seeling"]);

        let ranked = rank("hELLO", ["hell", "Hello"].map(String::from).to_vec(), 5);
        assert_eq!(ranked, vec!["Hello", "hell"]);

        // "a lot" is a fine split; the stray-letter filter keeps it.
        assert_eq!(
            rank("alot", vec!["a lot".into(), "allot".into()], 5),
            vec!["allot", "a lot"]
        );
        assert!(rank("x", vec!["y".into()], 0).is_empty());
        assert!(rank("x", vec![" ".into(), String::new()], 5).is_empty());
    }

    #[test]
    fn curly_apostrophes_are_kept() {
        assert_eq!(
            rank("dont\u{2019}", vec!["don't".into()], 5),
            vec!["don\u{2019}t"]
        );
        assert_eq!(rank("dont'", vec!["don't".into()], 5), vec!["don't"]);
    }

    #[test]
    fn custom_matches() {
        let custom = ["Axentra", "zorbix", "unrelated"];
        let found = custom_candidates("Axentar", custom.iter().copied());
        assert_eq!(found, vec![(1, "Axentra".to_owned())]);
        let found = custom_candidates("ZORBX", custom.iter().copied());
        assert_eq!(found, vec![(1, "ZORBIX".to_owned())]);
        let found = custom_candidates("Zorbx", custom.iter().copied());
        assert_eq!(found, vec![(1, "Zorbix".to_owned())]);
        // Short words only allow one edit.
        assert!(custom_candidates("zbx", ["zorbix"].into_iter()).is_empty());
        assert!(custom_candidates("abc", std::iter::empty()).is_empty());
    }
}
