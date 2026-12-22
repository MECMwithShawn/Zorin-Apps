//! Number formatting for list labels and page-number fields (ST_NumberFormat).
//!
//! Word's list and `PAGE` field formats share one table of number formats. The common
//! Western formats are implemented exactly; everything else falls back to decimal, as
//! research/docx-format.md §4.2 recommends.

use crate::numbering::NumFmt;

/// Largest value rendered in roman or letter form. Word's list counters stop at 32767;
/// beyond that (or for 0) the decimal form is used so malformed input can never produce
/// an enormous string.
const MAX_ALPHA_VALUE: u32 = 32_767;

/// Format `n` in a list / page-number format.
///
/// * `Decimal` `1`, `DecimalZero` `01`, `UpperRoman` `IV`, `LowerRoman` `iv`.
/// * `UpperLetter` / `LowerLetter`: `A`..`Z`, then `AA`..`ZZ`, `AAA`... (repeated
///   letters, not base 26), as Word does.
/// * `Ordinal` `1st`, `CardinalText` `One`, `OrdinalText` `First` (English; the first
///   letter is capitalised the way Word shows these list formats).
/// * `Bullet` and `None` produce an empty string (their text comes from `w:lvlText`).
/// * `Other` handles a few more ST_NumberFormat values (`hex`, `chicago`,
///   `numberInDash`, `decimalEnclosedCircle`, `decimalEnclosedParen`,
///   `decimalEnclosedFullstop`, `decimalFullWidth`, `decimalHalfWidth`,
///   `upperLetter`-like aliases) and falls back to decimal for the rest.
///
/// Roman and letter forms fall back to decimal for 0 and for values above 32767.
pub fn format_number(n: u32, fmt: &NumFmt) -> String {
    match fmt {
        NumFmt::Decimal => n.to_string(),
        NumFmt::DecimalZero => {
            if n < 10 {
                format!("0{n}")
            } else {
                n.to_string()
            }
        }
        NumFmt::UpperRoman => roman(n).unwrap_or_else(|| n.to_string()),
        NumFmt::LowerRoman => roman(n)
            .map(|s| s.to_ascii_lowercase())
            .unwrap_or_else(|| n.to_string()),
        NumFmt::UpperLetter => letters(n, b'A').unwrap_or_else(|| n.to_string()),
        NumFmt::LowerLetter => letters(n, b'a').unwrap_or_else(|| n.to_string()),
        NumFmt::Ordinal => format!("{n}{}", ordinal_suffix(n)),
        NumFmt::CardinalText => capitalize_first(&number_to_words(n, false)),
        NumFmt::OrdinalText => capitalize_first(&number_to_words(n, true)),
        NumFmt::Bullet | NumFmt::None => String::new(),
        NumFmt::Other(name) => match NumFmt::from_ooxml(name) {
            // A known format spelled as `Other("lowerRoman")` by a caller.
            NumFmt::Other(_) => format_other(n, name),
            known => format_number(n, &known),
        },
    }
}

/// Format a page number for a section's `w:pgNumType w:fmt` (ST_NumberFormat text such
/// as `"lowerRoman"`); `None` means decimal.
pub fn format_page_number(n: u32, fmt: Option<&str>) -> String {
    match fmt {
        None => n.to_string(),
        Some(s) => format_number(n, &NumFmt::from_ooxml(s)),
    }
}

/// Result text of a numeric field such as `PAGE`, `NUMPAGES` or `SECTIONPAGES`.
///
/// `instr` is the verbatim field code (`" PAGE   \* roman \* MERGEFORMAT "`). Its
/// `\*` general-format switches are honoured the way Word does:
///
/// * numeric formats: `Arabic` (1), `ArabicDash` (- 1 -), `alphabetic` / `ALPHABETIC`
///   (a / A), `roman` / `ROMAN` (i / I; the case of the switch's first letter picks the
///   case of the result), `Ordinal` (1st), `CardText` (one), `OrdText` (first),
///   `Hex` (1CA), `DollarText` (one and 00/100);
/// * case formats applied afterwards: `Upper`, `Lower`, `Caps` (Each Word),
///   `FirstCap` (First word);
/// * `MERGEFORMAT`, `CHARFORMAT` and unknown switches are ignored.
///
/// Without a numeric `\*` switch the section's `w:pgNumType w:fmt` (`page_fmt`, used
/// for `PAGE`; pass `None` for `NUMPAGES`) applies, as in [`format_page_number`].
pub fn format_field_number(n: u32, instr: &str, page_fmt: Option<&str>) -> String {
    let mut numeric: Option<String> = None;
    let mut case: Option<CaseSwitch> = None;
    let mut rest = instr;
    while let Some(i) = rest.find("\\*") {
        rest = &rest[i + 2..];
        let arg = rest
            .split_whitespace()
            .next()
            .unwrap_or("")
            .trim_matches('"');
        if let Some(text) = numeric_switch(n, arg) {
            numeric = Some(text);
        } else if let Some(c) = CaseSwitch::parse(arg) {
            case = Some(c);
        }
    }
    let text = numeric.unwrap_or_else(|| format_page_number(n, page_fmt));
    match case {
        Some(c) => c.apply(&text),
        None => text,
    }
}

/// A `\*` numeric-format switch argument, or `None` when `arg` is not one.
fn numeric_switch(n: u32, arg: &str) -> Option<String> {
    let upper_first = arg.chars().next().is_some_and(char::is_uppercase);
    let fmt = match arg.to_ascii_lowercase().as_str() {
        "arabic" => NumFmt::Decimal,
        "arabicdash" => return Some(format!("- {n} -")),
        "alphabetic" if upper_first => NumFmt::UpperLetter,
        "alphabetic" => NumFmt::LowerLetter,
        "roman" if upper_first => NumFmt::UpperRoman,
        "roman" => NumFmt::LowerRoman,
        "ordinal" => NumFmt::Ordinal,
        "cardtext" => return Some(number_to_words(n, false)),
        "ordtext" => return Some(number_to_words(n, true)),
        "hex" => return Some(format!("{n:X}")),
        "dollartext" => return Some(format!("{} and 00/100", number_to_words(n, false))),
        _ => return None,
    };
    Some(format_number(n, &fmt))
}

/// `\* Upper`, `\* Lower`, `\* Caps`, `\* FirstCap`.
#[derive(Clone, Copy)]
enum CaseSwitch {
    Upper,
    Lower,
    Caps,
    FirstCap,
}

impl CaseSwitch {
    fn parse(arg: &str) -> Option<Self> {
        Some(match arg.to_ascii_lowercase().as_str() {
            "upper" => Self::Upper,
            "lower" => Self::Lower,
            "caps" => Self::Caps,
            "firstcap" => Self::FirstCap,
            _ => return None,
        })
    }

    fn apply(self, text: &str) -> String {
        match self {
            Self::Upper => text.to_uppercase(),
            Self::Lower => text.to_lowercase(),
            Self::FirstCap => capitalize_first(text),
            Self::Caps => {
                let mut out = String::with_capacity(text.len());
                let mut at_word_start = true;
                for c in text.chars() {
                    if at_word_start && c.is_alphabetic() {
                        out.extend(c.to_uppercase());
                    } else {
                        out.push(c);
                    }
                    at_word_start = !c.is_alphanumeric();
                }
                out
            }
        }
    }
}

/// English words for `n`, lower case, US style without "and":
/// `123` -> `"one hundred twenty-three"`; with `ordinal`, `"one hundred twenty-third"`.
///
/// This is the form the `\* CardText` / `\* OrdText` field switches produce.
pub fn number_to_words(n: u32, ordinal: bool) -> String {
    let cardinal = cardinal_words(n);
    if !ordinal {
        return cardinal;
    }
    // Only the last word changes: "twenty-one" -> "twenty-first".
    let split = cardinal.rfind([' ', '-']).map(|i| i + 1).unwrap_or(0);
    let (head, last) = cardinal.split_at(split);
    format!("{head}{}", ordinal_word(last))
}

/// Upper-case roman numeral for 1..=32767 (thousands repeat `M`).
fn roman(n: u32) -> Option<String> {
    if n == 0 || n > MAX_ALPHA_VALUE {
        return None;
    }
    const TABLE: [(u32, &str); 13] = [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    let mut rest = n;
    let mut out = String::new();
    for (value, digits) in TABLE {
        while rest >= value {
            out.push_str(digits);
            rest -= value;
        }
    }
    Some(out)
}

/// Word's alphabetic numbering: 1 = a, 26 = z, 27 = aa, 52 = zz, 53 = aaa.
fn letters(n: u32, base: u8) -> Option<String> {
    if n == 0 || n > MAX_ALPHA_VALUE {
        return None;
    }
    let letter = (base + ((n - 1) % 26) as u8) as char;
    let repeat = ((n - 1) / 26 + 1) as usize;
    Some(std::iter::repeat_n(letter, repeat).collect())
}

/// English ordinal suffix: 1st, 2nd, 3rd, 4th, 11th, 12th, 13th, 21st, 111th.
fn ordinal_suffix(n: u32) -> &'static str {
    if (11..=13).contains(&(n % 100)) {
        return "th";
    }
    match n % 10 {
        1 => "st",
        2 => "nd",
        3 => "rd",
        _ => "th",
    }
}

const ONES: [&str; 20] = [
    "zero",
    "one",
    "two",
    "three",
    "four",
    "five",
    "six",
    "seven",
    "eight",
    "nine",
    "ten",
    "eleven",
    "twelve",
    "thirteen",
    "fourteen",
    "fifteen",
    "sixteen",
    "seventeen",
    "eighteen",
    "nineteen",
];

const TENS: [&str; 10] = [
    "", "", "twenty", "thirty", "forty", "fifty", "sixty", "seventy", "eighty", "ninety",
];

/// Words for 0..=999 (no leading/trailing spaces).
fn below_thousand(n: u32, out: &mut Vec<String>) {
    let hundreds = n / 100;
    let rest = n % 100;
    if hundreds > 0 {
        out.push(ONES[hundreds as usize].to_owned());
        out.push("hundred".to_owned());
    }
    if rest == 0 {
        return;
    }
    if rest < 20 {
        out.push(ONES[rest as usize].to_owned());
    } else {
        let tens = TENS[(rest / 10) as usize];
        match rest % 10 {
            0 => out.push(tens.to_owned()),
            ones => out.push(format!("{tens}-{}", ONES[ones as usize])),
        }
    }
}

fn cardinal_words(n: u32) -> String {
    if n == 0 {
        return ONES[0].to_owned();
    }
    const SCALES: [(u32, &str); 3] = [
        (1_000_000_000, "billion"),
        (1_000_000, "million"),
        (1_000, "thousand"),
    ];
    let mut words: Vec<String> = Vec::new();
    let mut rest = n;
    for (scale, name) in SCALES {
        let chunk = rest / scale;
        if chunk > 0 {
            below_thousand(chunk, &mut words);
            words.push(name.to_owned());
            rest %= scale;
        }
    }
    below_thousand(rest, &mut words);
    words.join(" ")
}

fn ordinal_word(word: &str) -> String {
    match word {
        "one" => "first".to_owned(),
        "two" => "second".to_owned(),
        "three" => "third".to_owned(),
        "five" => "fifth".to_owned(),
        "eight" => "eighth".to_owned(),
        "nine" => "ninth".to_owned(),
        "twelve" => "twelfth".to_owned(),
        w if w.ends_with('y') => format!("{}ieth", &w[..w.len() - 1]),
        w => format!("{w}th"),
    }
}

fn capitalize_first(s: &str) -> String {
    let mut chars = s.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

/// Additional ST_NumberFormat values; unknown ones render as decimal.
fn format_other(n: u32, name: &str) -> String {
    match name {
        // Aliases the reader may keep verbatim.
        "arabic" | "decimalHalfWidth" => n.to_string(),
        "hex" => format!("{n:X}"),
        "numberInDash" => format!("- {n} -"),
        "decimalEnclosedParen" => format!("({n})"),
        "decimalEnclosedFullstop" => format!("{n}."),
        "decimalEnclosedCircle" | "decimalEnclosedCircleChinese" => match n {
            // U+2460 CIRCLED DIGIT ONE .. U+2473 CIRCLED NUMBER TWENTY
            1..=20 => char::from_u32(0x2460 + n - 1)
                .map(String::from)
                .unwrap_or_else(|| n.to_string()),
            _ => n.to_string(),
        },
        "decimalFullWidth" | "decimalFullWidth2" => n
            .to_string()
            .chars()
            .map(|c| char::from_u32(c as u32 - '0' as u32 + 0xFF10).unwrap_or(c))
            .collect(),
        "chicago" => chicago(n),
        _ => n.to_string(),
    }
}

/// Chicago Manual of Style footnote marks: *, †, ‡, §, then doubled, tripled...
fn chicago(n: u32) -> String {
    if n == 0 || n > MAX_ALPHA_VALUE {
        return n.to_string();
    }
    const MARKS: [char; 4] = ['*', '\u{2020}', '\u{2021}', '\u{00A7}'];
    let mark = MARKS[((n - 1) % 4) as usize];
    let repeat = ((n - 1) / 4 + 1) as usize;
    std::iter::repeat_n(mark, repeat).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimal_and_zero() {
        assert_eq!(format_number(0, &NumFmt::Decimal), "0");
        assert_eq!(format_number(7, &NumFmt::DecimalZero), "07");
        assert_eq!(format_number(10, &NumFmt::DecimalZero), "10");
    }

    #[test]
    fn roman_edges() {
        assert_eq!(format_number(4, &NumFmt::UpperRoman), "IV");
        assert_eq!(format_number(1994, &NumFmt::UpperRoman), "MCMXCIV");
        assert_eq!(format_number(4000, &NumFmt::UpperRoman), "MMMM");
        assert_eq!(format_number(0, &NumFmt::LowerRoman), "0");
        assert_eq!(format_number(40_000, &NumFmt::LowerRoman), "40000");
    }

    #[test]
    fn letters_repeat() {
        assert_eq!(format_number(1, &NumFmt::LowerLetter), "a");
        assert_eq!(format_number(26, &NumFmt::LowerLetter), "z");
        assert_eq!(format_number(27, &NumFmt::LowerLetter), "aa");
        assert_eq!(format_number(53, &NumFmt::UpperLetter), "AAA");
        assert_eq!(
            format_number(u32::MAX, &NumFmt::UpperLetter),
            u32::MAX.to_string()
        );
    }

    #[test]
    fn words() {
        assert_eq!(number_to_words(0, false), "zero");
        assert_eq!(number_to_words(21, false), "twenty-one");
        assert_eq!(number_to_words(100, true), "one hundredth");
        assert_eq!(number_to_words(1_000_001, false), "one million one");
        assert_eq!(
            number_to_words(u32::MAX, false).split(' ').next(),
            Some("four")
        );
    }

    #[test]
    fn others() {
        assert_eq!(format_number(255, &NumFmt::Other("hex".into())), "FF");
        assert_eq!(
            format_number(3, &NumFmt::Other("decimalEnclosedCircle".into())),
            "\u{2462}"
        );
        assert_eq!(
            format_number(21, &NumFmt::Other("decimalEnclosedCircle".into())),
            "21"
        );
        assert_eq!(
            format_number(12, &NumFmt::Other("decimalFullWidth".into())),
            "\u{FF11}\u{FF12}"
        );
        assert_eq!(format_number(5, &NumFmt::Other("chicago".into())), "**");
        assert_eq!(format_number(9, &NumFmt::Other("ganada".into())), "9");
    }
}
