//! AutoCorrect and AutoFormat as you type (research/editing-behaviours.md §6.2, §7;
//! research/word-features.md §3.7; GAPS.md A11).
//!
//! The rules are pure functions over a paragraph's text so they can be tested without
//! an editor; [`Editor::after_delimiter`] applies them. Every firing is one undo record
//! ("AutoCorrect" / "AutoFormat") after the typing that contained the delimiter, so
//! Ctrl+Z undoes only the correction.

use std::ops::Range;
use std::sync::Arc;

use aw_model::{
    CH_COLUMN_BREAK, CH_OBJECT, DocPos, Hyperlink, NumFmt, RunProps, Selection, VertAlign,
};

use crate::lists::ListTrigger;
use crate::ops::{self, SpanAttrs};
use crate::units::{floor_char, is_sentence_start, is_word_char};
use crate::{AutoCorrectOptions, Editor};

/// Symbol entries of Word's AutoCorrect list (the "symbols" switch).
pub(crate) const SYMBOLS: &[(&str, &str)] = &[
    ("(c)", "\u{A9}"),
    ("(r)", "\u{AE}"),
    ("(tm)", "\u{2122}"),
    ("(e)", "\u{20AC}"),
    ("...", "\u{2026}"),
    ("-->", "\u{2192}"),
    ("<--", "\u{2190}"),
    ("==>", "\u{21D2}"),
    ("<==", "\u{21D0}"),
    ("<=>", "\u{21D4}"),
    (":-)", "\u{263A}"),
    (":)", "\u{263A}"),
    (":-(", "\u{2639}"),
    (":(", "\u{2639}"),
];

/// Fraction entries ("Fractions (1/2) with fraction character").
pub(crate) const FRACTIONS: &[(&str, &str)] =
    &[("1/2", "\u{BD}"), ("1/4", "\u{BC}"), ("3/4", "\u{BE}")];

/// Common misspellings from Word's "Replace text as you type" list (whole words).
pub(crate) const MISSPELLINGS: &[(&str, &str)] = &[
    ("abotu", "about"),
    ("accomodate", "accommodate"),
    ("accross", "across"),
    ("acheive", "achieve"),
    ("acn", "can"),
    ("adn", "and"),
    ("adress", "address"),
    ("agian", "again"),
    ("ahve", "have"),
    ("alot", "a lot"),
    ("alwasy", "always"),
    ("amke", "make"),
    ("apparant", "apparent"),
    ("aquire", "acquire"),
    ("arguement", "argument"),
    ("basicly", "basically"),
    ("beacuse", "because"),
    ("becasue", "because"),
    ("becuase", "because"),
    ("beggining", "beginning"),
    ("begining", "beginning"),
    ("beleive", "believe"),
    ("beleived", "believed"),
    ("buisness", "business"),
    ("calender", "calendar"),
    ("cemetary", "cemetery"),
    ("cna", "can"),
    ("collegue", "colleague"),
    ("comming", "coming"),
    ("comittee", "committee"),
    ("commitee", "committee"),
    ("completly", "completely"),
    ("concious", "conscious"),
    ("coudl", "could"),
    ("couldnt", "couldn't"),
    ("definately", "definitely"),
    ("didnt", "didn't"),
    ("dissapoint", "disappoint"),
    ("doesnt", "doesn't"),
    ("doign", "doing"),
    ("dont", "don't"),
    ("embarass", "embarrass"),
    ("enviroment", "environment"),
    ("excercise", "exercise"),
    ("existance", "existence"),
    ("experiance", "experience"),
    ("familar", "familiar"),
    ("febuary", "February"),
    ("finaly", "finally"),
    ("foriegn", "foreign"),
    ("fourty", "forty"),
    ("freind", "friend"),
    ("gaurd", "guard"),
    ("goign", "going"),
    ("goverment", "government"),
    ("grammer", "grammar"),
    ("guage", "gauge"),
    ("happend", "happened"),
    ("harrass", "harass"),
    ("hda", "had"),
    ("hieght", "height"),
    ("hte", "the"),
    ("htis", "this"),
    ("i", "I"),
    ("immediatly", "immediately"),
    ("independant", "independent"),
    ("interupt", "interrupt"),
    ("irrelevent", "irrelevant"),
    ("isnt", "isn't"),
    ("jsut", "just"),
    ("knowlege", "knowledge"),
    ("knwo", "know"),
    ("lenght", "length"),
    ("libary", "library"),
    ("liek", "like"),
    ("lisence", "license"),
    ("maintainance", "maintenance"),
    ("millenium", "millennium"),
    ("minature", "miniature"),
    ("mkae", "make"),
    ("nad", "and"),
    ("neccessary", "necessary"),
    ("neice", "niece"),
    ("noticable", "noticeable"),
    ("occassion", "occasion"),
    ("occured", "occurred"),
    ("occurence", "occurrence"),
    ("ocurred", "occurred"),
    ("ommision", "omission"),
    ("orignal", "original"),
    ("paralell", "parallel"),
    ("peice", "piece"),
    ("percieve", "perceive"),
    ("persue", "pursue"),
    ("posession", "possession"),
    ("prefered", "preferred"),
    ("privelege", "privilege"),
    ("pronounciation", "pronunciation"),
    ("publically", "publicly"),
    ("questionaire", "questionnaire"),
    ("realy", "really"),
    ("reccomend", "recommend"),
    ("reciept", "receipt"),
    ("recieve", "receive"),
    ("recieved", "received"),
    ("recomend", "recommend"),
    ("refered", "referred"),
    ("relevent", "relevant"),
    ("religous", "religious"),
    ("rember", "remember"),
    ("repitition", "repetition"),
    ("rythm", "rhythm"),
    ("secratary", "secretary"),
    ("sentance", "sentence"),
    ("seperate", "separate"),
    ("shoudl", "should"),
    ("shouldnt", "shouldn't"),
    ("sieze", "seize"),
    ("smae", "same"),
    ("speach", "speech"),
    ("strenght", "strength"),
    ("succesful", "successful"),
    ("succesfully", "successfully"),
    ("supercede", "supersede"),
    ("suprise", "surprise"),
    ("taht", "that"),
    ("tatoo", "tattoo"),
    ("teh", "the"),
    ("tehre", "there"),
    ("thats", "that's"),
    ("theyre", "they're"),
    ("thier", "their"),
    ("threshhold", "threshold"),
    ("thsi", "this"),
    ("tomorow", "tomorrow"),
    ("tommorow", "tomorrow"),
    ("tommorrow", "tomorrow"),
    ("tounge", "tongue"),
    ("truely", "truly"),
    ("twelth", "twelfth"),
    ("tyrany", "tyranny"),
    ("unforseen", "unforeseen"),
    ("unfortunatly", "unfortunately"),
    ("untill", "until"),
    ("useable", "usable"),
    ("vaccuum", "vacuum"),
    ("vegtable", "vegetable"),
    ("visable", "visible"),
    ("waht", "what"),
    ("wasnt", "wasn't"),
    ("wehn", "when"),
    ("wellcome", "welcome"),
    ("whcih", "which"),
    ("whereever", "wherever"),
    ("whta", "what"),
    ("wich", "which"),
    ("wierd", "weird"),
    ("wiht", "with"),
    ("withold", "withhold"),
    ("wnat", "want"),
    ("wouldnt", "wouldn't"),
    ("writting", "writing"),
    ("yeild", "yield"),
    ("yera", "year"),
    ("youre", "you're"),
    ("yuor", "your"),
];

/// "First Letter" exceptions: abbreviations after which no sentence starts.
const ABBREVIATIONS: &[&str] = &[
    "abbr", "abs", "acad", "approx", "appt", "apr", "assn", "assoc", "asst", "aug", "ave", "bldg",
    "blvd", "capt", "cf", "co", "corp", "dec", "dept", "dr", "e.g", "eg", "esp", "est", "etc",
    "feb", "fig", "figs", "fri", "gen", "gov", "hrs", "i.e", "ie", "inc", "incl", "intl", "jan",
    "jr", "jul", "jun", "lt", "ltd", "mar", "max", "min", "misc", "mon", "mr", "mrs", "ms", "mt",
    "no", "nov", "oct", "pp", "prof", "rd", "ref", "rev", "sat", "sec", "sep", "sept", "sgt", "sr",
    "st", "sun", "tel", "thu", "thurs", "tue", "tues", "univ", "vol", "vs", "wed", "yr",
];

/// "INitial CAps" exceptions.
const TWO_CAPS_EXCEPTIONS: &[&str] = &[
    "IDs", "CDs", "PCs", "TVs", "OKs", "MBs", "GBs", "KBs", "TBs", "VMs", "OSs",
];

/// Words the caps-lock fix leaves alone.
const CAPS_LOCK_EXCEPTIONS: &[&str] = &["iOS"];

const DAYS: &[&str] = &[
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
];

/// What a correction does to a byte range of the paragraph.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum FixKind {
    /// Replace the text (keeping the first character's formatting).
    Text(String),
    /// Turn the range into a hyperlink to this URL with the Hyperlink style.
    Link(String),
    /// Superscript the range (ordinals).
    Superscript,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Fix {
    pub range: Range<usize>,
    pub kind: FixKind,
}

/// Context of the paragraph the delimiter was typed in.
#[derive(Clone, Debug, Default)]
pub(crate) struct Where {
    /// The paragraph is in a table cell and is the cell's first paragraph.
    pub first_in_cell: bool,
    /// Byte ranges that are already hyperlinks.
    pub links: Vec<Range<usize>>,
}

/// Curly form of a typed straight quote from the character before it (§7.2).
pub(crate) fn smart_quote(prev: Option<char>, quote: char) -> char {
    let opening = match prev {
        None => true,
        Some(c) => {
            c.is_whitespace()
                || matches!(
                    c,
                    '(' | '[' | '{' | '<' | '\u{2014}' | '\u{2013}' | CH_COLUMN_BREAK
                )
                || (quote == '"' && c == '\u{2018}')
                || (quote == '\'' && c == '\u{201C}')
        }
    };
    match (quote == '"', opening) {
        (true, true) => '\u{201C}',
        (true, false) => '\u{201D}',
        (false, true) => '\u{2018}',
        (false, false) => '\u{2019}',
    }
}

/// Opening punctuation skipped before a word.
fn is_opener(c: char) -> bool {
    matches!(
        c,
        '"' | '\'' | '\u{201C}' | '\u{2018}' | '(' | '[' | '{' | '\u{AB}'
    )
}

/// Copy the case pattern of `typed` onto `replacement` (Teh -> The, TEH -> THE).
fn propagate_case(typed: &str, replacement: &str) -> String {
    let letters: Vec<char> = typed.chars().filter(|c| c.is_alphabetic()).collect();
    if letters.len() > 1 && letters.iter().all(|c| c.is_uppercase()) {
        return replacement.to_uppercase();
    }
    if letters.first().is_some_and(|c| c.is_uppercase()) {
        let mut it = replacement.chars();
        return match it.next() {
            Some(f) => f.to_uppercase().collect::<String>() + it.as_str(),
            None => String::new(),
        };
    }
    replacement.to_owned()
}

/// URL recognised in a token: `(start offset in token, length, link target)` (§7.2).
pub(crate) fn url_of(token: &str) -> Option<(usize, usize, String)> {
    let lead = token.len() - token.trim_start_matches(is_opener).len();
    let core = token[lead..].trim_end_matches([
        '.', ',', ';', ':', '!', '?', ')', ']', '\'', '"', '\u{201D}', '\u{2019}',
    ]);
    if core.is_empty() || core.chars().any(char::is_whitespace) {
        return None;
    }
    let lower = core.to_ascii_lowercase();
    let url = if ["http://", "https://", "ftp://", "file://"]
        .iter()
        .any(|p| lower.starts_with(p) && lower.len() > p.len())
    {
        core.to_owned()
    } else if let Some(rest) = lower.strip_prefix("www.") {
        let mut parts = rest.splitn(2, '.');
        let (a, b) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
        if a.is_empty() || b.is_empty() {
            return None;
        }
        format!("http://{core}")
    } else if (lower.starts_with("mailto:") && lower.len() > 7)
        || (core.starts_with("\\\\") && core.len() > 2)
    {
        core.to_owned()
    } else {
        let at = core.find('@')?;
        let (user, domain) = (&core[..at], &core[at + 1..]);
        let dot = domain.rfind('.')?;
        let tld = &domain[dot + 1..];
        if user.is_empty() || dot == 0 || tld.is_empty() || !tld.chars().all(is_word_char) {
            return None;
        }
        format!("mailto:{core}")
    };
    Some((lead, core.len(), url))
}

/// Value of a roman numeral (1..=3999), `None` when malformed.
fn roman_value(s: &str) -> Option<u32> {
    let v = |c: char| match c.to_ascii_lowercase() {
        'i' => Some(1),
        'v' => Some(5),
        'x' => Some(10),
        'l' => Some(50),
        'c' => Some(100),
        'd' => Some(500),
        'm' => Some(1000),
        _ => None,
    };
    let vals: Vec<i64> = s.chars().map(v).collect::<Option<_>>()?;
    let mut total = 0i64;
    for (i, &x) in vals.iter().enumerate() {
        if vals.get(i + 1).is_some_and(|&n| n > x) {
            total -= x;
        } else {
            total += x;
        }
    }
    u32::try_from(total).ok().filter(|&t| t > 0)
}

fn is_roman(s: &str) -> bool {
    (1..=4).contains(&s.len())
        && (s.chars().all(|c| "ivxlcdm".contains(c)) || s.chars().all(|c| "IVXLCDM".contains(c)))
}

/// A paragraph start that could become a list label (`1.` `a)` `iv.`): AutoCorrect
/// leaves it alone so AutoFormat can see it.
fn looks_like_label(token: &str) -> bool {
    !token.is_empty()
        && (token.len() <= 3 && token.chars().all(|c| c.is_ascii_digit())
            || token.chars().count() == 1 && token.chars().all(|c| c.is_ascii_alphabetic())
            || is_roman(token))
}

/// AutoFormat list trigger for the paragraph text before a typed Space/Tab (§6.2).
/// `after_letter_list`: the previous list uses letters (then `i.` is a letter).
pub(crate) fn list_trigger(before: &str, after_letter_list: bool) -> Option<ListTrigger> {
    match before {
        "*" => {
            return Some(ListTrigger::Bullet {
                text: "\u{F0B7}".into(),
                font: Some("Symbol".into()),
            });
        }
        "-" => {
            return Some(ListTrigger::Bullet {
                text: "\u{2013}".into(),
                font: None,
            });
        }
        ">" => {
            return Some(ListTrigger::Bullet {
                text: "\u{F0D8}".into(),
                font: Some("Wingdings".into()),
            });
        }
        _ => {}
    }
    let (inner, text) = if let Some(x) = before.strip_prefix('(').and_then(|b| b.strip_suffix(')'))
    {
        if !(x.len() <= 3 && !x.is_empty() && x.chars().all(|c| c.is_ascii_digit())
            || x.len() == 1 && x.chars().all(|c| c.is_ascii_lowercase()))
        {
            return None;
        }
        (x, "(%1)")
    } else if let Some(x) = before.strip_suffix('.') {
        (x, "%1.")
    } else {
        (before.strip_suffix(')')?, "%1)")
    };
    if inner.is_empty() {
        return None;
    }
    let (fmt, start) = if inner.len() <= 3 && inner.chars().all(|c| c.is_ascii_digit()) {
        (NumFmt::Decimal, inner.parse().ok()?)
    } else if inner.len() == 1 && inner.chars().all(|c| c.is_ascii_alphabetic()) {
        let c = inner.chars().next()?;
        let roman = matches!(c, 'i' | 'I') && !after_letter_list;
        match (roman, c.is_ascii_lowercase()) {
            (true, true) => (NumFmt::LowerRoman, 1),
            (true, false) => (NumFmt::UpperRoman, 1),
            (false, lowercase) => {
                let v = (c.to_ascii_lowercase() as u32) - ('a' as u32) + 1;
                (
                    if lowercase {
                        NumFmt::LowerLetter
                    } else {
                        NumFmt::UpperLetter
                    },
                    v,
                )
            }
        }
    } else if is_roman(inner) {
        let v = roman_value(inner)?;
        if inner.chars().all(|c| c.is_ascii_lowercase()) {
            (NumFmt::LowerRoman, v)
        } else {
            (NumFmt::UpperRoman, v)
        }
    } else {
        return None;
    };
    Some(ListTrigger::Number {
        fmt,
        text: text.into(),
        start: start.max(1),
    })
}

/// The part of `old` that becomes different text in `new`: `(start, end, replacement)`
/// after dropping the common leading and trailing characters (byte offsets in `old`).
pub(crate) fn changed_part<'a>(old: &str, new: &'a str) -> (usize, usize, &'a str) {
    let prefix: usize = old
        .chars()
        .zip(new.chars())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    let (old_rest, new_rest) = (&old[prefix..], &new[prefix..]);
    let suffix: usize = old_rest
        .chars()
        .rev()
        .zip(new_rest.chars().rev())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    (prefix, old.len() - suffix, &new[prefix..new.len() - suffix])
}

/// Correct ordinal suffix of `n` ("st", "nd", "rd", "th").
fn ordinal_suffix(n: u64) -> &'static str {
    match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    }
}

/// The capitalisation rules applied to a finished word (§7.2 capitalisation group).
fn capitalize(
    text: &str,
    word_start: usize,
    word: &str,
    w: &Where,
    opts: &AutoCorrectOptions,
) -> String {
    let letters_only = !word.is_empty() && word.chars().all(char::is_alphabetic);
    let chars: Vec<char> = word.chars().collect();
    // tHE -> The (Caps Lock left on).
    if opts.fix_caps_lock
        && letters_only
        && chars.len() >= 3
        && chars[0].is_lowercase()
        && chars[1..].iter().all(|c| c.is_uppercase())
        && !CAPS_LOCK_EXCEPTIONS.contains(&word)
    {
        let mut out: String = chars[0].to_uppercase().collect();
        out.extend(chars[1..].iter().flat_map(|c| c.to_lowercase()));
        return out;
    }
    let mut out = word.to_owned();
    // TWo INitial CApitals.
    if opts.correct_two_initial_capitals
        && letters_only
        && chars.len() >= 3
        && chars[0].is_uppercase()
        && chars[1].is_uppercase()
        && chars[2..].iter().all(|c| c.is_lowercase())
        && !TWO_CAPS_EXCEPTIONS.contains(&word)
    {
        let mut s: String = chars[0].to_string();
        s.extend(chars[1].to_lowercase());
        s.extend(chars[2..].iter());
        out = s;
    }
    if opts.capitalize_days && DAYS.contains(&out.as_str()) {
        return propagate_case("X", &out);
    }
    let first = out.chars().next();
    if first.is_some_and(char::is_lowercase) && is_sentence_start(text, word_start) {
        let at_para_start = text[..word_start]
            .trim_start_matches(|c: char| c.is_whitespace() || is_opener(c))
            .is_empty();
        let enabled = if at_para_start && w.first_in_cell {
            opts.capitalize_table_cells
        } else {
            opts.capitalize_sentences
        };
        let after_abbreviation = {
            let before =
                text[..word_start].trim_end_matches(|c: char| c.is_whitespace() || is_opener(c));
            let prev = before
                .rsplit(|c: char| c.is_whitespace())
                .next()
                .unwrap_or("");
            let prev = prev
                .trim_end_matches('.')
                .trim_start_matches(is_opener)
                .to_lowercase();
            !prev.is_empty() && ABBREVIATIONS.contains(&prev.as_str())
        };
        if enabled && !after_abbreviation {
            return propagate_case("X", &out);
        }
    }
    out
}

/// Corrections fired by `delim` typed at `dstart` (the delimiter occupies
/// `dstart..dend`; `dend == dstart` for Enter).
pub(crate) fn corrections(
    text: &str,
    dstart: usize,
    dend: usize,
    delim: char,
    w: &Where,
    opts: &AutoCorrectOptions,
) -> Vec<Fix> {
    let mut fixes = Vec::new();
    let dstart = floor_char(text, dstart);
    let dend = floor_char(text, dend).max(dstart);
    let token_start = text[..dstart]
        .char_indices()
        .rev()
        .find(|&(_, c)| c.is_whitespace() || c == CH_OBJECT || c == CH_COLUMN_BREAK)
        .map_or(0, |(i, c)| i + c.len_utf8());
    let token = &text[token_start..dstart];
    let linked = w
        .links
        .iter()
        .any(|r| r.start < dstart && r.end > token_start);
    let at_para_start = text[..token_start].trim().is_empty();
    let label_guard = at_para_start && matches!(delim, '.' | ')') && looks_like_label(token);
    let urlish =
        token.contains("://") || token.contains('@') || token.to_ascii_lowercase().contains("www.");

    let mut quote_consumed = false;
    if !token.is_empty() && !label_guard {
        if let Some((lead, len, url)) = url_of(token).filter(|_| opts.auto_hyperlinks && !linked) {
            let s = token_start + lead;
            fixes.push(Fix {
                range: s..s + len,
                kind: FixKind::Link(url),
            });
        } else if !linked && !urlish {
            let mut new_token = token.to_owned();
            let mut end = dstart;
            let mut replaced = false;
            // 1. Replacement entries: first with the delimiter ("(c)"), then without.
            let dl = &text[dstart..dend];
            let with_delim = format!("{token}{dl}");
            let symbols: &[(&str, &str)] = if opts.symbols { SYMBOLS } else { &[] };
            let user: Vec<(&str, &str)> = if opts.replace_text {
                opts.replacements
                    .iter()
                    .map(|(a, b)| (a.as_str(), b.as_str()))
                    .collect()
            } else {
                Vec::new()
            };
            let suffix_match = |cand: &str, entries: &[(&str, &str)]| -> Option<(usize, String)> {
                entries.iter().find_map(|(from, to)| {
                    let starts_punct = from.chars().next().is_some_and(|c| !is_word_char(c));
                    let hit = if starts_punct {
                        cand.len() >= from.len()
                            && cand.is_char_boundary(cand.len() - from.len())
                            && cand[cand.len() - from.len()..].eq_ignore_ascii_case(from)
                    } else {
                        cand.eq_ignore_ascii_case(from)
                    };
                    hit.then(|| (cand.len() - from.len(), (*to).to_owned()))
                })
            };
            if !dl.is_empty()
                && let Some((cut, to)) =
                    suffix_match(&with_delim, symbols).or_else(|| suffix_match(&with_delim, &user))
            {
                new_token = format!("{}{}", &with_delim[..cut], to);
                end = dend;
                replaced = true;
                quote_consumed = true;
            }
            if !replaced {
                let lead = token.len() - token.trim_start_matches(is_opener).len();
                let word = &token[lead..];
                let fractions: &[(&str, &str)] = if opts.fractions { FRACTIONS } else { &[] };
                let misspelled: &[(&str, &str)] =
                    if opts.replace_text { MISSPELLINGS } else { &[] };
                let whole = |entries: &[(&str, &str)], case_insensitive: bool| {
                    entries.iter().find_map(|(from, to)| {
                        let hit = if case_insensitive {
                            word.eq_ignore_ascii_case(from) && (*from != "i" || word == "i")
                        } else {
                            word == *from
                        };
                        hit.then(|| propagate_case(word, to))
                    })
                };
                let user_case: Vec<(&str, &str)> = user.clone();
                if let Some((cut, to)) = suffix_match(token, symbols) {
                    new_token = format!("{}{}", &token[..cut], to);
                    replaced = true;
                } else if let Some(to) = whole(fractions, false)
                    .or_else(|| whole(&user_case, true))
                    .or_else(|| whole(misspelled, true))
                {
                    new_token = format!("{}{}", &token[..lead], to);
                    replaced = true;
                }
            }
            // 2. Dashes inside the token: word--word, word --word, " -word".
            if opts.dashes && !replaced {
                let before = &text[..token_start];
                let prev_word = before
                    .trim_end_matches(' ')
                    .chars()
                    .next_back()
                    .is_some_and(is_word_char);
                if let Some(i) = new_token.find("--") {
                    let (a, b) = (&new_token[..i], &new_token[i + 2..]);
                    let a_word = a.chars().next_back().is_some_and(is_word_char);
                    let b_word = b.chars().next().is_some_and(is_word_char);
                    if a_word && b_word {
                        new_token = format!("{a}\u{2014}{b}");
                    } else if a.is_empty() && b_word && before.ends_with(' ') && prev_word {
                        new_token = format!("\u{2013}{b}");
                    }
                } else if let Some(b) = new_token.strip_prefix('-')
                    && b.chars().next().is_some_and(is_word_char)
                    && before.ends_with(char::is_whitespace)
                    && !before.trim().is_empty()
                {
                    new_token = format!("\u{2013}{b}");
                }
            }
            // 3. Capitalisation of the (possibly replaced) word.
            let lead = new_token.len() - new_token.trim_start_matches(is_opener).len();
            let word_end = new_token[lead..]
                .char_indices()
                .find(|&(_, c)| !c.is_alphanumeric() && c != '\'' && c != '\u{2019}')
                .map_or(new_token.len(), |(i, _)| lead + i);
            let word = new_token[lead..word_end].to_owned();
            // A delimiter that completed a symbol entry did not end a word.
            if !word.is_empty() && !quote_consumed {
                let capped = capitalize(text, token_start + lead, &word, w, opts);
                if capped != word {
                    new_token =
                        format!("{}{}{}", &new_token[..lead], capped, &new_token[word_end..]);
                }
            }
            if new_token != text[token_start..end] {
                fixes.push(Fix {
                    range: token_start..end,
                    kind: FixKind::Text(new_token.clone()),
                });
            }
            // 4. Ordinals: 1st, 22nd ... get a superscript suffix.
            if opts.ordinals_superscript && new_token == token {
                let digits = token.chars().take_while(char::is_ascii_digit).count();
                let suffix = &token[digits..];
                if digits > 0
                    && digits <= 9
                    && suffix.len() == 2
                    && token[..digits]
                        .parse::<u64>()
                        .is_ok_and(|n| suffix.eq_ignore_ascii_case(ordinal_suffix(n)))
                {
                    fixes.push(Fix {
                        range: token_start + digits..dstart,
                        kind: FixKind::Superscript,
                    });
                }
            }
        }
        // 5. Dashes between this word and the previous one: "a - b", "a -- b", "a-- b".
        let word_follows = token.chars().next().is_some_and(is_word_char);
        if opts.dashes && word_follows && !linked {
            let before = &text[..token_start];
            let word_before = |s: &str| s.chars().next_back().is_some_and(is_word_char);
            if before.ends_with(" -- ") && word_before(&before[..before.len() - 4]) {
                fixes.push(Fix {
                    range: token_start - 3..token_start - 1,
                    kind: FixKind::Text("\u{2014}".into()),
                });
            } else if before.ends_with("-- ") && word_before(&before[..before.len() - 3]) {
                fixes.push(Fix {
                    range: token_start - 3..token_start,
                    kind: FixKind::Text("\u{2014}".into()),
                });
            } else if before.ends_with(" - ") && word_before(&before[..before.len() - 3]) {
                fixes.push(Fix {
                    range: token_start - 2..token_start - 1,
                    kind: FixKind::Text("\u{2013}".into()),
                });
            }
        }
    }
    // 6. Smart quotes on the quote keystroke itself.
    if opts.smart_quotes && matches!(delim, '"' | '\'') && !quote_consumed && dend > dstart {
        let prev = text[..dstart].chars().next_back();
        let q = smart_quote(prev, delim);
        fixes.push(Fix {
            range: dstart..dend,
            kind: FixKind::Text(q.to_string()),
        });
    }
    fixes
}

impl Editor {
    /// Run AutoFormat/AutoCorrect after a delimiter was typed (caret right after it;
    /// for Enter, `delim == '\n'` and nothing was inserted yet).
    pub(crate) fn after_delimiter(&mut self, delim: char) {
        if !self.sel.is_caret() {
            return;
        }
        let pos = self.sel.focus.clone();
        let Some(p) = self.para_at(&pos) else {
            return;
        };
        let text = p.text.clone();
        let caret = floor_char(&text, pos.offset as usize);
        let dlen = if delim == '\n' { 0 } else { delim.len_utf8() };
        if dlen > 0 && !text[..caret].ends_with(delim) {
            return;
        }
        let dstart = caret - dlen;
        let links: Vec<Range<usize>> = p
            .spans_with_ranges()
            .filter(|(_, s)| s.link.is_some())
            .map(|(r, _)| r.start as usize..r.end as usize)
            .collect();
        if matches!(delim, ' ' | '\t') && self.try_list_trigger(&pos, dstart) {
            return;
        }
        let first_in_cell = pos.path.table_path().is_some() && pos.path.last() == 0;
        let w = Where {
            first_in_cell,
            links,
        };
        let fixes = corrections(&text, dstart, caret, delim, &w, &self.autocorrect);
        if fixes.is_empty() {
            return;
        }
        self.apply_fixes(&pos, fixes);
    }

    /// Apply corrections in one "AutoCorrect" record; the caret stays after the
    /// delimiter.
    fn apply_fixes(&mut self, pos: &DocPos, mut fixes: Vec<Fix>) {
        fixes.sort_by_key(|f| std::cmp::Reverse(f.range.start));
        let story = pos.story;
        let path = pos.path.clone();
        self.command("AutoCorrect", |ed| {
            let mut caret = pos.offset as i64;
            let needs_link = fixes.iter().any(|f| matches!(f.kind, FixKind::Link(_)));
            let style = if needs_link {
                ed.doc.ensure_builtin_style("Hyperlink")
            } else {
                String::new()
            };
            for fix in &fixes {
                let (s, e) = (fix.range.start as u32, fix.range.end as u32);
                match &fix.kind {
                    FixKind::Text(t) => {
                        // Only the characters that change are replaced, so the others
                        // keep their own formatting and markers ("hello" -> "Hello"
                        // touches only the "h").
                        let old = ed
                            .doc
                            .paragraph(story, &path)
                            .and_then(|p| p.text.get(s as usize..e as usize))
                            .unwrap_or("")
                            .to_owned();
                        let (s2, e2, t2) = changed_part(&old, t);
                        let (s2, e2) = (s + s2 as u32, s + e2 as u32);
                        let attrs = ed
                            .doc
                            .paragraph(story, &path)
                            .and_then(|p| {
                                let at = if s2 < e2 {
                                    s2
                                } else {
                                    s2.saturating_sub(1).max(s)
                                };
                                p.span_index_at(at).and_then(|i| p.spans.get(i))
                            })
                            .map(SpanAttrs::of)
                            .unwrap_or_else(|| SpanAttrs::plain(Arc::new(RunProps::default())));
                        if let Some(p) = ed.para_mut(story, &path) {
                            ops::replace_text(p, s2, e2, t2, &attrs);
                        }
                        caret += t.len() as i64 - (e - s) as i64;
                    }
                    FixKind::Link(url) => {
                        let link = Arc::new(Hyperlink {
                            url: Some(url.clone()),
                            history: true,
                            ..Hyperlink::default()
                        });
                        ed.set_link(story, &path, s, e, Some(link), &style);
                    }
                    FixKind::Superscript => {
                        if let Some(p) = ed.para_mut(story, &path) {
                            ops::map_spans(p, s, e, |sp| {
                                let mut props = (*sp.props).clone();
                                props.vert_align = Some(VertAlign::Superscript);
                                sp.props = Arc::new(props);
                            });
                        }
                    }
                }
            }
            ed.sel = Selection::caret(DocPos::new(story, path.clone(), caret.max(0) as u32));
        });
    }

    /// AutoFormat a list when the paragraph text before a typed Space/Tab is a trigger.
    fn try_list_trigger(&mut self, pos: &DocPos, dstart: usize) -> bool {
        let opts = self.autocorrect.clone();
        if !opts.auto_bullets && !opts.auto_numbering {
            return false;
        }
        let story = pos.story;
        let Some(p) = self.para_at(pos) else {
            return false;
        };
        // Triggers are at most "(123)" / "viii." long.
        let cut = floor_char(&p.text, dstart);
        if cut > 6 || self.list_numbering(story, &pos.path).is_some() {
            return false;
        }
        let before = p.text[..cut].to_owned();
        let header_row = pos
            .path
            .table_path()
            .zip(pos.path.cell())
            .is_some_and(|(tp, (r, _))| {
                crate::tree::table_at(self.story_of(story), &tp)
                    .and_then(|t| t.rows.get(r))
                    .is_some_and(|row| row.props.header == Some(true))
            });
        if header_row {
            return false;
        }
        let after_letters = {
            let st = self.story_of(story);
            let mut cur = pos.path.clone();
            let mut found = false;
            while let Some(prev) = st.prev_paragraph(&cur) {
                if let Some(n) = self.list_numbering(story, &prev) {
                    found = self.doc.numbering.level(n.num_id, 0).is_some_and(|l| {
                        matches!(l.num_fmt, NumFmt::LowerLetter | NumFmt::UpperLetter)
                    });
                    break;
                }
                cur = prev;
            }
            found
        };
        let Some(trigger) = list_trigger(&before, after_letters) else {
            return false;
        };
        let allowed = match trigger {
            ListTrigger::Bullet { .. } => opts.auto_bullets,
            ListTrigger::Number { .. } => opts.auto_numbering,
        };
        if !allowed {
            return false;
        }
        let caret = pos.offset;
        let path = pos.path.clone();
        self.command("AutoFormat", |ed| {
            if let Some(p) = ed.para_mut(story, &path) {
                ops::delete_text(p, 0, caret);
            }
            ed.apply_autoformat_list(story, &path, &trigger);
            ed.sel = Selection::caret(DocPos::new(story, path.clone(), 0));
        });
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fix(text: &str, delim: char) -> Vec<Fix> {
        fix_with(text, delim, &AutoCorrectOptions::default())
    }

    fn fix_with(text: &str, delim: char, opts: &AutoCorrectOptions) -> Vec<Fix> {
        let dlen = if delim == '\n' { 0 } else { delim.len_utf8() };
        corrections(
            text,
            text.len() - dlen,
            text.len(),
            delim,
            &Where::default(),
            opts,
        )
    }

    /// Apply fixes to a string (right to left) for easy assertions.
    fn apply(text: &str, delim: char) -> String {
        let mut fixes = fix(text, delim);
        fixes.sort_by_key(|f| std::cmp::Reverse(f.range.start));
        let mut s = text.to_owned();
        for f in fixes {
            if let FixKind::Text(t) = f.kind {
                s.replace_range(f.range, &t);
            }
        }
        s
    }

    #[test]
    fn quotes() {
        assert_eq!(smart_quote(None, '"'), '\u{201C}');
        assert_eq!(smart_quote(Some('o'), '"'), '\u{201D}');
        assert_eq!(smart_quote(Some(' '), '\''), '\u{2018}');
        assert_eq!(smart_quote(Some('n'), '\''), '\u{2019}');
        assert_eq!(smart_quote(Some('\u{2014}'), '"'), '\u{201C}');
        assert_eq!(smart_quote(Some('('), '\''), '\u{2018}');
        assert_eq!(smart_quote(Some('\u{2018}'), '"'), '\u{201C}');
        assert_eq!(apply("x \"", '"'), "x \u{201C}");
        assert_eq!(apply("say don'", '\''), "say don\u{2019}");
    }

    #[test]
    fn dashes_follow_barnhill() {
        assert_eq!(apply("x word--word ", ' '), "x word\u{2014}word ");
        assert_eq!(apply("x word -- word ", ' '), "x word \u{2014} word ");
        assert_eq!(apply("x word-- word ", ' '), "x word\u{2014}word ");
        assert_eq!(apply("x word --word ", ' '), "x word \u{2013}word ");
        assert_eq!(apply("x a - b ", ' '), "x a \u{2013} b ");
        assert_eq!(apply("x -word ", ' '), "x \u{2013}word ");
        assert_eq!(apply("x word-word ", ' '), "x word-word ");
    }

    #[test]
    fn replacements_and_case() {
        assert_eq!(apply("see teh ", ' '), "see the ");
        assert_eq!(apply("see Teh ", ' '), "see The ");
        assert_eq!(apply("see TEH ", ' '), "see THE ");
        assert_eq!(apply("x (c)", ')'), "x \u{A9}");
        assert_eq!(apply("x(tm)", ')'), "x\u{2122}");
        assert_eq!(apply("x ...", '.'), "x \u{2026}");
        assert_eq!(apply("x --> ", ' '), "x \u{2192} ");
        assert_eq!(apply("x :) ", ' '), "x \u{263A} ");
        assert_eq!(apply("x 1/2 ", ' '), "x \u{BD} ");
        assert_eq!(apply("and i ", ' '), "and I ");
        let mut o = AutoCorrectOptions::default();
        o.replacements.push(("brb".into(), "be right back".into()));
        let mut f = fix_with("ok brb ", ' ', &o);
        assert!(matches!(f.pop().map(|x| x.kind), Some(FixKind::Text(t)) if t == "be right back"));
        assert!(fix_with("see teh ", ' ', &AutoCorrectOptions::none()).is_empty());
    }

    #[test]
    fn capitalisation_rules() {
        assert_eq!(apply("hello ", ' '), "Hello ");
        assert_eq!(apply("Done. next ", ' '), "Done. Next ");
        assert_eq!(apply("See e.g. this ", ' '), "See e.g. this ");
        assert_eq!(apply("x tHE ", ' '), "x The ");
        assert_eq!(apply("x iOS ", ' '), "x iOS ");
        assert_eq!(apply("x THis ", ' '), "x This ");
        assert_eq!(apply("x IDs ", ' '), "x IDs ");
        assert_eq!(apply("on monday ", ' '), "on Monday ");
        assert_eq!(apply("\"hello ", ' '), "\"Hello ");
        // List labels at the paragraph start are left for AutoFormat.
        assert_eq!(apply("a.", '.'), "a.");
        assert_eq!(apply("i)", ')'), "i)");
    }

    #[test]
    fn urls() {
        assert_eq!(
            url_of("www.example.com"),
            Some((0, 15, "http://www.example.com".into()))
        );
        assert_eq!(
            url_of("www.example.com."),
            Some((0, 15, "http://www.example.com".into()))
        );
        assert_eq!(
            url_of("(https://a.b/c)"),
            Some((1, 13, "https://a.b/c".into()))
        );
        assert_eq!(
            url_of("me@example.org"),
            Some((0, 14, "mailto:me@example.org".into()))
        );
        assert_eq!(
            url_of("\\\\server\\share"),
            Some((0, 14, "\\\\server\\share".into()))
        );
        assert_eq!(url_of("www.example"), None);
        assert_eq!(url_of("a@b"), None);
        assert_eq!(url_of("http://"), None);
        let f = fix("www.example.com ", ' ');
        assert_eq!(
            f,
            vec![Fix {
                range: 0..15,
                kind: FixKind::Link("http://www.example.com".into())
            }]
        );
        // Already a link: nothing.
        let w = Where {
            links: std::iter::once(0..15).collect(),
            ..Where::default()
        };
        assert!(
            corrections(
                "www.example.com. ",
                16,
                17,
                ' ',
                &w,
                &AutoCorrectOptions::default()
            )
            .is_empty()
        );
    }

    #[test]
    fn ordinals() {
        let f = fix("the 21st ", ' ');
        assert_eq!(
            f,
            vec![Fix {
                range: 6..8,
                kind: FixKind::Superscript
            }]
        );
        assert!(fix("the 21th ", ' ').is_empty());
        assert_eq!(fix("the 11th ", ' ').len(), 1);
    }

    #[test]
    fn list_triggers() {
        assert!(
            matches!(list_trigger("*", false), Some(ListTrigger::Bullet { font: Some(f), .. }) if f == "Symbol")
        );
        assert!(matches!(
            list_trigger("-", false),
            Some(ListTrigger::Bullet { font: None, .. })
        ));
        let n = |s: &str| match list_trigger(s, false) {
            Some(ListTrigger::Number { fmt, text, start }) => Some((fmt, text, start)),
            _ => None,
        };
        assert_eq!(n("1."), Some((NumFmt::Decimal, "%1.".into(), 1)));
        assert_eq!(n("3)"), Some((NumFmt::Decimal, "%1)".into(), 3)));
        assert_eq!(n("a."), Some((NumFmt::LowerLetter, "%1.".into(), 1)));
        assert_eq!(n("C."), Some((NumFmt::UpperLetter, "%1.".into(), 3)));
        assert_eq!(n("i."), Some((NumFmt::LowerRoman, "%1.".into(), 1)));
        assert_eq!(n("iv)"), Some((NumFmt::LowerRoman, "%1)".into(), 4)));
        assert_eq!(n("IX."), Some((NumFmt::UpperRoman, "%1.".into(), 9)));
        assert_eq!(n("(2)"), Some((NumFmt::Decimal, "(%1)".into(), 2)));
        assert_eq!(n("(b)"), Some((NumFmt::LowerLetter, "(%1)".into(), 2)));
        assert_eq!(n("1234."), None);
        assert_eq!(n("ab."), None);
        assert_eq!(n("x"), None);
        assert!(matches!(
            list_trigger("i.", true),
            Some(ListTrigger::Number {
                fmt: NumFmt::LowerLetter,
                start: 9,
                ..
            })
        ));
        assert_eq!(roman_value("mcmxc"), Some(1990));
    }
}
