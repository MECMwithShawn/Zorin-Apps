//! Number formats, Excel date serials and what typed text means (number, date, text…).
use crate::model::{ErrKind, Value};

// ---------------------------------------------------------------- dates

/// Days since 1970-01-01 for a proleptic Gregorian date (H. Hinnant's algorithm).
pub fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn epoch() -> i64 {
    days_from_civil(1899, 12, 30)
}

pub fn days_in_month(y: i64, m: u32) -> u32 {
    let (ny, nm) = if m == 12 { (y + 1, 1) } else { (y, m + 1) };
    (days_from_civil(ny, nm, 1) - days_from_civil(y, m, 1)) as u32
}

/// Excel's 1900 date serial, which keeps Lotus 1-2-3's imaginary 29 February 1900.
/// Months and days may overflow, as in DATE(2026, 14, 40).
pub fn serial_from_ymd(y: i64, m: i64, d: i64) -> Option<f64> {
    let y = if (0..1900).contains(&y) { y + 1900 } else { y };
    let y = y + (m - 1).div_euclid(12);
    let m = (m - 1).rem_euclid(12) + 1;
    if !(1900..=9999).contains(&y) {
        return None;
    }
    let days = days_from_civil(y, m as u32, 1) + d - 1;
    let s = days - epoch();
    let s = if s <= 60 { s - 1 } else { s };
    (0..=2_958_465).contains(&s).then_some(s as f64)
}

pub fn ymd_from_serial(serial: f64) -> (i64, u32, u32) {
    let d = serial.floor() as i64;
    match d {
        60 => (1900, 2, 29),
        d if d < 60 => civil_from_days(epoch() + d + 1),
        d => civil_from_days(epoch() + d),
    }
}

/// 0 = Sunday … 6 = Saturday, matching Excel's serials (serial 1 is a Sunday).
pub fn weekday(serial: f64) -> u32 {
    ((serial.floor() as i64 + 6).rem_euclid(7)) as u32
}

pub fn today_serial() -> f64 {
    use chrono::Datelike;
    let now = chrono::Local::now();
    serial_from_ymd(now.year() as i64, now.month() as i64, now.day() as i64).unwrap_or(0.0)
}

pub fn now_serial() -> f64 {
    use chrono::Timelike;
    let now = chrono::Local::now();
    today_serial() + now.num_seconds_from_midnight() as f64 / 86_400.0
}

const MONTHS: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November",
    "December",
];
const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

pub fn month_names() -> &'static [&'static str; 12] {
    &MONTHS
}
pub fn day_names() -> &'static [&'static str; 7] {
    &DAYS
}

// ---------------------------------------------------------------- general numbers

fn trim_decimal(mut s: String) -> String {
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    if s == "-0" {
        s = "0".into();
    }
    s
}

fn scientific(n: f64, decimals: usize) -> String {
    let s = format!("{:.*E}", decimals, n);
    let (mantissa, exp) = s.split_once('E').unwrap_or((&s, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    format!("{}E{}{:02}", trim_decimal(mantissa.to_string()), if exp < 0 { '-' } else { '+' }, exp.abs())
}

fn significant(n: f64, digits: i32, big: f64, small: f64) -> String {
    if n == 0.0 || !n.is_finite() {
        return "0".into();
    }
    let a = n.abs();
    if a >= big || a < small {
        return scientific(n, 5);
    }
    let int_digits = a.log10().floor() as i32 + 1;
    let decimals = (digits - int_digits).clamp(0, 15 + digits) as usize;
    trim_decimal(format!("{:.*}", decimals, n))
}

/// The General format as a cell shows it (up to 10 significant digits).
pub fn general(n: f64) -> String {
    significant(n, 10, 1e11, 1e-9)
}

/// A number turned into text by a formula (=A1&"") keeps 15 significant digits.
pub fn num_text(n: f64) -> String {
    significant(n, 15, 1e15, 1e-15)
}

// ---------------------------------------------------------------- formats

pub const BUILTIN: &[(u32, &str)] = &[
    (0, "General"),
    (1, "0"),
    (2, "0.00"),
    (3, "#,##0"),
    (4, "#,##0.00"),
    (5, "\"$\"#,##0_);(\"$\"#,##0)"),
    (6, "\"$\"#,##0_);[Red](\"$\"#,##0)"),
    (7, "\"$\"#,##0.00_);(\"$\"#,##0.00)"),
    (8, "\"$\"#,##0.00_);[Red](\"$\"#,##0.00)"),
    (9, "0%"),
    (10, "0.00%"),
    (11, "0.00E+00"),
    (12, "# ?/?"),
    (13, "# ??/??"),
    (14, "m/d/yyyy"),
    (15, "d-mmm-yy"),
    (16, "d-mmm"),
    (17, "mmm-yy"),
    (18, "h:mm AM/PM"),
    (19, "h:mm:ss AM/PM"),
    (20, "h:mm"),
    (21, "h:mm:ss"),
    (22, "m/d/yyyy h:mm"),
    (37, "#,##0 ;(#,##0)"),
    (38, "#,##0 ;[Red](#,##0)"),
    (39, "#,##0.00;(#,##0.00)"),
    (40, "#,##0.00;[Red](#,##0.00)"),
    (41, "_(* #,##0_);_(* \\(#,##0\\);_(* \"-\"_);_(@_)"),
    (42, "_(\"$\"* #,##0_);_(\"$\"* \\(#,##0\\);_(\"$\"* \"-\"_);_(@_)"),
    (43, "_(* #,##0.00_);_(* \\(#,##0.00\\);_(* \"-\"??_);_(@_)"),
    (44, "_(\"$\"* #,##0.00_);_(\"$\"* \\(#,##0.00\\);_(\"$\"* \"-\"??_);_(@_)"),
    (45, "mm:ss"),
    (46, "[h]:mm:ss"),
    (47, "mm:ss.0"),
    (48, "##0.0E+0"),
    (49, "@"),
];

pub fn builtin_format(id: u32) -> Option<&'static str> {
    BUILTIN.iter().find(|(i, _)| *i == id).map(|(_, f)| *f)
}

pub fn builtin_id(fmt: &str) -> Option<u32> {
    if fmt.is_empty() {
        return Some(0);
    }
    BUILTIN.iter().find(|(_, f)| *f == fmt).map(|(i, _)| *i)
}

/// Splits on `;` outside quotes and escapes.
fn sections(fmt: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut start, mut quoted, mut escaped) = (0, false, false);
    for (i, ch) in fmt.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if !quoted => escaped = true,
            '"' => quoted = !quoted,
            ';' if !quoted => {
                out.push(&fmt[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&fmt[start..]);
    out
}

/// Drops [Red], [Color7], [>=100] and locale tags, keeping a [$€-407] currency symbol and
/// elapsed-time tokens such as [h].
fn strip_brackets(sec: &str) -> String {
    let mut out = String::new();
    let mut rest = sec;
    while let Some(i) = rest.find('[') {
        // Brackets inside quotes are literal; only handle the simple, common case.
        let before = &rest[..i];
        if before.matches('"').count() % 2 == 1 {
            out.push_str(&rest[..=i]);
            rest = &rest[i + 1..];
            continue;
        }
        out.push_str(before);
        let Some(j) = rest[i..].find(']') else {
            out.push_str(&rest[i..]);
            return out;
        };
        let tag = &rest[i + 1..i + j];
        let lower = tag.to_ascii_lowercase();
        if let Some(cur) = tag.strip_prefix('$') {
            let symbol = cur.split('-').next().unwrap_or("");
            out.push('"');
            out.push_str(symbol);
            out.push('"');
        } else if matches!(lower.trim_start_matches(['h', 'm', 's']), "") && !lower.is_empty() {
            out.push('[');
            out.push_str(tag);
            out.push(']');
        }
        rest = &rest[i + j + 1..];
    }
    out.push_str(rest);
    out
}

fn is_date_section(sec: &str) -> bool {
    let (mut quoted, mut escaped) = (false, false);
    for ch in sec.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '"' => quoted = !quoted,
            _ if quoted => {}
            'y' | 'Y' | 'd' | 'D' | 'h' | 'H' | 's' | 'S' | 'm' | 'M' => return true,
            _ => {}
        }
    }
    false
}

pub fn is_date_format(fmt: &str) -> bool {
    let first = strip_brackets(sections(fmt)[0]);
    !first.eq_ignore_ascii_case("general") && is_date_section(&first)
}

pub fn format_value(v: &Value, fmt: &str) -> String {
    match v {
        Value::Empty => String::new(),
        Value::Str(s) => {
            let secs = sections(fmt);
            match secs.get(3) {
                Some(t) if t.contains('@') => literal_text(t).replace('@', s),
                _ => s.clone(),
            }
        }
        Value::Bool(b) => if *b { "TRUE" } else { "FALSE" }.into(),
        Value::Err(e) => e.text().into(),
        Value::Num(n) => format_number(*n, fmt),
    }
}

/// The literal characters of a text section (quotes and escapes removed).
fn literal_text(sec: &str) -> String {
    let mut out = String::new();
    let mut chars = sec.chars();
    let mut quoted = false;
    while let Some(ch) = chars.next() {
        match ch {
            '"' => quoted = !quoted,
            '\\' if !quoted => out.extend(chars.next()),
            '_' if !quoted => {
                chars.next();
                out.push(' ');
            }
            '*' if !quoted => {
                chars.next();
            }
            c => out.push(c),
        }
    }
    out
}

pub fn format_number(n: f64, fmt: &str) -> String {
    let fmt = fmt.trim();
    if fmt.is_empty() || fmt.eq_ignore_ascii_case("general") {
        return general(n);
    }
    if !n.is_finite() {
        return ErrKind::Num.text().into();
    }
    let secs = sections(fmt);
    let (sec, value, sign) = match secs.len() {
        1 => (secs[0], n, n < 0.0),
        2 => if n < 0.0 { (secs[1], -n, false) } else { (secs[0], n, false) },
        _ => {
            if n < 0.0 {
                (secs[1], -n, false)
            } else if n == 0.0 {
                (secs[2], n, false)
            } else {
                (secs[0], n, false)
            }
        }
    };
    let sec = strip_brackets(sec);
    if sec.trim().eq_ignore_ascii_case("general") {
        let s = general(value.abs());
        return if sign || value < 0.0 { format!("-{s}") } else { s };
    }
    if is_date_section(&sec) {
        return format_date(n, &sec);
    }
    format_numeric(value.abs(), &sec, sign || value < 0.0)
}

#[derive(Debug)]
enum Item {
    Lit(String),
    Digit(char),
    Point,
    Comma,
    Percent,
    Exp(bool),
    Text,
}

fn items(sec: &str) -> Vec<Item> {
    let mut out = Vec::new();
    let chars: Vec<char> = sec.chars().collect();
    let mut i = 0;
    let mut seen_point = false;
    // A point after the exponent (0E+0.0) is plain text: the exponent has no decimals.
    let mut seen_exp = false;
    while i < chars.len() {
        let ch = chars[i];
        match ch {
            '"' => {
                let mut s = String::new();
                i += 1;
                while i < chars.len() && chars[i] != '"' {
                    s.push(chars[i]);
                    i += 1;
                }
                out.push(Item::Lit(s));
            }
            '\\' => {
                i += 1;
                if let Some(c) = chars.get(i) {
                    out.push(Item::Lit(c.to_string()));
                }
            }
            '_' => {
                i += 1;
                out.push(Item::Lit(" ".into()));
            }
            '*' => i += 1,
            '0' | '#' | '?' => out.push(Item::Digit(ch)),
            '.' if !seen_point && !seen_exp => {
                seen_point = true;
                out.push(Item::Point);
            }
            ',' => out.push(Item::Comma),
            '%' => out.push(Item::Percent),
            'E' | 'e' if matches!(chars.get(i + 1), Some('+') | Some('-')) => {
                seen_exp = true;
                out.push(Item::Exp(chars[i + 1] == '+'));
                i += 1;
            }
            '@' => out.push(Item::Text),
            c => out.push(Item::Lit(c.to_string())),
        }
        i += 1;
    }
    out
}

/// Excel rounds halves away from zero on the decimal value shown (Rust's formatter rounds
/// the binary value half to even).
fn round_half_away(v: f64, decimals: usize) -> f64 {
    let f = 10f64.powi(decimals as i32);
    let m = v * f;
    if !m.is_finite() || m.abs() > 1e15 {
        return v;
    }
    let frac = m - m.floor();
    let r = if (frac - 0.5).abs() < (m.abs() * 1e-14).max(1e-12) { m.floor() + 1.0 } else { m.round() };
    r / f
}

fn format_numeric(mut value: f64, sec: &str, negative: bool) -> String {
    let items = items(sec);
    let has_digits = items.iter().any(|i| matches!(i, Item::Digit(_)));
    if !has_digits {
        // A section of pure text, e.g. "-" for zero in accounting formats.
        let mut out = String::new();
        for it in &items {
            match it {
                Item::Lit(s) => out.push_str(s),
                Item::Text => out.push_str(&general(value)),
                Item::Percent => out.push('%'),
                Item::Comma => out.push(','),
                Item::Point => out.push('.'),
                _ => {}
            }
        }
        return if negative && value != 0.0 { format!("-{out}") } else { out };
    }
    let percents = items.iter().filter(|i| matches!(i, Item::Percent)).count();
    value *= 100f64.powi(percents as i32);

    // Split into integer, fraction and exponent placeholder groups.
    let point = items.iter().position(|i| matches!(i, Item::Point));
    let exp = items.iter().position(|i| matches!(i, Item::Exp(_)));
    let int_end = point.or(exp).unwrap_or(items.len());
    let last_int_digit = items[..int_end].iter().rposition(|i| matches!(i, Item::Digit(_)));
    let first_int_digit = items[..int_end].iter().position(|i| matches!(i, Item::Digit(_)));
    // Commas right after the last integer digit scale by 1000; commas between digits group.
    let mut scale = 0;
    let mut grouping = false;
    if let Some(last) = last_int_digit {
        let mut k = last + 1;
        while k < int_end && matches!(items[k], Item::Comma) {
            scale += 1;
            k += 1;
        }
        if let Some(first) = first_int_digit {
            grouping = items[first..last].iter().any(|i| matches!(i, Item::Comma));
        }
    }
    value /= 1000f64.powi(scale);
    let frac_end = exp.unwrap_or(items.len());
    let frac: Vec<char> = point
        .map(|p| items[p + 1..frac_end].iter().filter_map(|i| if let Item::Digit(d) = i { Some(*d) } else { None }).collect())
        .unwrap_or_default();
    let exp_digits = exp.map(|e| items[e + 1..].iter().filter(|i| matches!(i, Item::Digit(_))).count()).unwrap_or(0);
    let int_places: Vec<char> =
        items[..int_end].iter().filter_map(|i| if let Item::Digit(d) = i { Some(*d) } else { None }).collect();

    let mut exponent = 0i32;
    if exp.is_some() && value != 0.0 {
        exponent = value.log10().floor() as i32;
        let width = int_places.len().max(1) as i32;
        if width > 1 && int_places.contains(&'#') {
            exponent -= exponent.rem_euclid(width);
        } else {
            exponent -= width - 1;
        }
        value /= 10f64.powi(exponent);
    }
    value = round_half_away(value, frac.len());
    let mut text = format!("{:.*}", frac.len(), value);
    if exp.is_some() && text.starts_with("10") && int_places.len() <= 1 && value >= 9.5 {
        // Rounding carried into a new digit (9.99 → 10.0): renormalise.
        exponent += 1;
        text = format!("{:.*}", frac.len(), value / 10.0);
    }
    let (int_str, frac_str) = text.split_once('.').map(|(a, b)| (a.to_string(), b.to_string())).unwrap_or((text.clone(), String::new()));
    let int_digits: Vec<char> = if int_str == "0" { Vec::new() } else { int_str.chars().collect() };
    let is_zero = int_digits.is_empty() && frac_str.chars().all(|c| c == '0');

    // Fraction digits: trailing zeros may be dropped where the placeholder is '#'.
    let mut frac_out: Vec<char> = frac_str.chars().collect();
    let mut k = frac_out.len();
    while k > 0 && frac[k - 1] != '0' && frac_out[k - 1] == '0' {
        frac_out[k - 1] = if frac[k - 1] == '?' { ' ' } else { '\0' };
        k -= 1;
    }

    // Integer digits are assigned right to left; extra digits go before the first placeholder.
    let mut int_assign: Vec<String> = vec![String::new(); int_places.len()];
    if grouping {
        let zeros = int_places.iter().filter(|c| **c == '0').count();
        let mut digits: String = int_digits.iter().collect();
        while digits.len() < zeros {
            digits.insert(0, '0');
        }
        let mut grouped = String::new();
        for (i, ch) in digits.chars().enumerate() {
            if i > 0 && (digits.len() - i) % 3 == 0 {
                grouped.push(',');
            }
            grouped.push(ch);
        }
        if let Some(first) = int_assign.first_mut() {
            *first = grouped;
        }
    } else {
        let mut remaining = int_digits.clone();
        for (slot, place) in int_places.iter().enumerate().rev() {
            if let Some(d) = remaining.pop() {
                int_assign[slot] = d.to_string();
            } else if *place == '0' {
                int_assign[slot] = "0".into();
            } else if *place == '?' {
                int_assign[slot] = " ".into();
            }
        }
        if !remaining.is_empty() {
            let rest: String = remaining.iter().collect();
            if let Some(first) = int_assign.first_mut() {
                first.insert_str(0, &rest);
            }
        }
    }

    let mut out = String::new();
    let (mut int_slot, mut frac_slot, mut in_exp) = (0usize, 0usize, false);
    let mut exp_written = false;
    for (idx, it) in items.iter().enumerate() {
        match it {
            Item::Lit(s) => out.push_str(s),
            Item::Text => out.push_str(&general(value)),
            Item::Percent => out.push('%'),
            Item::Comma => {
                if idx > int_end && !in_exp {
                    out.push(',');
                }
            }
            Item::Point => {
                if frac_out.iter().any(|c| *c != '\0') || frac.iter().any(|c| *c == '0') {
                    out.push('.');
                }
            }
            Item::Exp(plus) => {
                in_exp = true;
                out.push('E');
                if exponent < 0 {
                    out.push('-');
                } else if *plus {
                    out.push('+');
                }
            }
            Item::Digit(_) if in_exp => {
                if !exp_written {
                    out.push_str(&format!("{:0w$}", exponent.abs(), w = exp_digits.max(1)));
                    exp_written = true;
                }
            }
            Item::Digit(_) if idx < int_end => {
                out.push_str(&int_assign[int_slot]);
                int_slot += 1;
            }
            Item::Digit(_) => {
                if let Some(c) = frac_out.get(frac_slot) {
                    if *c != '\0' {
                        out.push(*c);
                    }
                }
                frac_slot += 1;
            }
        }
    }
    if negative && !is_zero {
        out.insert(0, '-');
    }
    out
}

#[derive(Debug, Clone)]
enum DateTok {
    Lit(String),
    Year(usize),
    Month(usize),
    Minute(usize),
    Day(usize),
    Hour(usize),
    Second(usize, usize),
    AmPm(bool),
    Elapsed(char),
}

fn format_date(n: f64, sec: &str) -> String {
    if n < 0.0 {
        return "#".repeat(8);
    }
    let chars: Vec<char> = sec.chars().collect();
    let mut toks: Vec<DateTok> = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        let lower = ch.to_ascii_lowercase();
        let run = |i: usize| chars[i..].iter().take_while(|c| c.to_ascii_lowercase() == lower).count();
        match lower {
            '"' => {
                let mut s = String::new();
                i += 1;
                while i < chars.len() && chars[i] != '"' {
                    s.push(chars[i]);
                    i += 1;
                }
                toks.push(DateTok::Lit(s));
                i += 1;
            }
            '\\' => {
                toks.push(DateTok::Lit(chars.get(i + 1).map(|c| c.to_string()).unwrap_or_default()));
                i += 2;
            }
            '_' => {
                toks.push(DateTok::Lit(" ".into()));
                i += 2;
            }
            '*' => i += 2,
            '[' => {
                let end = chars[i..].iter().position(|c| *c == ']').map(|p| i + p).unwrap_or(chars.len() - 1);
                let unit = chars.get(i + 1).map(|c| c.to_ascii_lowercase()).unwrap_or('h');
                toks.push(DateTok::Elapsed(unit));
                i = end + 1;
            }
            'a' => {
                let rest: String = chars[i..].iter().collect::<String>().to_ascii_lowercase();
                if rest.starts_with("am/pm") {
                    toks.push(DateTok::AmPm(true));
                    i += 5;
                } else if rest.starts_with("a/p") {
                    toks.push(DateTok::AmPm(false));
                    i += 3;
                } else {
                    toks.push(DateTok::Lit(ch.to_string()));
                    i += 1;
                }
            }
            'y' | 'e' => {
                let n = run(i);
                toks.push(DateTok::Year(n));
                i += n;
            }
            'm' => {
                let n = run(i);
                toks.push(DateTok::Month(n));
                i += n;
            }
            'd' => {
                let n = run(i);
                toks.push(DateTok::Day(n));
                i += n;
            }
            'h' => {
                let n = run(i);
                toks.push(DateTok::Hour(n));
                i += n;
            }
            's' => {
                let n = run(i);
                i += n;
                let mut frac = 0;
                if chars.get(i) == Some(&'.') {
                    let zeros = chars[i + 1..].iter().take_while(|c| **c == '0').count();
                    if zeros > 0 {
                        frac = zeros;
                        i += 1 + zeros;
                    }
                }
                toks.push(DateTok::Second(n, frac));
            }
            _ => {
                toks.push(DateTok::Lit(ch.to_string()));
                i += 1;
            }
        }
    }
    // "m" means minutes right after hours or right before seconds.
    let fields: Vec<usize> = (0..toks.len()).filter(|i| !matches!(toks[*i], DateTok::Lit(_))).collect();
    for (k, &idx) in fields.iter().enumerate() {
        if let DateTok::Month(n) = toks[idx] {
            let after_hour = k > 0 && matches!(toks[fields[k - 1]], DateTok::Hour(_) | DateTok::Elapsed('h'));
            let before_sec = fields.get(k + 1).is_some_and(|j| matches!(toks[*j], DateTok::Second(..) | DateTok::Elapsed('s')));
            if (after_hour || before_sec) && n <= 2 {
                toks[idx] = DateTok::Minute(n);
            }
        }
    }
    let ampm = toks.iter().any(|t| matches!(t, DateTok::AmPm(_)));
    let frac_digits = toks.iter().find_map(|t| if let DateTok::Second(_, f) = t { Some(*f) } else { None }).unwrap_or(0);
    let unit = 10f64.powi(frac_digits as i32);
    let mut days = n.floor();
    let mut ticks = ((n - days) * 86_400.0 * unit).round();
    if ticks >= 86_400.0 * unit {
        days += 1.0;
        ticks -= 86_400.0 * unit;
    }
    let total_secs = (ticks / unit).floor() as i64;
    let sub = ticks as i64 % unit as i64;
    let (hour, minute, second) = (total_secs / 3600, total_secs / 60 % 60, total_secs % 60);
    let (y, mo, d) = ymd_from_serial(days);
    let wd = weekday(days) as usize;
    let mut out = String::new();
    for t in &toks {
        match t {
            DateTok::Lit(s) => out.push_str(s),
            DateTok::Year(n) => {
                if *n <= 2 {
                    out.push_str(&format!("{:02}", y.rem_euclid(100)));
                } else {
                    out.push_str(&format!("{y:04}"));
                }
            }
            DateTok::Month(n) => match n {
                1 => out.push_str(&mo.to_string()),
                2 => out.push_str(&format!("{mo:02}")),
                3 => out.push_str(&MONTHS[mo as usize - 1][..3]),
                5 => out.push_str(&MONTHS[mo as usize - 1][..1]),
                _ => out.push_str(MONTHS[mo as usize - 1]),
            },
            DateTok::Day(n) => match n {
                1 => out.push_str(&d.to_string()),
                2 => out.push_str(&format!("{d:02}")),
                3 => out.push_str(&DAYS[wd][..3]),
                _ => out.push_str(DAYS[wd]),
            },
            DateTok::Hour(n) => {
                let h = if ampm { (hour + 11) % 12 + 1 } else { hour };
                out.push_str(&if *n >= 2 { format!("{h:02}") } else { h.to_string() });
            }
            DateTok::Minute(n) => out.push_str(&if *n >= 2 { format!("{minute:02}") } else { minute.to_string() }),
            DateTok::Second(n, f) => {
                out.push_str(&if *n >= 2 { format!("{second:02}") } else { second.to_string() });
                if *f > 0 {
                    out.push_str(&format!(".{:0w$}", sub, w = *f));
                }
            }
            DateTok::AmPm(full) => {
                let pm = hour >= 12;
                out.push_str(match (full, pm) {
                    (true, false) => "AM",
                    (true, true) => "PM",
                    (false, false) => "A",
                    (false, true) => "P",
                });
            }
            DateTok::Elapsed(u) => {
                let whole = days as i64 * 86_400 + total_secs;
                match u {
                    'h' => out.push_str(&(whole / 3600).to_string()),
                    'm' => out.push_str(&(whole / 60).to_string()),
                    _ => out.push_str(&whole.to_string()),
                }
            }
        }
    }
    out
}

/// Changes the number of decimals shown by a format, as the toolbar's .0 buttons do.
pub fn adjust_decimals(fmt: &str, delta: i32, sample: f64) -> String {
    let base = if fmt.is_empty() || fmt.eq_ignore_ascii_case("general") {
        // Start from what General currently shows.
        let shown = general(sample);
        let places = shown.split_once('.').map(|(_, f)| f.len()).unwrap_or(0);
        if places == 0 { "0".to_string() } else { format!("0.{}", "0".repeat(places)) }
    } else {
        fmt.to_string()
    };
    if is_date_format(&base) {
        return base;
    }
    let adjust = |sec: &str| -> String {
        // Find the last run of digit placeholders after a point, or the last digit placeholder.
        let chars: Vec<char> = sec.chars().collect();
        let mut quoted = false;
        let mut last_digit = None;
        let mut point = None;
        for (i, c) in chars.iter().enumerate() {
            match c {
                '"' => quoted = !quoted,
                '0' | '#' | '?' if !quoted => last_digit = Some(i),
                '.' if !quoted && point.is_none() => point = Some(i),
                'E' | 'e' if !quoted => break,
                _ => {}
            }
        }
        let Some(last) = last_digit else { return sec.to_string() };
        let mut out: Vec<char> = chars.clone();
        if delta > 0 {
            match point {
                Some(_) => {
                    for _ in 0..delta {
                        out.insert(last + 1, '0');
                    }
                }
                None => {
                    let mut add = vec!['.'];
                    add.extend(std::iter::repeat('0').take(delta as usize));
                    for (k, c) in add.into_iter().enumerate() {
                        out.insert(last + 1 + k, c);
                    }
                }
            }
        } else if let Some(p) = point {
            if p < last {
                out.remove(last);
                if last == p + 1 {
                    out.remove(p);
                }
            }
        }
        out.into_iter().collect()
    };
    let secs = sections(&base);
    secs.iter().map(|s| adjust(s)).collect::<Vec<_>>().join(";")
}

// ---------------------------------------------------------------- reading typed text

pub struct Parsed {
    pub value: Value,
    pub fmt: Option<&'static str>,
}

/// What a typed, non-formula entry means.
pub fn parse_literal(s: &str) -> Parsed {
    if s.is_empty() {
        return Parsed { value: Value::Empty, fmt: None };
    }
    if let Some(rest) = s.strip_prefix('\'') {
        return Parsed { value: Value::Str(rest.to_string()), fmt: None };
    }
    let t = s.trim();
    if t.eq_ignore_ascii_case("true") {
        return Parsed { value: Value::Bool(true), fmt: None };
    }
    if t.eq_ignore_ascii_case("false") {
        return Parsed { value: Value::Bool(false), fmt: None };
    }
    if let Some(e) = ErrKind::parse(t).filter(|e| *e != ErrKind::Circ) {
        return Parsed { value: Value::Err(e), fmt: None };
    }
    if let Some((n, fmt)) = parse_number(t) {
        return Parsed { value: Value::Num(n), fmt };
    }
    Parsed { value: Value::Str(s.to_string()), fmt: None }
}

fn plain_number(s: &str) -> Option<(f64, bool, bool)> {
    // Returns (value, had_decimals, grouped).
    if s.is_empty() || !s.chars().any(|c| c.is_ascii_digit()) {
        return None;
    }
    if !s.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | 'e' | 'E' | '+' | '-')) {
        return None;
    }
    let mut grouped = false;
    let mut body = s.to_string();
    if s.contains(',') {
        let (int, rest) = match s.find(['.', 'e', 'E']) {
            Some(i) => (&s[..i], &s[i..]),
            None => (s, ""),
        };
        let groups: Vec<&str> = int.split(',').collect();
        let ok = groups[0].len() <= 3
            && !groups[0].is_empty()
            && groups[0].chars().all(|c| c.is_ascii_digit())
            && groups[1..].iter().all(|g| g.len() == 3 && g.chars().all(|c| c.is_ascii_digit()));
        if !ok || rest.contains(',') {
            return None;
        }
        grouped = true;
        body = format!("{}{}", groups.concat(), rest);
    }
    let first = body.chars().next()?;
    if !(first.is_ascii_digit() || first == '.') {
        return None;
    }
    let v: f64 = body.parse().ok()?;
    v.is_finite().then_some((v, body.contains('.'), grouped))
}

/// Numbers as people type them: 1,234.50  $12  45%  (30)  1e6  plus dates and times.
pub fn parse_number(t: &str) -> Option<(f64, Option<&'static str>)> {
    let t = t.trim();
    if t.is_empty() {
        return None;
    }
    let (mut neg, mut body) = (false, t);
    if let Some(inner) = body.strip_prefix('(').and_then(|b| b.strip_suffix(')')) {
        neg = true;
        body = inner.trim();
    }
    if let Some(b) = body.strip_prefix('-') {
        neg = !neg;
        body = b.trim_start();
    } else if let Some(b) = body.strip_prefix('+') {
        body = b.trim_start();
    }
    let mut currency = false;
    if let Some(b) = body.strip_prefix('$') {
        currency = true;
        body = b.trim_start();
        if let Some(b) = body.strip_prefix('-') {
            neg = !neg;
            body = b;
        }
    }
    let mut percent = false;
    if let Some(b) = body.strip_suffix('%') {
        percent = true;
        body = b.trim_end();
    }
    if let Some((v, decimals, grouped)) = plain_number(body) {
        let mut v = if neg { -v } else { v };
        let exp = body.contains(['e', 'E']);
        let fmt = if percent {
            v /= 100.0;
            Some(if decimals { "0.00%" } else { "0%" })
        } else if currency {
            Some(if decimals { "\"$\"#,##0.00" } else { "\"$\"#,##0" })
        } else if grouped {
            Some(if decimals { "#,##0.00" } else { "#,##0" })
        } else if exp {
            Some("0.00E+00")
        } else {
            None
        };
        return Some((v, fmt));
    }
    if neg || currency || percent {
        return None;
    }
    parse_date_time(t)
}

fn month_from(word: &str) -> Option<u32> {
    let w = word.to_ascii_lowercase();
    if w.len() < 3 {
        return None;
    }
    MONTHS.iter().position(|m| m.to_ascii_lowercase().starts_with(&w) || (w.len() == 3 && m.to_ascii_lowercase()[..3] == w)).map(|i| i as u32 + 1)
}

fn parse_time(t: &str) -> Option<(f64, &'static str)> {
    let lower = t.trim().to_ascii_lowercase();
    let (body, ampm) = if let Some(b) = lower.strip_suffix("am").or_else(|| lower.strip_suffix('a')) {
        (b.trim().to_string(), Some(false))
    } else if let Some(b) = lower.strip_suffix("pm").or_else(|| lower.strip_suffix('p')) {
        (b.trim().to_string(), Some(true))
    } else {
        (lower.clone(), None)
    };
    let parts: Vec<&str> = body.split(':').collect();
    if parts.len() < 2 && ampm.is_none() || parts.len() > 3 {
        return None;
    }
    if parts.iter().any(|p| p.is_empty() || !p.chars().all(|c| c.is_ascii_digit() || c == '.')) {
        return None;
    }
    let mut h: f64 = parts[0].parse().ok()?;
    let m: f64 = parts.get(1).map(|p| p.parse()).transpose().ok()?.unwrap_or(0.0);
    let s: f64 = parts.get(2).map(|p| p.parse()).transpose().ok()?.unwrap_or(0.0);
    if m >= 60.0 || s >= 60.0 {
        return None;
    }
    if let Some(pm) = ampm {
        if !(1.0..=12.0).contains(&h) {
            return None;
        }
        h %= 12.0;
        if pm {
            h += 12.0;
        }
    } else if h >= 24.0 {
        return None;
    }
    let fmt = match (ampm.is_some(), parts.len()) {
        (true, 3) => "h:mm:ss AM/PM",
        (true, _) => "h:mm AM/PM",
        (false, 3) => "h:mm:ss",
        _ => "h:mm",
    };
    Some(((h * 3600.0 + m * 60.0 + s) / 86_400.0, fmt))
}

fn parse_date_time(t: &str) -> Option<(f64, Option<&'static str>)> {
    if let Some((v, f)) = parse_time(t) {
        return Some((v, Some(f)));
    }
    // A date, optionally followed by a time.
    let (date_part, time_part) = match t.split_once(['T', ' ']) {
        Some((d, rest)) if t.contains(':') => (d, Some(rest)),
        _ => (t, None),
    };
    let time = match time_part {
        Some(tp) => Some(parse_time(tp)?.0),
        None => None,
    };
    let (serial, fmt) = parse_date(date_part).or_else(|| if time.is_none() { parse_date(t) } else { None })?;
    match time {
        Some(f) => Some((serial + f, Some(if fmt == "yyyy-mm-dd" { "yyyy-mm-dd hh:mm" } else { "m/d/yyyy h:mm" }))),
        None => Some((serial, Some(fmt))),
    }
}

fn valid_ymd(y: i64, m: u32, d: u32) -> Option<f64> {
    if !(1..=12).contains(&m) || d == 0 || d > days_in_month(y, m) {
        return None;
    }
    serial_from_ymd(y, m as i64, d as i64)
}

fn parse_date(t: &str) -> Option<(f64, &'static str)> {
    let t = t.trim();
    let num = |s: &str| -> Option<i64> { (!s.is_empty() && s.len() <= 4 && s.chars().all(|c| c.is_ascii_digit())).then(|| s.parse().ok()).flatten() };
    // 2026-10-21
    let dash: Vec<&str> = t.split('-').collect();
    if dash.len() == 3 && dash[0].len() == 4 {
        let (y, m, d) = (num(dash[0])?, num(dash[1])?, num(dash[2])?);
        return Some((valid_ymd(y, m as u32, d as u32)?, "yyyy-mm-dd"));
    }
    // 10/21/2026, 10/21/26, 10/21
    let slash: Vec<&str> = t.split('/').collect();
    if slash.len() == 2 || slash.len() == 3 {
        let (m, d) = (num(slash[0])?, num(slash[1])?);
        let (y, fmt) = match slash.get(2) {
            Some(ys) => {
                let y = num(ys)?;
                (if ys.len() <= 2 { if y < 30 { 2000 + y } else { 1900 + y } } else { y }, "m/d/yyyy")
            }
            None => {
                use chrono::Datelike;
                (chrono::Local::now().year() as i64, "d-mmm")
            }
        };
        return Some((valid_ymd(y, m as u32, d as u32)?, fmt));
    }
    // 21-Oct-2026, 21 Oct 2026, Oct 21, 2026, October 21 2026, 21-Oct
    let words: Vec<&str> = t.split(|c: char| c == '-' || c == ' ' || c == ',').filter(|w| !w.is_empty()).collect();
    if words.len() == 2 || words.len() == 3 {
        let (d, m) = if let Some(m) = month_from(words[0]) {
            (num(words[1])?, m)
        } else {
            (num(words[0])?, month_from(words[1])?)
        };
        let y = match words.get(2) {
            Some(ys) => {
                let y = num(ys)?;
                if ys.len() <= 2 { if y < 30 { 2000 + y } else { 1900 + y } } else { y }
            }
            None => {
                use chrono::Datelike;
                chrono::Local::now().year() as i64
            }
        };
        let fmt = if words.len() == 3 { "d-mmm-yy" } else { "d-mmm" };
        return Some((valid_ymd(y, m, d as u32)?, fmt));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serials_match_excel() {
        assert_eq!(serial_from_ymd(1900, 1, 1), Some(1.0));
        assert_eq!(serial_from_ymd(1900, 2, 28), Some(59.0));
        assert_eq!(serial_from_ymd(1900, 3, 1), Some(61.0));
        assert_eq!(serial_from_ymd(2026, 10, 21), Some(46316.0));
        assert_eq!(ymd_from_serial(46316.0), (2026, 10, 21));
        assert_eq!(ymd_from_serial(60.0), (1900, 2, 29));
        assert_eq!(weekday(46316.0), 3); // Wednesday
        assert_eq!(serial_from_ymd(2026, 14, 1), serial_from_ymd(2027, 2, 1));
    }

    #[test]
    fn general_display() {
        assert_eq!(general(0.1 + 0.2), "0.3");
        assert_eq!(general(1.0 / 3.0), "0.3333333333");
        assert_eq!(general(123456789012.0), "1.23457E+11");
        assert_eq!(general(-42.0), "-42");
        assert_eq!(num_text(1.0 / 3.0), "0.333333333333333");
    }

    #[test]
    fn number_formats() {
        assert_eq!(format_number(1234.5, "#,##0.00"), "1,234.50");
        assert_eq!(format_number(-1234.5, "#,##0"), "-1,235");
        assert_eq!(format_number(0.256, "0.0%"), "25.6%");
        assert_eq!(format_number(5.0, "\"$\"#,##0.00"), "$5.00");
        assert_eq!(format_number(-5.0, "\"$\"#,##0.00_);(\"$\"#,##0.00)"), "($5.00)");
        assert_eq!(format_number(0.5, "#.##"), ".5");
        assert_eq!(format_number(5551234567.0, "(000) 000-0000"), "(555) 123-4567");
        assert_eq!(format_number(12345.0, "0.00E+00"), "1.23E+04");
        assert_eq!(format_number(1500000.0, "#,##0,,\"M\""), "2M");
        assert_eq!(format_number(0.0, "_(* #,##0_);_(* \\(#,##0\\);_(* \"-\"_);_(@_)"), " - ");
        assert_eq!(format_number(7.0, "000"), "007");
        assert_eq!(format_number(1234.0, "[$€-407]#,##0"), "€1,234");
    }

    #[test]
    fn exponent_before_the_point_renders() {
        // A point after the exponent is plain text (this used to panic on every render).
        assert_eq!(format_number(1234.5, "0E+0.0"), "1E+03.");
        assert_eq!(format_number(1234.5, "#E-0.00"), "1E003.");
        assert_eq!(format_value(&Value::Num(-0.5), "0E+0.0"), "-5E-01.");
        assert_eq!(format_number(12345.0, "0.00E+00"), "1.23E+04");
    }

    #[test]
    fn date_formats() {
        let s = 46316.75;
        assert_eq!(format_number(s, "yyyy-mm-dd"), "2026-10-21");
        assert_eq!(format_number(s, "m/d/yyyy"), "10/21/2026");
        assert_eq!(format_number(s, "d-mmm-yy"), "21-Oct-26");
        assert_eq!(format_number(s, "dddd, mmmm d"), "Wednesday, October 21");
        assert_eq!(format_number(s, "h:mm AM/PM"), "6:00 PM");
        assert_eq!(format_number(s, "hh:mm:ss"), "18:00:00");
        assert_eq!(format_number(1.5, "[h]:mm"), "36:00");
    }

    #[test]
    fn typed_values() {
        assert_eq!(parse_number("1,234.5"), Some((1234.5, Some("#,##0.00"))));
        assert_eq!(parse_number("45%"), Some((0.45, Some("0%"))));
        assert_eq!(parse_number("(30)"), Some((-30.0, None)));
        assert_eq!(parse_number("$12"), Some((12.0, Some("\"$\"#,##0"))));
        assert_eq!(parse_number("2026-10-21"), Some((46316.0, Some("yyyy-mm-dd"))));
        assert_eq!(parse_number("10/21/2026"), Some((46316.0, Some("m/d/yyyy"))));
        assert_eq!(parse_number("Oct 21, 2026"), Some((46316.0, Some("d-mmm-yy"))));
        assert_eq!(parse_number("1:30 PM").map(|v| v.1), Some(Some("h:mm AM/PM")));
        assert!(parse_number("1,23").is_none());
        assert!(parse_number("inf").is_none());
        assert!(parse_number("12abc").is_none());
        assert!(matches!(parse_literal("'007").value, Value::Str(ref s) if s == "007"));
        assert_eq!(parse_literal("TRUE").value, Value::Bool(true));
    }

    #[test]
    fn decimals_buttons() {
        assert_eq!(adjust_decimals("", 1, 3.0), "0.0");
        assert_eq!(adjust_decimals("0.00", -1, 3.0), "0.0");
        assert_eq!(adjust_decimals("0.0", -1, 3.0), "0");
        assert_eq!(adjust_decimals("#,##0", 2, 3.0), "#,##0.00");
        assert_eq!(adjust_decimals("0%", 1, 3.0), "0.0%");
    }
}
