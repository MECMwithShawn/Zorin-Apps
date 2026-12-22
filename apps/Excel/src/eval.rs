//! Calculation: every formula is evaluated in sheet order, with memoised results and
//! cycle detection. Results that come from cells keep Excel's coercion rules.
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use crate::format;
use crate::formula::{Expr, Op};
use crate::model::{ErrKind, Rect, Value, Workbook};

type Key = (usize, u32, u32);

/// The longest text a formula may produce (Excel's limit); longer results are #VALUE!.
const MAX_TEXT: usize = 32_767;
/// Work one recalculation may do (cells and range positions visited, steps of a
/// formula, text and pattern matching) before every formula still waiting gets #NUM!.
/// A unit took about 20 to 60 ns in a release build (measured 2026-11-30), so a runaway
/// recalculation ends within about a minute; ordinary workbooks use a small fraction.
const BUDGET: u64 = 1_000_000_000;
/// Text bytes the results of one recalculation may hold before it stops the same way.
const TEXT_KEPT: usize = 256 << 20;
/// How deep the calculator may go before a reference to another formula cell is set
/// aside and worked out first from a fresh start (see `settle`), so long chains of cells
/// can't overflow the stack. It is well above the depth of any single formula.
const DEFER_DEPTH: u32 = 2 * crate::formula::MAX_CALC_DEPTH as u32;
/// The largest block of cells a range is expanded into.
const MAX_BLOCK: u64 = 20_000_000;

fn too_long(s: &str) -> bool {
    s.len() > MAX_TEXT && s.chars().count() > MAX_TEXT
}

/// Extra work for handling a long text, beyond the step that handles it.
fn text_work(v: &Value) -> u64 {
    match v {
        Value::Str(s) => s.len() as u64 / 64,
        _ => 0,
    }
}

/// (name, arguments, what it does) for every function the engine calculates.
pub const FUNCTIONS: &[(&str, &str, &str)] = &[
    ("ABS", "number", "Absolute value"),
    ("AND", "logical1, [logical2], …", "TRUE when every argument is TRUE"),
    ("AVERAGE", "number1, [number2], …", "Average of the numbers"),
    ("AVERAGEIF", "range, criteria, [average_range]", "Average of cells that meet a condition"),
    ("AVERAGEIFS", "average_range, criteria_range1, criteria1, …", "Average of cells that meet every condition"),
    ("CEILING", "number, [significance]", "Rounds up to a multiple of significance"),
    ("CEILING.MATH", "number, [significance]", "Rounds up to a multiple of significance"),
    ("CHAR", "number", "The character with this code"),
    ("CHOOSE", "index, value1, [value2], …", "Picks a value by position"),
    ("CODE", "text", "Code of the first character"),
    ("COLUMN", "[reference]", "Column number of a reference"),
    ("COLUMNS", "array", "Number of columns in a range"),
    ("CONCAT", "text1, [text2], …", "Joins text, including whole ranges"),
    ("CONCATENATE", "text1, [text2], …", "Joins text"),
    ("COUNT", "value1, [value2], …", "Counts numbers"),
    ("COUNTA", "value1, [value2], …", "Counts cells that aren't empty"),
    ("COUNTBLANK", "range", "Counts empty cells"),
    ("COUNTIF", "range, criteria", "Counts cells that meet a condition"),
    ("COUNTIFS", "criteria_range1, criteria1, …", "Counts cells that meet every condition"),
    ("DATE", "year, month, day", "A date from its parts"),
    ("DATEDIF", "start_date, end_date, unit", "Whole days (\"D\"), months (\"M\") or years (\"Y\") between dates"),
    ("DATEVALUE", "date_text", "A date written as text, as a date"),
    ("DAY", "serial_number", "Day of the month"),
    ("DAYS", "end_date, start_date", "Days between two dates"),
    ("EDATE", "start_date, months", "The same day some months later"),
    ("EOMONTH", "start_date, months", "Last day of the month, some months later"),
    ("EXACT", "text1, text2", "TRUE when two texts match exactly"),
    ("EXP", "number", "e raised to a power"),
    ("FACT", "number", "Factorial"),
    ("FALSE", "", "The value FALSE"),
    ("FIND", "find_text, within_text, [start_num]", "Position of text (case-sensitive)"),
    ("FLOOR", "number, [significance]", "Rounds down to a multiple of significance"),
    ("FLOOR.MATH", "number, [significance]", "Rounds down to a multiple of significance"),
    ("FV", "rate, nper, pmt, [pv], [type]", "Future value of an investment"),
    ("HLOOKUP", "lookup_value, table_array, row_index_num, [range_lookup]", "Looks along the top row of a table"),
    ("HOUR", "serial_number", "Hour of a time"),
    ("IF", "logical_test, [value_if_true], [value_if_false]", "One value or another, by a condition"),
    ("IFERROR", "value, value_if_error", "A fallback when a value is an error"),
    ("IFNA", "value, value_if_na", "A fallback when a value is #N/A"),
    ("IFS", "logical_test1, value_if_true1, …", "The value for the first TRUE condition"),
    ("INDEX", "array, row_num, [column_num]", "The value at a row and column of a range"),
    ("INT", "number", "Rounds down to an integer"),
    ("ISBLANK", "value", "TRUE when the cell is empty"),
    ("ISERR", "value", "TRUE for errors other than #N/A"),
    ("ISERROR", "value", "TRUE for any error"),
    ("ISEVEN", "number", "TRUE for even numbers"),
    ("ISLOGICAL", "value", "TRUE for TRUE or FALSE"),
    ("ISNA", "value", "TRUE for #N/A"),
    ("ISNUMBER", "value", "TRUE for numbers"),
    ("ISODD", "number", "TRUE for odd numbers"),
    ("ISTEXT", "value", "TRUE for text"),
    ("LARGE", "array, k", "The k-th largest number"),
    ("LEFT", "text, [num_chars]", "Characters from the start of text"),
    ("LEN", "text", "Number of characters"),
    ("LN", "number", "Natural logarithm"),
    ("LOG", "number, [base]", "Logarithm (base 10 unless given)"),
    ("LOG10", "number", "Base-10 logarithm"),
    ("LOWER", "text", "Text in lowercase"),
    ("MATCH", "lookup_value, lookup_array, [match_type]", "Position of a value in a range"),
    ("MAX", "number1, [number2], …", "Largest number"),
    ("MAXIFS", "max_range, criteria_range1, criteria1, …", "Largest number that meets every condition"),
    ("MEDIAN", "number1, [number2], …", "Middle number"),
    ("MID", "text, start_num, num_chars", "Characters from the middle of text"),
    ("MIN", "number1, [number2], …", "Smallest number"),
    ("MINIFS", "min_range, criteria_range1, criteria1, …", "Smallest number that meets every condition"),
    ("MINUTE", "serial_number", "Minute of a time"),
    ("MOD", "number, divisor", "Remainder after division"),
    ("MONTH", "serial_number", "Month of a date"),
    ("NA", "", "The #N/A error"),
    ("NETWORKDAYS", "start_date, end_date", "Weekdays between two dates"),
    ("NOT", "logical", "Reverses TRUE and FALSE"),
    ("NOW", "", "Current date and time"),
    ("NPV", "rate, value1, [value2], …", "Net present value of cash flows"),
    ("OR", "logical1, [logical2], …", "TRUE when any argument is TRUE"),
    ("PI", "", "The number π"),
    ("PMT", "rate, nper, pv, [fv], [type]", "Payment for a loan"),
    ("POWER", "number, power", "A number raised to a power"),
    ("PRODUCT", "number1, [number2], …", "Multiplies the numbers"),
    ("PROPER", "text", "Capitalises each word"),
    ("PV", "rate, nper, pmt, [fv], [type]", "Present value of an investment"),
    ("QUOTIENT", "numerator, denominator", "Integer part of a division"),
    ("RAND", "", "Random number from 0 to 1"),
    ("RANDBETWEEN", "bottom, top", "Random integer in a range"),
    ("REPLACE", "old_text, start_num, num_chars, new_text", "Replaces part of text by position"),
    ("REPT", "text, number_times", "Repeats text"),
    ("RIGHT", "text, [num_chars]", "Characters from the end of text"),
    ("ROUND", "number, num_digits", "Rounds to a number of digits"),
    ("ROUNDDOWN", "number, num_digits", "Rounds toward zero"),
    ("ROUNDUP", "number, num_digits", "Rounds away from zero"),
    ("ROW", "[reference]", "Row number of a reference"),
    ("ROWS", "array", "Number of rows in a range"),
    ("SEARCH", "find_text, within_text, [start_num]", "Position of text (not case-sensitive)"),
    ("SECOND", "serial_number", "Second of a time"),
    ("SIGN", "number", "1, 0 or -1 by sign"),
    ("SMALL", "array, k", "The k-th smallest number"),
    ("SQRT", "number", "Square root"),
    ("STDEV", "number1, [number2], …", "Standard deviation of a sample"),
    ("STDEV.P", "number1, [number2], …", "Standard deviation of a population"),
    ("STDEV.S", "number1, [number2], …", "Standard deviation of a sample"),
    ("STDEVP", "number1, [number2], …", "Standard deviation of a population"),
    ("SUBSTITUTE", "text, old_text, new_text, [instance_num]", "Replaces text by content"),
    ("SUBTOTAL", "function_num, ref1, …", "A subtotal: 1 AVERAGE, 2 COUNT, 9 SUM…"),
    ("SUM", "number1, [number2], …", "Adds the numbers"),
    ("SUMIF", "range, criteria, [sum_range]", "Adds cells that meet a condition"),
    ("SUMIFS", "sum_range, criteria_range1, criteria1, …", "Adds cells that meet every condition"),
    ("SUMPRODUCT", "array1, [array2], …", "Sum of products of matching cells"),
    ("SUMSQ", "number1, [number2], …", "Sum of squares"),
    ("SWITCH", "expression, value1, result1, …, [default]", "The result for the first matching value"),
    ("TEXT", "value, format_text", "A number as text in a format"),
    ("TEXTJOIN", "delimiter, ignore_empty, text1, …", "Joins text with a delimiter"),
    ("TIME", "hour, minute, second", "A time from its parts"),
    ("TODAY", "", "Today's date"),
    ("TRIM", "text", "Removes extra spaces"),
    ("TRUE", "", "The value TRUE"),
    ("TRUNC", "number, [num_digits]", "Removes the fraction"),
    ("UPPER", "text", "Text in uppercase"),
    ("VALUE", "text", "Text that looks like a number, as a number"),
    ("VAR", "number1, [number2], …", "Variance of a sample"),
    ("VAR.P", "number1, [number2], …", "Variance of a population"),
    ("VAR.S", "number1, [number2], …", "Variance of a sample"),
    ("VARP", "number1, [number2], …", "Variance of a population"),
    ("VLOOKUP", "lookup_value, table_array, col_index_num, [range_lookup]", "Looks down the first column of a table"),
    ("WEEKDAY", "serial_number, [return_type]", "Day of the week (1 = Sunday)"),
    ("XLOOKUP", "lookup_value, lookup_array, return_array, [if_not_found], [match_mode], [search_mode]", "Finds a value and returns the matching item"),
    ("XOR", "logical1, [logical2], …", "TRUE when an odd number of arguments are TRUE"),
    ("YEAR", "serial_number", "Year of a date"),
];

pub fn known(name: &str) -> bool {
    FUNCTIONS.binary_search_by(|f| f.0.cmp(name)).is_ok()
}

/// False when a formula uses a function or defined name this engine can't calculate.
pub fn supported(e: &Expr) -> bool {
    match e {
        Expr::Call(name, args) => known(name) && args.iter().all(supported),
        Expr::Name(_) => false,
        Expr::Neg(x) | Expr::Pct(x) => supported(x),
        Expr::Bin(_, a, b) => supported(a) && supported(b),
        Expr::Array(rows) => rows.iter().flatten().all(supported),
        _ => true,
    }
}

/// Recalculates every formula. Returns the cells whose value changed.
pub fn recalc(book: &mut Workbook) -> Vec<Key> {
    recalc_with(book, BUDGET, DEFER_DEPTH)
}

fn recalc_with(book: &mut Workbook, budget: u64, defer: u32) -> Vec<Key> {
    let keys: Vec<Key> = book
        .sheets
        .iter()
        .enumerate()
        .flat_map(|(si, s)| s.cells.iter().filter(|(_, c)| c.is_formula()).map(move |(k, _)| (si, k.0, k.1)))
        .collect();
    if keys.is_empty() {
        return Vec::new();
    }
    let cache = {
        let mut ev = Eval::new(book);
        ev.fuel = budget;
        ev.defer = defer;
        for &k in &keys {
            ev.settle(k);
        }
        ev.cache
    };
    let mut changed = Vec::new();
    for k in keys {
        if let (Some(v), Some(cell)) = (cache.get(&k), book.sheets[k.0].cells.get_mut(&(k.1, k.2))) {
            if cell.value != *v {
                cell.value = v.clone();
                changed.push(k);
            }
        }
    }
    changed
}

#[derive(Clone, Copy)]
struct At {
    s: usize,
    r: u32,
    c: u32,
}

enum Arg {
    V(Value),
    A(usize, Rect),
    Arr(Vec<Vec<Value>>),
}

struct Grid {
    h: usize,
    w: usize,
    v: Vec<Value>,
}
impl Grid {
    fn get(&self, i: usize, j: usize) -> Value {
        if i < self.h && j < self.w {
            self.v[i * self.w + j].clone()
        } else {
            Value::Empty
        }
    }
}

type R<T> = Result<T, ErrKind>;

fn num_of(v: &Value) -> R<f64> {
    match v {
        Value::Empty => Ok(0.0),
        Value::Num(n) => Ok(*n),
        Value::Bool(b) => Ok(*b as u8 as f64),
        Value::Str(s) => format::parse_number(s).map(|x| x.0).ok_or(ErrKind::Value),
        Value::Err(e) => Err(*e),
    }
}

fn text_of(v: &Value) -> R<String> {
    match v {
        Value::Empty => Ok(String::new()),
        Value::Num(n) => Ok(format::num_text(*n)),
        Value::Str(s) => Ok(s.clone()),
        Value::Bool(b) => Ok(if *b { "TRUE" } else { "FALSE" }.into()),
        Value::Err(e) => Err(*e),
    }
}

fn bool_of(v: &Value) -> R<bool> {
    match v {
        Value::Empty => Ok(false),
        Value::Num(n) => Ok(*n != 0.0),
        Value::Bool(b) => Ok(*b),
        Value::Str(s) if s.eq_ignore_ascii_case("true") => Ok(true),
        Value::Str(s) if s.eq_ignore_ascii_case("false") => Ok(false),
        Value::Str(_) => Err(ErrKind::Value),
        Value::Err(e) => Err(*e),
    }
}

fn blank(v: &Value) -> bool {
    matches!(v, Value::Empty) || matches!(v, Value::Str(s) if s.is_empty())
}

fn num(n: f64) -> Value {
    if n.is_finite() {
        Value::Num(if n == 0.0 { 0.0 } else { n })
    } else {
        Value::Err(ErrKind::Num)
    }
}

fn rank(v: &Value) -> u8 {
    match v {
        Value::Num(_) | Value::Empty => 0,
        Value::Str(_) => 1,
        Value::Bool(_) => 2,
        Value::Err(_) => 3,
    }
}

/// Excel's comparison: numbers < text < logicals, text ignoring case, empty as 0/""/FALSE.
pub fn compare(a: &Value, b: &Value) -> Ordering {
    use Value::*;
    let zero = |other: &Value| match other {
        Str(_) => Str(String::new()),
        Bool(_) => Bool(false),
        _ => Num(0.0),
    };
    let (a, b) = match (a, b) {
        (Empty, Empty) => return Ordering::Equal,
        (Empty, o) => (zero(o), o.clone()),
        (o, Empty) => (o.clone(), zero(o)),
        (x, y) => (x.clone(), y.clone()),
    };
    match (&a, &b) {
        (Num(x), Num(y)) => x.partial_cmp(y).unwrap_or(Ordering::Equal),
        (Str(x), Str(y)) => x.to_lowercase().cmp(&y.to_lowercase()),
        (Bool(x), Bool(y)) => x.cmp(y),
        _ => rank(&a).cmp(&rank(&b)),
    }
}

/// * and ? wildcards with ~ as the escape, ignoring case.
///
/// Matching uses up `fuel`; when it runs out the answer is "no match" (and the
/// formula becomes #NUM!).
fn wildcard(text: &str, pattern: &str, fuel: &mut u64) -> bool {
    *fuel = fuel.saturating_sub(1 + (text.len() + pattern.len()) as u64 / 64);
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let mut p: Vec<(char, bool)> = Vec::new();
    let mut chars = pattern.to_lowercase().chars().collect::<Vec<_>>().into_iter();
    while let Some(c) = chars.next() {
        if c == '~' {
            if let Some(n) = chars.next() {
                p.push((n, true));
            }
        } else {
            p.push((c, false));
        }
    }
    let (mut ti, mut pi) = (0usize, 0usize);
    let (mut star, mut mark) = (None, 0usize);
    let mut steps = 0u32;
    while ti < t.len() {
        steps += 1;
        if steps == 16 {
            steps = 0;
            if *fuel == 0 {
                return false;
            }
            *fuel -= 1;
        }
        if pi < p.len() && (p[pi] == ('?', false) || (p[pi].0 == t[ti] && (p[pi].1 || p[pi].0 != '*'))) {
            ti += 1;
            pi += 1;
        } else if pi < p.len() && p[pi] == ('*', false) {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == ('*', false) {
        pi += 1;
    }
    pi == p.len()
}

fn has_wildcard(s: &str) -> bool {
    s.contains(['*', '?'])
}

/// Equality for lookups and criteria: text ignores case and may use wildcards.
fn lookup_eq(v: &Value, x: &Value, wild: bool, fuel: &mut u64) -> bool {
    *fuel = fuel.saturating_sub(1 + text_work(v) + text_work(x));
    match (v, x) {
        (Value::Str(a), Value::Str(b)) if wild && has_wildcard(b) => wildcard(a, b, fuel),
        (Value::Str(a), Value::Str(b)) => a.to_lowercase() == b.to_lowercase(),
        (Value::Num(a), Value::Num(b)) => a == b,
        (Value::Bool(a), Value::Bool(b)) => a == b,
        (Value::Empty, Value::Empty) => true,
        _ => false,
    }
}

#[derive(Clone, Copy, PartialEq)]
enum CmpOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

struct Criteria {
    op: CmpOp,
    val: Value,
}

impl Criteria {
    fn new(v: &Value) -> Self {
        match v {
            Value::Str(s) => {
                let (op, rest) = [(">=", CmpOp::Ge), ("<=", CmpOp::Le), ("<>", CmpOp::Ne), (">", CmpOp::Gt), ("<", CmpOp::Lt), ("=", CmpOp::Eq)]
                    .iter()
                    .find_map(|(p, op)| s.strip_prefix(p).map(|r| (*op, r)))
                    .unwrap_or((CmpOp::Eq, s.as_str()));
                let val = if let Some((n, _)) = format::parse_number(rest) {
                    Value::Num(n)
                } else if rest.eq_ignore_ascii_case("true") || rest.eq_ignore_ascii_case("false") {
                    Value::Bool(rest.eq_ignore_ascii_case("true"))
                } else if let Some(e) = ErrKind::parse(rest) {
                    Value::Err(e)
                } else {
                    Value::Str(rest.to_string())
                };
                Criteria { op, val }
            }
            Value::Empty => Criteria { op: CmpOp::Eq, val: Value::Str(String::new()) },
            other => Criteria { op: CmpOp::Eq, val: other.clone() },
        }
    }

    fn matches(&self, v: &Value, fuel: &mut u64) -> bool {
        *fuel = fuel.saturating_sub(1 + text_work(v) + text_work(&self.val));
        let hit = match (&self.val, self.op) {
            (Value::Str(t), CmpOp::Eq | CmpOp::Ne) if t.is_empty() => blank(v),
            (Value::Str(t), CmpOp::Eq | CmpOp::Ne) => matches!(v, Value::Str(s) if if has_wildcard(t) { wildcard(s, t, fuel) } else { s.to_lowercase() == t.to_lowercase() }),
            (Value::Num(n), CmpOp::Eq | CmpOp::Ne) => match v {
                Value::Num(x) => x == n,
                Value::Str(s) => format::parse_number(s).is_some_and(|x| x.0 == *n),
                _ => false,
            },
            (Value::Bool(b), CmpOp::Eq | CmpOp::Ne) => matches!(v, Value::Bool(x) if x == b),
            (Value::Err(e), CmpOp::Eq | CmpOp::Ne) => matches!(v, Value::Err(x) if x == e),
            (want, op) => {
                if rank(v) != rank(want) || matches!(v, Value::Empty) {
                    return false;
                }
                let o = compare(v, want);
                return match op {
                    CmpOp::Lt => o == Ordering::Less,
                    CmpOp::Le => o != Ordering::Greater,
                    CmpOp::Gt => o == Ordering::Greater,
                    _ => o != Ordering::Less,
                };
            }
        };
        if self.op == CmpOp::Ne {
            !hit
        } else {
            hit
        }
    }
}

fn round_to(n: f64, digits: f64, mode: i8) -> f64 {
    let d = digits.trunc() as i32;
    let f = 10f64.powi(d.abs());
    let m = if d >= 0 { n * f } else { n / f };
    // Round on the decimal value people see, not the binary approximation (2.675 → 2.68).
    let tol = (m.abs() * 1e-14).max(1e-12);
    let frac = (m - m.trunc()).abs();
    let r = match mode {
        0 => {
            if (frac - 0.5).abs() < tol {
                m.trunc() + m.signum()
            } else {
                m.round()
            }
        }
        1 => {
            if frac < tol {
                m.trunc()
            } else {
                m.trunc() + m.signum()
            }
        }
        _ => {
            if (1.0 - frac) < tol {
                m.trunc() + m.signum()
            } else {
                m.trunc()
            }
        }
    };
    if d >= 0 {
        r / f
    } else {
        r * f
    }
}

struct Eval<'a> {
    book: &'a Workbook,
    cache: HashMap<Key, Value>,
    visiting: HashSet<Key>,
    extents: HashMap<usize, (u32, u32)>,
    /// How deep the calculation is (cells and formula steps).
    depth: u32,
    /// `depth` at which references to formula cells are set aside (DEFER_DEPTH).
    defer: u32,
    /// The formula cells being calculated, outermost first.
    path: Vec<Key>,
    /// Set while unwinding so that `deferred` (the path then, and the cell it reached)
    /// can be calculated first.
    blocked: bool,
    deferred: Option<(Vec<Key>, Key)>,
    /// Work left in this recalculation (BUDGET).
    fuel: u64,
    /// Text bytes held by calculated results.
    kept: usize,
    today: f64,
    now: f64,
    rng: u64,
}

impl<'a> Eval<'a> {
    fn new(book: &'a Workbook) -> Self {
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(7);
        Eval {
            book,
            cache: HashMap::new(),
            visiting: HashSet::new(),
            extents: HashMap::new(),
            depth: 0,
            defer: DEFER_DEPTH,
            path: Vec::new(),
            blocked: false,
            deferred: None,
            fuel: BUDGET,
            kept: 0,
            today: format::today_serial(),
            now: format::now_serial(),
            rng: seed | 1,
        }
    }

    fn charge(&mut self, work: u64) {
        self.fuel = self.fuel.saturating_sub(work);
    }

    /// True when the current formula can't finish: the budget is spent, or the
    /// calculation is unwinding to work out a deeper cell first.
    fn halted(&self) -> bool {
        self.blocked || self.fuel == 0
    }

    /// Calculates one formula cell without deep recursion. A reference that would go
    /// deeper than `defer` unwinds back here; the cells it passed through wait on
    /// `pending` (still marked as being calculated, so cycles are found exactly as a
    /// straight recursive calculation finds them) and are worked out again once the
    /// deeper cell has its value.
    fn settle(&mut self, root: Key) {
        let mut pending = vec![root];
        while let Some(&k) = pending.last() {
            if self.cache.contains_key(&k) {
                pending.pop();
                continue;
            }
            self.visiting.remove(&k);
            self.cell(k.0, k.1, k.2);
            match self.deferred.take() {
                None => {
                    pending.pop();
                }
                Some((path, next)) => {
                    self.blocked = false;
                    pending.extend_from_slice(&path[1..]);
                    pending.push(next);
                }
            }
        }
    }

    fn random(&mut self) -> f64 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        (self.rng >> 11) as f64 / (1u64 << 53) as f64
    }

    fn cell(&mut self, s: usize, r: u32, c: u32) -> Value {
        let k = (s, r, c);
        self.charge(1);
        if let Some(v) = self.cache.get(&k) {
            let v = v.clone();
            self.charge(text_work(&v));
            return v;
        }
        let book = self.book;
        let Some(cell) = book.sheets.get(s).and_then(|sh| sh.cells.get(&(r, c))) else { return Value::Empty };
        let Some(expr) = cell.formula.as_ref().and_then(|f| f.expr.as_ref().filter(|_| f.supported)) else {
            self.charge(text_work(&cell.value));
            return cell.value.clone();
        };
        if self.blocked {
            return Value::Empty;
        }
        if self.visiting.contains(&k) {
            return Value::Err(ErrKind::Circ);
        }
        if self.fuel == 0 {
            self.cache.insert(k, Value::Err(ErrKind::Num));
            return Value::Err(ErrKind::Num);
        }
        if self.depth >= self.defer && !self.path.is_empty() {
            self.blocked = true;
            self.deferred = Some((self.path.clone(), k));
            return Value::Empty;
        }
        self.visiting.insert(k);
        self.path.push(k);
        self.depth += 1;
        let at = At { s, r, c };
        let arg = self.eval(expr, at);
        let v = match self.scalar(arg, at) {
            Value::Empty => Value::Num(0.0),
            Value::Num(n) => num(n),
            v => v,
        };
        self.depth -= 1;
        self.path.pop();
        if self.blocked {
            // Left marked as being calculated; `settle` comes back to it.
            return Value::Empty;
        }
        let v = self.keep(v);
        self.visiting.remove(&k);
        self.cache.insert(k, v.clone());
        v
    }

    /// A finished result: text over Excel's limit is #VALUE!, and every result is #NUM!
    /// once the budget for work or for kept text is spent.
    fn keep(&mut self, v: Value) -> Value {
        if self.fuel == 0 {
            return Value::Err(ErrKind::Num);
        }
        if let Value::Str(s) = &v {
            if too_long(s) {
                return Value::Err(ErrKind::Value);
            }
            self.kept += s.len();
            if self.kept > TEXT_KEPT {
                self.fuel = 0;
                return Value::Err(ErrKind::Num);
            }
        }
        v
    }

    /// Text a function or & made: #VALUE! past Excel's 32,767 characters.
    fn text_out(&mut self, s: String) -> Value {
        self.charge(s.len() as u64 / 64);
        if too_long(&s) {
            Value::Err(ErrKind::Value)
        } else {
            Value::Str(s)
        }
    }

    fn sheet_of(&self, name: &Option<String>, at: At) -> Option<usize> {
        match name {
            None => Some(at.s),
            Some(n) => self.book.sheet_index(n),
        }
    }

    fn extent(&mut self, s: usize) -> (u32, u32) {
        let book = self.book;
        *self.extents.entry(s).or_insert_with(|| book.sheets.get(s).map(|sh| sh.extent()).unwrap_or((0, 0)))
    }

    fn clamp(&mut self, s: usize, rect: Rect) -> Option<Rect> {
        let (er, ec) = self.extent(s);
        if er == 0 || ec == 0 || rect.r1 >= er || rect.c1 >= ec {
            return None;
        }
        Some(Rect { r2: rect.r2.min(er - 1), c2: rect.c2.min(ec - 1), ..rect })
    }

    fn eval(&mut self, e: &Expr, at: At) -> Arg {
        if self.halted() {
            return Arg::V(Value::Empty);
        }
        self.charge(1);
        self.depth += 1;
        let arg = match e {
            Expr::Num(n) => Arg::V(Value::Num(*n)),
            Expr::Str(s) => Arg::V(Value::Str(s.clone())),
            Expr::Bool(b) => Arg::V(Value::Bool(*b)),
            Expr::Err(x) => Arg::V(Value::Err(*x)),
            Expr::Missing => Arg::V(Value::Empty),
            Expr::Name(_) => Arg::V(Value::Err(ErrKind::Name)),
            Expr::Cell { sheet, row, col } => match self.sheet_of(sheet, at) {
                Some(s) => Arg::A(s, Rect::cell(*row, *col)),
                None => Arg::V(Value::Err(ErrKind::Ref)),
            },
            Expr::Area { sheet, rect } => match self.sheet_of(sheet, at) {
                Some(s) => Arg::A(s, *rect),
                None => Arg::V(Value::Err(ErrKind::Ref)),
            },
            Expr::Array(rows) => Arg::Arr(rows.iter().map(|r| r.iter().map(|x| self.value(x, at)).collect()).collect()),
            Expr::Neg(x) => Arg::V(match self.number(x, at) {
                Ok(n) => num(-n),
                Err(e) => Value::Err(e),
            }),
            Expr::Pct(x) => Arg::V(match self.number(x, at) {
                Ok(n) => num(n / 100.0),
                Err(e) => Value::Err(e),
            }),
            Expr::Bin(..) => Arg::V(self.chain(e, at)),
            Expr::Call(name, args) => match self.call(name, args, at) {
                Ok(a) => a,
                Err(e) => Arg::V(Value::Err(e)),
            },
        };
        self.depth -= 1;
        arg
    }

    fn scalar(&mut self, arg: Arg, at: At) -> Value {
        match arg {
            Arg::V(v) => v,
            Arg::Arr(rows) => rows.into_iter().next().and_then(|r| r.into_iter().next()).unwrap_or(Value::Empty),
            Arg::A(s, r) => {
                if r.r1 == r.r2 && r.c1 == r.c2 {
                    self.cell(s, r.r1, r.c1)
                } else if r.c1 == r.c2 && (r.r1..=r.r2).contains(&at.r) {
                    self.cell(s, at.r, r.c1)
                } else if r.r1 == r.r2 && (r.c1..=r.c2).contains(&at.c) {
                    self.cell(s, r.r1, at.c)
                } else {
                    Value::Err(ErrKind::Value)
                }
            }
        }
    }

    fn value(&mut self, e: &Expr, at: At) -> Value {
        let a = self.eval(e, at);
        self.scalar(a, at)
    }
    fn number(&mut self, e: &Expr, at: At) -> R<f64> {
        num_of(&self.value(e, at))
    }
    fn text(&mut self, e: &Expr, at: At) -> R<String> {
        text_of(&self.value(e, at))
    }
    fn boolean(&mut self, e: &Expr, at: At) -> R<bool> {
        bool_of(&self.value(e, at))
    }
    fn opt_number(&mut self, args: &[Expr], i: usize, default: f64, at: At) -> R<f64> {
        match args.get(i) {
            None | Some(Expr::Missing) => Ok(default),
            Some(e) => self.number(e, at),
        }
    }

    /// A run of operators like 1+2+3 nests to the left; it is worked through in a loop
    /// (same order as before: leftmost operand first) so a long flat formula can't
    /// exhaust the stack.
    fn chain(&mut self, e: &Expr, at: At) -> Value {
        let mut rest = Vec::new();
        let mut first = e;
        while let Expr::Bin(op, a, b) = first {
            rest.push((*op, &**b));
            first = a;
        }
        let mut x = self.value(first, at);
        for &(op, b) in rest.iter().rev() {
            if self.halted() {
                break;
            }
            let y = self.value(b, at);
            x = self.binary(op, x, y);
        }
        x
    }

    fn binary(&mut self, op: Op, x: Value, y: Value) -> Value {
        if let Value::Err(e) = x {
            return Value::Err(e);
        }
        if let Value::Err(e) = y {
            return Value::Err(e);
        }
        match op {
            Op::Cat => match (text_of(&x), text_of(&y)) {
                (Ok(p), Ok(q)) => self.text_out(p + &q),
                (Err(e), _) | (_, Err(e)) => Value::Err(e),
            },
            Op::Eq | Op::Ne | Op::Lt | Op::Le | Op::Gt | Op::Ge => {
                let o = compare(&x, &y);
                Value::Bool(match op {
                    Op::Eq => o == Ordering::Equal,
                    Op::Ne => o != Ordering::Equal,
                    Op::Lt => o == Ordering::Less,
                    Op::Le => o != Ordering::Greater,
                    Op::Gt => o == Ordering::Greater,
                    _ => o != Ordering::Less,
                })
            }
            _ => {
                let (p, q) = match (num_of(&x), num_of(&y)) {
                    (Ok(p), Ok(q)) => (p, q),
                    (Err(e), _) | (_, Err(e)) => return Value::Err(e),
                };
                match op {
                    Op::Add => num(p + q),
                    Op::Sub => num(p - q),
                    Op::Mul => num(p * q),
                    Op::Div if q == 0.0 => Value::Err(ErrKind::Div0),
                    Op::Div => num(p / q),
                    _ if p == 0.0 && q == 0.0 => Value::Err(ErrKind::Num),
                    _ if p == 0.0 && q < 0.0 => Value::Err(ErrKind::Div0),
                    _ => num(p.powf(q)),
                }
            }
        }
    }

    // ------------------------------------------------------------ ranges

    /// Values of the cells that exist inside a block, row by row, with their positions.
    fn present(&mut self, s: usize, rect: Rect) -> Vec<(u32, u32, Value)> {
        let book = self.book;
        let Some(sheet) = book.sheets.get(s) else { return Vec::new() };
        // Work: one lookup per row of a narrow block, or a quarter per stored cell passed over.
        let mut scanned = 0;
        let keys: Vec<(u32, u32)> = if rect.height() <= 2048 && rect.width() < 16384 {
            scanned = rect.height() as u64 * 4;
            (rect.r1..=rect.r2).flat_map(|r| sheet.cells.range((r, rect.c1)..=(r, rect.c2)).map(|(k, _)| *k)).collect()
        } else {
            sheet.cells.range((rect.r1, rect.c1)..=(rect.r2, rect.c2)).map(|(k, _)| *k).inspect(|_| scanned += 1).filter(|k| (rect.c1..=rect.c2).contains(&k.1)).collect()
        };
        self.charge(scanned / 4);
        let mut out = Vec::with_capacity(keys.len());
        for (r, c) in keys {
            if self.halted() {
                break;
            }
            out.push((r, c, self.cell(s, r, c)));
        }
        out
    }

    fn flat(&mut self, arg: Arg) -> Vec<Value> {
        match arg {
            Arg::V(v) => vec![v],
            Arg::Arr(rows) => rows.into_iter().flatten().collect(),
            Arg::A(s, rect) => self.present(s, rect).into_iter().map(|x| x.2).collect(),
        }
    }

    /// A dense block (clamped to the used part of the sheet) plus its full size.
    fn grid(&mut self, arg: Arg) -> R<(Grid, usize, usize)> {
        match arg {
            Arg::V(v) => Ok((Grid { h: 1, w: 1, v: vec![v] }, 1, 1)),
            Arg::Arr(rows) => {
                let (h, w) = (rows.len(), rows.first().map(|r| r.len()).unwrap_or(0));
                Ok((Grid { h, w, v: rows.into_iter().flatten().collect() }, h, w))
            }
            Arg::A(s, rect) => {
                let (fh, fw) = (rect.height() as usize, rect.width() as usize);
                let Some(c) = self.clamp(s, rect) else { return Ok((Grid { h: 0, w: 0, v: Vec::new() }, fh, fw)) };
                if c.area() > MAX_BLOCK {
                    return Err(ErrKind::Num);
                }
                let (h, w) = (c.height() as usize, c.width() as usize);
                // The cells first, so no block is held while they are calculated.
                let cells = self.present(s, c);
                self.charge(c.area() / 16);
                if self.halted() {
                    return Ok((Grid { h: 0, w: 0, v: Vec::new() }, fh, fw));
                }
                let mut v = vec![Value::Empty; h * w];
                for (r, col, val) in cells {
                    v[(r - c.r1) as usize * w + (col - c.c1) as usize] = val;
                }
                Ok((Grid { h, w, v }, fh, fw))
            }
        }
    }

    /// Numbers for SUM-like functions: references contribute only their numbers;
    /// values typed into the formula are converted.
    fn numbers(&mut self, args: &[Expr], at: At) -> R<Vec<f64>> {
        let mut out = Vec::new();
        for a in args {
            if matches!(a, Expr::Missing) {
                continue;
            }
            match self.eval(a, at) {
                Arg::V(Value::Empty) => {}
                Arg::V(v) => out.push(num_of(&v)?),
                other => {
                    for v in self.flat(other) {
                        match v {
                            Value::Num(n) => out.push(n),
                            Value::Err(e) => return Err(e),
                            _ => {}
                        }
                    }
                }
            }
        }
        Ok(out)
    }

    /// Texts for CONCAT and TEXTJOIN. Once they pass Excel's text limit the rest are only
    /// checked for errors (the first error still wins) and the result is #VALUE!.
    fn texts(&mut self, args: &[Expr], at: At) -> R<Vec<String>> {
        let mut out = Vec::new();
        let mut chars = 0;
        for a in args {
            let arg = self.eval(a, at);
            for v in match arg {
                Arg::A(s, rect) => {
                    // Every position counts for TEXTJOIN's empty handling.
                    let Some(c) = self.clamp(s, rect) else { continue };
                    let (g, _, _) = self.grid(Arg::A(s, c))?;
                    g.v
                }
                other => self.flat(other),
            } {
                let t = text_of(&v)?;
                if chars <= MAX_TEXT {
                    chars += t.chars().count();
                    out.push(t);
                }
            }
        }
        if chars > MAX_TEXT {
            return Err(ErrKind::Value);
        }
        Ok(out)
    }

    fn area_of(&mut self, e: &Expr, at: At) -> R<(usize, Rect)> {
        match self.eval(e, at) {
            Arg::A(s, r) => Ok((s, r)),
            Arg::V(Value::Err(x)) => Err(x),
            _ => Err(ErrKind::Value),
        }
    }

    /// Positions (row, col offsets) in a criteria range that meet a condition.
    fn matching(&mut self, range: &Expr, crit: &Expr, at: At) -> R<(usize, Rect, Vec<(u32, u32)>)> {
        let (s, rect) = self.area_of(range, at)?;
        let cv = self.value(crit, at);
        let crit = Criteria::new(&cv);
        let mut hits = Vec::new();
        if crit.matches(&Value::Empty, &mut self.fuel) {
            if let Some(c) = self.clamp(s, rect) {
                if c.area() > MAX_BLOCK {
                    return Err(ErrKind::Num);
                }
                'rows: for r in c.r1..=c.r2 {
                    for col in c.c1..=c.c2 {
                        if self.halted() {
                            break 'rows;
                        }
                        let v = self.cell(s, r, col);
                        if crit.matches(&v, &mut self.fuel) {
                            hits.push((r - rect.r1, col - rect.c1));
                        }
                    }
                }
            }
        } else {
            for (r, col, v) in self.present(s, rect) {
                if crit.matches(&v, &mut self.fuel) {
                    hits.push((r - rect.r1, col - rect.c1));
                }
            }
        }
        Ok((s, rect, hits))
    }

    /// COUNTIF: the same count as `matching`, but blank positions are counted rather
    /// than listed one by one, so a criterion like "" over a huge block stays quick.
    fn count_matching(&mut self, range: &Expr, crit: &Expr, at: At) -> R<u64> {
        let (s, rect) = self.area_of(range, at)?;
        let cv = self.value(crit, at);
        let crit = Criteria::new(&cv);
        if !crit.matches(&Value::Empty, &mut self.fuel) {
            let cells = self.present(s, rect);
            return Ok(cells.iter().filter(|x| crit.matches(&x.2, &mut self.fuel)).count() as u64);
        }
        let Some(c) = self.clamp(s, rect) else { return Ok(0) };
        // Cells that don't exist are blank, and the criterion accepts blanks.
        let cells = self.present(s, c);
        let hits = cells.iter().filter(|x| crit.matches(&x.2, &mut self.fuel)).count() as u64;
        Ok(c.area() - cells.len() as u64 + hits)
    }

    /// Values at the offsets every condition pair (args from `first`) accepts.
    fn ifs(&mut self, target: Option<&Expr>, args: &[Expr], at: At) -> R<Vec<Value>> {
        if args.is_empty() || args.len() % 2 != 0 {
            return Err(ErrKind::Value);
        }
        let (_, base, mut hits) = self.matching(&args[0], &args[1], at)?;
        for pair in args[2..].chunks(2) {
            let (s, rect) = self.area_of(&pair[0], at)?;
            if rect.height() != base.height() || rect.width() != base.width() {
                return Err(ErrKind::Value);
            }
            let cv = self.value(&pair[1], at);
            let crit = Criteria::new(&cv);
            hits.retain(|&(i, j)| {
                let v = self.cell(s, rect.r1 + i, rect.c1 + j);
                crit.matches(&v, &mut self.fuel)
            });
        }
        let (s, rect) = match target {
            Some(t) => self.area_of(t, at)?,
            None => self.area_of(&args[0], at)?,
        };
        Ok(hits.into_iter().map(|(i, j)| self.cell(s, rect.r1 + i, rect.c1 + j)).collect())
    }

    // ------------------------------------------------------------ functions

    fn call(&mut self, name: &str, args: &[Expr], at: At) -> R<Arg> {
        let n = args.len();
        let need = |min: usize, max: usize| if n < min || n > max { Err(ErrKind::Value) } else { Ok(()) };
        let v = |x: Value| Ok(Arg::V(x));
        match name {
            // ---- math
            "SUM" => v(num(self.numbers(args, at)?.iter().sum())),
            "PRODUCT" => {
                let ns = self.numbers(args, at)?;
                v(num(if ns.is_empty() { 0.0 } else { ns.iter().product() }))
            }
            "SUMSQ" => v(num(self.numbers(args, at)?.iter().map(|x| x * x).sum())),
            "AVERAGE" => {
                let ns = self.numbers(args, at)?;
                if ns.is_empty() {
                    return Err(ErrKind::Div0);
                }
                v(num(ns.iter().sum::<f64>() / ns.len() as f64))
            }
            "MIN" | "MAX" => {
                let ns = self.numbers(args, at)?;
                let r = if name == "MIN" { ns.iter().cloned().fold(f64::INFINITY, f64::min) } else { ns.iter().cloned().fold(f64::NEG_INFINITY, f64::max) };
                v(num(if ns.is_empty() { 0.0 } else { r }))
            }
            "MEDIAN" => {
                let mut ns = self.numbers(args, at)?;
                if ns.is_empty() {
                    return Err(ErrKind::Num);
                }
                ns.sort_by(f64::total_cmp);
                let m = ns.len() / 2;
                v(num(if ns.len() % 2 == 1 { ns[m] } else { (ns[m - 1] + ns[m]) / 2.0 }))
            }
            "STDEV" | "STDEV.S" | "STDEVP" | "STDEV.P" | "VAR" | "VAR.S" | "VARP" | "VAR.P" => {
                let ns = self.numbers(args, at)?;
                let pop = name.ends_with('P');
                let k = if pop { ns.len() } else { ns.len().saturating_sub(1) };
                if k == 0 {
                    return Err(ErrKind::Div0);
                }
                let mean = ns.iter().sum::<f64>() / ns.len() as f64;
                let var = ns.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / k as f64;
                v(num(if name.starts_with("STDEV") { var.sqrt() } else { var }))
            }
            "LARGE" | "SMALL" => {
                need(2, 2)?;
                let mut ns = self.numbers(&args[..1], at)?;
                let k = self.number(&args[1], at)?.ceil();
                // Written so a NaN k is refused too (it compares false to everything).
                if !(k >= 1.0 && k <= ns.len() as f64) {
                    return Err(ErrKind::Num);
                }
                ns.sort_by(f64::total_cmp);
                if name == "LARGE" {
                    ns.reverse();
                }
                v(num(ns[k as usize - 1]))
            }
            "COUNT" => {
                let mut count = 0;
                for a in args {
                    if matches!(a, Expr::Missing) {
                        continue;
                    }
                    match self.eval(a, at) {
                        Arg::V(x) => count += (!matches!(x, Value::Empty | Value::Err(_)) && num_of(&x).is_ok()) as usize,
                        other => count += self.flat(other).iter().filter(|x| matches!(x, Value::Num(_))).count(),
                    }
                }
                v(Value::Num(count as f64))
            }
            "COUNTA" => {
                let mut count = 0;
                for a in args {
                    if matches!(a, Expr::Missing) {
                        continue;
                    }
                    match self.eval(a, at) {
                        Arg::V(x) => count += (!matches!(x, Value::Empty)) as usize,
                        other => count += self.flat(other).iter().filter(|x| !matches!(x, Value::Empty)).count(),
                    }
                }
                v(Value::Num(count as f64))
            }
            "COUNTBLANK" => {
                need(1, 1)?;
                let (s, rect) = self.area_of(&args[0], at)?;
                let filled = self.present(s, rect).iter().filter(|x| !blank(&x.2)).count() as u64;
                v(Value::Num((rect.area() - filled) as f64))
            }
            "COUNTIF" => {
                need(2, 2)?;
                v(Value::Num(self.count_matching(&args[0], &args[1], at)? as f64))
            }
            "COUNTIFS" => v(Value::Num(self.ifs(None, args, at)?.len() as f64)),
            "SUMIF" | "AVERAGEIF" => {
                need(2, 3)?;
                let (s, rect, hits) = self.matching(&args[0], &args[1], at)?;
                let (ts, trect) = match args.get(2) {
                    Some(e) if !matches!(e, Expr::Missing) => self.area_of(e, at)?,
                    _ => (s, rect),
                };
                let mut total = 0.0;
                let mut count = 0;
                for (i, j) in hits {
                    match self.cell(ts, trect.r1 + i, trect.c1 + j) {
                        Value::Num(x) => {
                            total += x;
                            count += 1;
                        }
                        Value::Err(e) => return Err(e),
                        _ => {}
                    }
                }
                if name == "AVERAGEIF" {
                    if count == 0 {
                        return Err(ErrKind::Div0);
                    }
                    return v(num(total / count as f64));
                }
                v(num(total))
            }
            "SUMIFS" | "AVERAGEIFS" | "MAXIFS" | "MINIFS" => {
                if n < 3 {
                    return Err(ErrKind::Value);
                }
                let vals = self.ifs(Some(&args[0]), &args[1..], at)?;
                let mut ns = Vec::new();
                for x in vals {
                    match x {
                        Value::Num(n) => ns.push(n),
                        Value::Err(e) => return Err(e),
                        _ => {}
                    }
                }
                v(num(match name {
                    "SUMIFS" => ns.iter().sum(),
                    "AVERAGEIFS" if ns.is_empty() => return Err(ErrKind::Div0),
                    "AVERAGEIFS" => ns.iter().sum::<f64>() / ns.len() as f64,
                    "MAXIFS" if ns.is_empty() => 0.0,
                    "MAXIFS" => ns.iter().cloned().fold(f64::NEG_INFINITY, f64::max),
                    _ if ns.is_empty() => 0.0,
                    _ => ns.iter().cloned().fold(f64::INFINITY, f64::min),
                }))
            }
            "SUMPRODUCT" => {
                if n == 0 {
                    return Err(ErrKind::Value);
                }
                let mut grids = Vec::new();
                let mut held = 0;
                for a in args {
                    let arg = self.eval(a, at);
                    let full = match &arg {
                        Arg::A(_, r) => (r.height() as usize, r.width() as usize),
                        Arg::Arr(rows) => (rows.len(), rows.first().map(|r| r.len()).unwrap_or(0)),
                        Arg::V(_) => (1, 1),
                    };
                    let (g, _, _) = self.grid(arg)?;
                    // All the blocks are held at once; together they get the one-block limit.
                    held += g.v.len() as u64;
                    if held > MAX_BLOCK {
                        return Err(ErrKind::Num);
                    }
                    grids.push((g, full));
                }
                let shape = grids[0].1;
                if grids.iter().any(|g| g.1 != shape) {
                    return Err(ErrKind::Value);
                }
                let (h, w) = grids.iter().fold((0, 0), |acc, g| (acc.0.max(g.0.h), acc.1.max(g.0.w)));
                self.charge((h * w) as u64 * grids.len() as u64 / 8);
                if self.halted() {
                    return Err(ErrKind::Num);
                }
                let mut total = 0.0;
                for i in 0..h {
                    for j in 0..w {
                        let mut p = 1.0;
                        for (g, _) in &grids {
                            match g.get(i, j) {
                                Value::Num(x) => p *= x,
                                Value::Err(e) => return Err(e),
                                _ => p = 0.0,
                            }
                        }
                        total += p;
                    }
                }
                v(num(total))
            }
            "SUBTOTAL" => {
                if n < 2 {
                    return Err(ErrKind::Value);
                }
                let code = self.number(&args[0], at)? as i64 % 100;
                let f = match code {
                    1 => "AVERAGE",
                    2 => "COUNT",
                    3 => "COUNTA",
                    4 => "MAX",
                    5 => "MIN",
                    6 => "PRODUCT",
                    7 => "STDEV",
                    8 => "STDEVP",
                    9 => "SUM",
                    10 => "VAR",
                    11 => "VARP",
                    _ => return Err(ErrKind::Value),
                };
                self.call(f, &args[1..], at)
            }
            "ABS" => {
                need(1, 1)?;
                v(num(self.number(&args[0], at)?.abs()))
            }
            "SIGN" => {
                need(1, 1)?;
                let x = self.number(&args[0], at)?;
                v(Value::Num(if x > 0.0 { 1.0 } else if x < 0.0 { -1.0 } else { 0.0 }))
            }
            "INT" => {
                need(1, 1)?;
                v(num(self.number(&args[0], at)?.floor()))
            }
            "TRUNC" => {
                need(1, 2)?;
                let x = self.number(&args[0], at)?;
                let d = self.opt_number(args, 1, 0.0, at)?;
                v(num(round_to(x, d, -1)))
            }
            "ROUND" | "ROUNDUP" | "ROUNDDOWN" => {
                need(2, 2)?;
                let x = self.number(&args[0], at)?;
                let d = self.number(&args[1], at)?;
                v(num(round_to(x, d, match name {
                    "ROUND" => 0,
                    "ROUNDUP" => 1,
                    _ => -1,
                })))
            }
            "MOD" => {
                need(2, 2)?;
                let x = self.number(&args[0], at)?;
                let d = self.number(&args[1], at)?;
                if d == 0.0 {
                    return Err(ErrKind::Div0);
                }
                v(num(x - d * (x / d).floor()))
            }
            "QUOTIENT" => {
                need(2, 2)?;
                let x = self.number(&args[0], at)?;
                let d = self.number(&args[1], at)?;
                if d == 0.0 {
                    return Err(ErrKind::Div0);
                }
                v(num((x / d).trunc()))
            }
            "POWER" => {
                need(2, 2)?;
                let x = self.number(&args[0], at)?;
                let p = self.number(&args[1], at)?;
                if x == 0.0 && p == 0.0 {
                    return Err(ErrKind::Num);
                }
                v(num(x.powf(p)))
            }
            "SQRT" => {
                need(1, 1)?;
                let x = self.number(&args[0], at)?;
                if x < 0.0 {
                    return Err(ErrKind::Num);
                }
                v(num(x.sqrt()))
            }
            "EXP" => {
                need(1, 1)?;
                v(num(self.number(&args[0], at)?.exp()))
            }
            "LN" | "LOG10" => {
                need(1, 1)?;
                let x = self.number(&args[0], at)?;
                if x <= 0.0 {
                    return Err(ErrKind::Num);
                }
                v(num(if name == "LN" { x.ln() } else { x.log10() }))
            }
            "LOG" => {
                need(1, 2)?;
                let x = self.number(&args[0], at)?;
                let b = self.opt_number(args, 1, 10.0, at)?;
                if x <= 0.0 || b <= 0.0 || b == 1.0 {
                    return Err(if b == 1.0 { ErrKind::Div0 } else { ErrKind::Num });
                }
                v(num(x.ln() / b.ln()))
            }
            "PI" => v(Value::Num(std::f64::consts::PI)),
            "RAND" => v(Value::Num(self.random())),
            "RANDBETWEEN" => {
                need(2, 2)?;
                let lo = self.number(&args[0], at)?.ceil();
                let hi = self.number(&args[1], at)?.floor();
                if lo > hi {
                    return Err(ErrKind::Num);
                }
                let r = self.random();
                v(Value::Num(lo + (r * (hi - lo + 1.0)).floor()))
            }
            "CEILING" | "FLOOR" | "CEILING.MATH" | "FLOOR.MATH" => {
                need(1, 3)?;
                let x = self.number(&args[0], at)?;
                let mut sig = self.opt_number(args, 1, 1.0, at)?;
                if name.ends_with(".MATH") {
                    sig = sig.abs();
                }
                if sig == 0.0 {
                    return v(Value::Num(0.0));
                }
                if x > 0.0 && sig < 0.0 {
                    return Err(ErrKind::Num);
                }
                let q = x / sig;
                let tol = (q.abs() * 1e-14).max(1e-12);
                // The quotient rounds up (CEILING) or down (FLOOR); a negative significance
                // flips the result back, so FLOOR(-2.5,-2) is -2 and CEILING(-2.5,-2) is -4.
                let r = if (q - q.round()).abs() < tol {
                    q.round()
                } else if name.starts_with("CEILING") {
                    q.ceil()
                } else {
                    q.floor()
                };
                v(num(r * sig))
            }
            "FACT" => {
                need(1, 1)?;
                let x = self.number(&args[0], at)?.trunc();
                if x < 0.0 || x > 170.0 {
                    return Err(ErrKind::Num);
                }
                v(num((1..=x as u64).map(|k| k as f64).product()))
            }
            "ISEVEN" | "ISODD" => {
                need(1, 1)?;
                let x = self.number(&args[0], at)?.trunc() as i64;
                v(Value::Bool((x % 2 == 0) == (name == "ISEVEN")))
            }

            // ---- logical
            "TRUE" => v(Value::Bool(true)),
            "FALSE" => v(Value::Bool(false)),
            "IF" => {
                need(1, 3)?;
                let c = self.boolean(&args[0], at)?;
                match (c, args.get(1), args.get(2)) {
                    (true, Some(e), _) => Ok(self.eval(e, at)),
                    (true, None, _) => v(Value::Bool(true)),
                    (false, _, Some(e)) => Ok(self.eval(e, at)),
                    (false, _, None) => v(Value::Bool(false)),
                }
            }
            "IFS" => {
                if n == 0 || n % 2 != 0 {
                    return Err(ErrKind::Value);
                }
                for pair in args.chunks(2) {
                    if self.boolean(&pair[0], at)? {
                        return Ok(self.eval(&pair[1], at));
                    }
                }
                Err(ErrKind::Na)
            }
            "SWITCH" => {
                if n < 3 {
                    return Err(ErrKind::Value);
                }
                let x = self.value(&args[0], at);
                if let Value::Err(e) = x {
                    return Err(e);
                }
                let rest = &args[1..];
                for pair in rest.chunks(2) {
                    if pair.len() == 1 {
                        return Ok(self.eval(&pair[0], at));
                    }
                    let c = self.value(&pair[0], at);
                    self.charge(text_work(&x) + text_work(&c));
                    if compare(&x, &c) == Ordering::Equal && rank(&x) == rank(&c) {
                        return Ok(self.eval(&pair[1], at));
                    }
                }
                Err(ErrKind::Na)
            }
            "IFERROR" | "IFNA" => {
                need(2, 2)?;
                let x = self.value(&args[0], at);
                match x {
                    Value::Err(e) if name == "IFERROR" || e == ErrKind::Na => Ok(self.eval(&args[1], at)),
                    x => v(x),
                }
            }
            "AND" | "OR" | "XOR" => {
                let mut vals = Vec::new();
                for a in args {
                    match self.eval(a, at) {
                        Arg::V(x) => {
                            if !matches!(x, Value::Empty) {
                                vals.push(bool_of(&x)?);
                            }
                        }
                        other => {
                            for x in self.flat(other) {
                                match x {
                                    Value::Bool(b) => vals.push(b),
                                    Value::Num(n) => vals.push(n != 0.0),
                                    Value::Err(e) => return Err(e),
                                    _ => {}
                                }
                            }
                        }
                    }
                }
                if vals.is_empty() {
                    return Err(ErrKind::Value);
                }
                v(Value::Bool(match name {
                    "AND" => vals.iter().all(|b| *b),
                    "OR" => vals.iter().any(|b| *b),
                    _ => vals.iter().filter(|b| **b).count() % 2 == 1,
                }))
            }
            "NOT" => {
                need(1, 1)?;
                v(Value::Bool(!self.boolean(&args[0], at)?))
            }
            "CHOOSE" => {
                if n < 2 {
                    return Err(ErrKind::Value);
                }
                let i = self.number(&args[0], at)?.trunc() as usize;
                if i < 1 || i >= n {
                    return Err(ErrKind::Value);
                }
                Ok(self.eval(&args[i], at))
            }

            // ---- information
            "ISBLANK" | "ISNUMBER" | "ISTEXT" | "ISLOGICAL" | "ISERROR" | "ISERR" | "ISNA" => {
                need(1, 1)?;
                let x = self.value(&args[0], at);
                v(Value::Bool(match name {
                    "ISBLANK" => matches!(x, Value::Empty),
                    "ISNUMBER" => matches!(x, Value::Num(_)),
                    "ISTEXT" => matches!(x, Value::Str(_)),
                    "ISLOGICAL" => matches!(x, Value::Bool(_)),
                    "ISERROR" => matches!(x, Value::Err(_)),
                    "ISERR" => matches!(x, Value::Err(e) if e != ErrKind::Na),
                    _ => matches!(x, Value::Err(ErrKind::Na)),
                }))
            }
            "NA" => Err(ErrKind::Na),
            "ROW" | "COLUMN" => {
                need(0, 1)?;
                let pos = match args.first() {
                    None | Some(Expr::Missing) => (at.r, at.c),
                    Some(e) => {
                        let (_, r) = self.area_of(e, at)?;
                        (r.r1, r.c1)
                    }
                };
                v(Value::Num(if name == "ROW" { pos.0 } else { pos.1 } as f64 + 1.0))
            }
            "ROWS" | "COLUMNS" => {
                need(1, 1)?;
                let (h, w) = match self.eval(&args[0], at) {
                    Arg::A(_, r) => (r.height() as usize, r.width() as usize),
                    Arg::Arr(rows) => (rows.len(), rows.first().map(|r| r.len()).unwrap_or(0)),
                    Arg::V(Value::Err(e)) => return Err(e),
                    Arg::V(_) => (1, 1),
                };
                v(Value::Num(if name == "ROWS" { h } else { w } as f64))
            }

            // ---- lookup
            "VLOOKUP" | "HLOOKUP" => {
                need(3, 4)?;
                let x = self.value(&args[0], at);
                if let Value::Err(e) = x {
                    return Err(e);
                }
                let table = self.eval(&args[1], at);
                let idx = self.number(&args[2], at)?.trunc();
                let approx = match args.get(3) {
                    None | Some(Expr::Missing) => true,
                    Some(e) => self.boolean(e, at)?,
                };
                let (g, fh, fw) = self.grid(table)?;
                let vertical = name == "VLOOKUP";
                let (len, width) = if vertical { (g.h, fw) } else { (g.w, fh) };
                if idx < 1.0 {
                    return Err(ErrKind::Value);
                }
                if idx as usize > width {
                    return Err(ErrKind::Ref);
                }
                let key = |i: usize| if vertical { g.get(i, 0) } else { g.get(0, i) };
                let mut found = None;
                if approx {
                    for i in 0..len {
                        let k = key(i);
                        self.charge(1 + text_work(&k) + text_work(&x));
                        if self.halted() {
                            break;
                        }
                        if rank(&k) != rank(&x) || matches!(k, Value::Empty) {
                            continue;
                        }
                        if compare(&k, &x) == Ordering::Greater {
                            break;
                        }
                        found = Some(i);
                    }
                } else {
                    found = (0..len).find(|&i| self.fuel == 0 || lookup_eq(&key(i), &x, true, &mut self.fuel));
                }
                let i = found.ok_or(ErrKind::Na)?;
                let k = idx as usize - 1;
                v(if vertical { g.get(i, k) } else { g.get(k, i) })
            }
            "MATCH" => {
                need(2, 3)?;
                let x = self.value(&args[0], at);
                if let Value::Err(e) = x {
                    return Err(e);
                }
                let arr = self.eval(&args[1], at);
                let kind = self.opt_number(args, 2, 1.0, at)?;
                let (g, fh, fw) = self.grid(arr)?;
                if fh > 1 && fw > 1 {
                    return Err(ErrKind::Na);
                }
                let items: Vec<Value> = g.v;
                let mut found = None;
                if kind == 0.0 {
                    found = items.iter().position(|k| self.fuel == 0 || lookup_eq(k, &x, true, &mut self.fuel));
                } else {
                    for (i, k) in items.iter().enumerate() {
                        self.charge(1 + text_work(k) + text_work(&x));
                        if self.halted() {
                            break;
                        }
                        if rank(k) != rank(&x) || matches!(k, Value::Empty) {
                            continue;
                        }
                        let o = compare(k, &x);
                        if (kind > 0.0 && o == Ordering::Greater) || (kind < 0.0 && o == Ordering::Less) {
                            break;
                        }
                        found = Some(i);
                    }
                }
                v(Value::Num(found.ok_or(ErrKind::Na)? as f64 + 1.0))
            }
            "XLOOKUP" => {
                need(3, 6)?;
                let x = self.value(&args[0], at);
                if let Value::Err(e) = x {
                    return Err(e);
                }
                let look = self.eval(&args[1], at);
                let look_dims = match &look {
                    Arg::A(_, r) => (r.height() as usize, r.width() as usize),
                    _ => (0, 0),
                };
                let mode = self.opt_number(args, 4, 0.0, at)? as i64;
                let search = self.opt_number(args, 5, 1.0, at)? as i64;
                let (g, fh, fw) = self.grid(look)?;
                if fh > 1 && fw > 1 {
                    return Err(ErrKind::Value);
                }
                let items = g.v;
                let order: Vec<usize> = if search < 0 { (0..items.len()).rev().collect() } else { (0..items.len()).collect() };
                let mut found = order.iter().copied().find(|&i| self.fuel == 0 || lookup_eq(&items[i], &x, mode == 2, &mut self.fuel));
                if found.is_none() && (mode == -1 || mode == 1) {
                    let mut best: Option<usize> = None;
                    for &i in &order {
                        let k = &items[i];
                        self.charge(1 + 2 * text_work(k) + text_work(&x) + best.map_or(0, |b| text_work(&items[b])));
                        if self.halted() {
                            break;
                        }
                        if rank(k) != rank(&x) || matches!(k, Value::Empty) {
                            continue;
                        }
                        let o = compare(k, &x);
                        let ok = (mode == -1 && o == Ordering::Less) || (mode == 1 && o == Ordering::Greater);
                        if ok && best.map_or(true, |b| {
                            let ob = compare(k, &items[b]);
                            (mode == -1 && ob == Ordering::Greater) || (mode == 1 && ob == Ordering::Less)
                        }) {
                            best = Some(i);
                        }
                    }
                    found = best;
                }
                let Some(i) = found else {
                    return match args.get(3) {
                        Some(e) if !matches!(e, Expr::Missing) => Ok(self.eval(e, at)),
                        _ => Err(ErrKind::Na),
                    };
                };
                match self.eval(&args[2], at) {
                    Arg::A(s, r) => {
                        let vertical = look_dims.1 == 1 && look_dims.0 > 1 || fw == 1 && fh > 1;
                        let rect = if vertical {
                            Rect { r1: r.r1 + i as u32, r2: r.r1 + i as u32, ..r }
                        } else {
                            Rect { c1: r.c1 + i as u32, c2: r.c1 + i as u32, ..r }
                        };
                        Ok(Arg::A(s, rect))
                    }
                    other => {
                        let (rg, _, _) = self.grid(other)?;
                        v(if rg.w == 1 { rg.get(i, 0) } else { rg.get(0, i) })
                    }
                }
            }
            "INDEX" => {
                need(2, 3)?;
                let arr = self.eval(&args[0], at);
                let row = self.number(&args[1], at)?.trunc();
                let col = self.opt_number(args, 2, 0.0, at)?.trunc();
                if row < 0.0 || col < 0.0 {
                    return Err(ErrKind::Value);
                }
                let (row, col) = (row as u32, col as u32);
                match arr {
                    Arg::A(s, r) => {
                        // A one-row range indexed by a single number counts along the row.
                        let (row, col) = if n == 2 && r.height() == 1 { (1, row) } else { (row, col.max(if r.width() == 1 { 1 } else { col })) };
                        if row > r.height() || col > r.width() {
                            return Err(ErrKind::Ref);
                        }
                        let rows = if row == 0 { (r.r1, r.r2) } else { (r.r1 + row - 1, r.r1 + row - 1) };
                        let cols = if col == 0 { (r.c1, r.c2) } else { (r.c1 + col - 1, r.c1 + col - 1) };
                        Ok(Arg::A(s, Rect::new(rows.0, cols.0, rows.1, cols.1)))
                    }
                    other => {
                        let (g, _, _) = self.grid(other)?;
                        let (i, j) = if g.h == 1 && n == 2 { (0, row.max(1) - 1) } else { (row.max(1) - 1, col.max(1) - 1) };
                        if i as usize >= g.h || j as usize >= g.w {
                            return Err(ErrKind::Ref);
                        }
                        v(g.get(i as usize, j as usize))
                    }
                }
            }

            // ---- text
            "LEN" => {
                need(1, 1)?;
                v(Value::Num(self.text(&args[0], at)?.chars().count() as f64))
            }
            "UPPER" | "LOWER" | "TRIM" | "PROPER" => {
                need(1, 1)?;
                let t = self.text(&args[0], at)?;
                let s = match name {
                    "UPPER" => t.to_uppercase(),
                    "LOWER" => t.to_lowercase(),
                    "TRIM" => t.split(' ').filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" "),
                    _ => {
                        let mut out = String::new();
                        let mut prev_letter = false;
                        for ch in t.chars() {
                            if ch.is_alphabetic() {
                                if prev_letter {
                                    out.extend(ch.to_lowercase());
                                } else {
                                    out.extend(ch.to_uppercase());
                                }
                                prev_letter = true;
                            } else {
                                out.push(ch);
                                prev_letter = false;
                            }
                        }
                        out
                    }
                };
                v(self.text_out(s))
            }
            "LEFT" | "RIGHT" => {
                need(1, 2)?;
                let t: Vec<char> = self.text(&args[0], at)?.chars().collect();
                let k = self.opt_number(args, 1, 1.0, at)?;
                if k < 0.0 {
                    return Err(ErrKind::Value);
                }
                let k = (k as usize).min(t.len());
                v(self.text_out(if name == "LEFT" { t[..k].iter().collect() } else { t[t.len() - k..].iter().collect() }))
            }
            "MID" => {
                need(3, 3)?;
                let t: Vec<char> = self.text(&args[0], at)?.chars().collect();
                let start = self.number(&args[1], at)?.trunc();
                let k = self.number(&args[2], at)?.trunc();
                if start < 1.0 || k < 0.0 {
                    return Err(ErrKind::Value);
                }
                let s = (start as usize - 1).min(t.len());
                let e = s.saturating_add(k as usize).min(t.len());
                v(self.text_out(t[s..e].iter().collect()))
            }
            "FIND" | "SEARCH" => {
                need(2, 3)?;
                let needle = self.text(&args[0], at)?;
                let hay = self.text(&args[1], at)?;
                let start = self.opt_number(args, 2, 1.0, at)?.trunc();
                let hay_chars: Vec<char> = hay.chars().collect();
                if start < 1.0 || start as usize > hay_chars.len() + 1 {
                    return Err(ErrKind::Value);
                }
                let from = start as usize - 1;
                let pos = if name == "FIND" {
                    let tail: String = hay_chars[from..].iter().collect();
                    tail.find(&needle).map(|b| tail[..b].chars().count())
                } else {
                    let pat = needle.to_lowercase();
                    let fuel = &mut self.fuel;
                    // Each try costs fuel; with none left the search stops (the formula
                    // becomes #NUM!).
                    (0..=hay_chars.len() - from).find(|&k| {
                        if *fuel == 0 {
                            return true;
                        }
                        let tail: String = hay_chars[from + k..].iter().collect();
                        *fuel = fuel.saturating_sub(1 + tail.len() as u64 / 8);
                        if has_wildcard(&pat) {
                            (0..=tail.chars().count()).any(|len| {
                                *fuel = fuel.saturating_sub(1 + len as u64 / 8);
                                *fuel == 0 || wildcard(&tail.chars().take(len).collect::<String>(), &pat, fuel)
                            })
                        } else {
                            tail.to_lowercase().starts_with(&pat)
                        }
                    })
                };
                v(Value::Num((pos.ok_or(ErrKind::Value)? + from + 1) as f64))
            }
            "SUBSTITUTE" => {
                need(3, 4)?;
                let t = self.text(&args[0], at)?;
                let old = self.text(&args[1], at)?;
                let new = self.text(&args[2], at)?;
                if old.is_empty() {
                    return v(self.text_out(t));
                }
                match args.get(3) {
                    None | Some(Expr::Missing) => {
                        // Measured before it is built: every match may add 32,767 characters.
                        let hits = t.matches(&old).count();
                        let rest = t.chars().count() - hits * old.chars().count();
                        match hits.checked_mul(new.chars().count()).and_then(|x| x.checked_add(rest)) {
                            Some(len) if len <= MAX_TEXT => v(self.text_out(t.replace(&old, &new))),
                            _ => Err(ErrKind::Value),
                        }
                    }
                    Some(e) => {
                        let k = self.number(e, at)?.trunc();
                        if k < 1.0 {
                            return Err(ErrKind::Value);
                        }
                        match t.match_indices(&old).nth(k as usize - 1) {
                            Some((i, _)) => v(self.text_out(format!("{}{}{}", &t[..i], new, &t[i + old.len()..]))),
                            None => v(self.text_out(t)),
                        }
                    }
                }
            }
            "REPLACE" => {
                need(4, 4)?;
                let t: Vec<char> = self.text(&args[0], at)?.chars().collect();
                let start = self.number(&args[1], at)?.trunc();
                let k = self.number(&args[2], at)?.trunc();
                let new = self.text(&args[3], at)?;
                if start < 1.0 || k < 0.0 {
                    return Err(ErrKind::Value);
                }
                let s = (start as usize - 1).min(t.len());
                let e = s.saturating_add(k as usize).min(t.len());
                v(self.text_out(format!("{}{}{}", t[..s].iter().collect::<String>(), new, t[e..].iter().collect::<String>())))
            }
            "CONCATENATE" => {
                let mut out = String::new();
                let mut chars = 0;
                for a in args {
                    let t = self.text(a, at)?;
                    // Past the limit the rest are only checked for errors.
                    if chars <= MAX_TEXT {
                        chars += t.chars().count();
                        out.push_str(&t);
                    }
                }
                if chars > MAX_TEXT {
                    return Err(ErrKind::Value);
                }
                v(self.text_out(out))
            }
            "CONCAT" => {
                let s = self.texts(args, at)?.concat();
                v(self.text_out(s))
            }
            "TEXTJOIN" => {
                if n < 3 {
                    return Err(ErrKind::Value);
                }
                let delim = self.text(&args[0], at)?;
                let skip = self.boolean(&args[1], at)?;
                let parts: Vec<String> = self.texts(&args[2..], at)?.into_iter().filter(|t| !(skip && t.is_empty())).collect();
                // Measured before it is built: a long delimiter between many empty parts.
                let gaps = parts.len().saturating_sub(1);
                match gaps.checked_mul(delim.chars().count()).and_then(|x| x.checked_add(parts.iter().map(|t| t.chars().count()).sum())) {
                    Some(len) if len <= MAX_TEXT => v(self.text_out(parts.join(&delim))),
                    _ => Err(ErrKind::Value),
                }
            }
            "REPT" => {
                need(2, 2)?;
                let t = self.text(&args[0], at)?;
                let k = self.number(&args[1], at)?.trunc();
                if k < 0.0 {
                    return Err(ErrKind::Value);
                }
                // Checked, so a huge count can't wrap around and slip past the limit.
                match t.chars().count().checked_mul(k as usize) {
                    Some(len) if len <= MAX_TEXT => v(self.text_out(t.repeat(k as usize))),
                    _ => Err(ErrKind::Value),
                }
            }
            "EXACT" => {
                need(2, 2)?;
                let a = self.text(&args[0], at)?;
                let b = self.text(&args[1], at)?;
                v(Value::Bool(a == b))
            }
            "CHAR" => {
                need(1, 1)?;
                let k = self.number(&args[0], at)?.trunc();
                if !(1.0..=255.0).contains(&k) {
                    return Err(ErrKind::Value);
                }
                v(Value::Str(char::from_u32(k as u32).map(String::from).unwrap_or_default()))
            }
            "CODE" => {
                need(1, 1)?;
                let t = self.text(&args[0], at)?;
                v(Value::Num(t.chars().next().ok_or(ErrKind::Value)? as u32 as f64))
            }
            "TEXT" => {
                need(2, 2)?;
                let x = self.value(&args[0], at);
                let f = self.text(&args[1], at)?;
                let x = match x {
                    Value::Str(s) => match format::parse_number(&s) {
                        Some((n, _)) => Value::Num(n),
                        None => return v(self.text_out(s)),
                    },
                    Value::Empty => Value::Num(0.0),
                    Value::Err(e) => return Err(e),
                    other => other,
                };
                let s = format::format_value(&x, &f);
                v(self.text_out(s))
            }
            "VALUE" => {
                need(1, 1)?;
                match self.value(&args[0], at) {
                    Value::Num(n) => v(Value::Num(n)),
                    Value::Empty => v(Value::Num(0.0)),
                    Value::Str(s) => v(Value::Num(format::parse_number(&s).ok_or(ErrKind::Value)?.0)),
                    Value::Err(e) => Err(e),
                    Value::Bool(_) => Err(ErrKind::Value),
                }
            }

            // ---- dates and times
            "TODAY" => v(Value::Num(self.today)),
            "NOW" => v(Value::Num(self.now)),
            "DATE" => {
                need(3, 3)?;
                let y = self.number(&args[0], at)?.trunc() as i64;
                let m = self.number(&args[1], at)?.trunc() as i64;
                let d = self.number(&args[2], at)?.trunc() as i64;
                v(Value::Num(format::serial_from_ymd(y, m, d).ok_or(ErrKind::Num)?))
            }
            "TIME" => {
                need(3, 3)?;
                let h = self.number(&args[0], at)?.trunc();
                let m = self.number(&args[1], at)?.trunc();
                let s = self.number(&args[2], at)?.trunc();
                let secs = h * 3600.0 + m * 60.0 + s;
                if secs < 0.0 {
                    return Err(ErrKind::Num);
                }
                v(num((secs / 86_400.0).fract()))
            }
            "DATEVALUE" => {
                need(1, 1)?;
                let t = self.text(&args[0], at)?;
                v(Value::Num(format::parse_number(&t).ok_or(ErrKind::Value)?.0.floor()))
            }
            "YEAR" | "MONTH" | "DAY" => {
                need(1, 1)?;
                let s = self.number(&args[0], at)?;
                if s < 0.0 {
                    return Err(ErrKind::Num);
                }
                let (y, m, d) = format::ymd_from_serial(s);
                v(Value::Num(match name {
                    "YEAR" => y as f64,
                    "MONTH" => m as f64,
                    _ => d as f64,
                }))
            }
            "HOUR" | "MINUTE" | "SECOND" => {
                need(1, 1)?;
                let s = self.number(&args[0], at)?;
                if s < 0.0 {
                    return Err(ErrKind::Num);
                }
                let secs = (s.fract() * 86_400.0).round() as i64 % 86_400;
                v(Value::Num(match name {
                    "HOUR" => secs / 3600,
                    "MINUTE" => secs / 60 % 60,
                    _ => secs % 60,
                } as f64))
            }
            "WEEKDAY" => {
                need(1, 2)?;
                let s = self.number(&args[0], at)?;
                let kind = self.opt_number(args, 1, 1.0, at)? as i64;
                let wd = format::weekday(s) as i64; // 0 = Sunday
                v(Value::Num(match kind {
                    1 => wd + 1,
                    2 => (wd + 6) % 7 + 1,
                    3 => (wd + 6) % 7,
                    _ => return Err(ErrKind::Num),
                } as f64))
            }
            "EDATE" | "EOMONTH" => {
                need(2, 2)?;
                let s = self.number(&args[0], at)?;
                let months = self.number(&args[1], at)?.trunc() as i64;
                if s < 0.0 {
                    return Err(ErrKind::Num);
                }
                let (y, m, d) = format::ymd_from_serial(s);
                let total = y * 12 + (m as i64 - 1) + months;
                let (ny, nm) = (total.div_euclid(12), (total.rem_euclid(12) + 1) as u32);
                let last = format::days_in_month(ny, nm);
                let day = if name == "EOMONTH" { last } else { d.min(last) };
                v(Value::Num(format::serial_from_ymd(ny, nm as i64, day as i64).ok_or(ErrKind::Num)?))
            }
            "DAYS" => {
                need(2, 2)?;
                let e = self.number(&args[0], at)?;
                let s = self.number(&args[1], at)?;
                v(num(e.floor() - s.floor()))
            }
            "DATEDIF" => {
                need(3, 3)?;
                let s = self.number(&args[0], at)?.floor();
                let e = self.number(&args[1], at)?.floor();
                let unit = self.text(&args[2], at)?.to_ascii_uppercase();
                if s > e {
                    return Err(ErrKind::Num);
                }
                let (y1, m1, d1) = format::ymd_from_serial(s);
                let (y2, m2, d2) = format::ymd_from_serial(e);
                let mut months = (y2 - y1) * 12 + m2 as i64 - m1 as i64;
                if d2 < d1 {
                    months -= 1;
                }
                v(Value::Num(match unit.as_str() {
                    "D" => e - s,
                    "M" => months as f64,
                    "Y" => (months / 12) as f64,
                    "YM" => (months % 12) as f64,
                    "MD" => {
                        if d2 >= d1 {
                            (d2 - d1) as f64
                        } else {
                            let (py, pm) = if m2 == 1 { (y2 - 1, 12) } else { (y2, m2 - 1) };
                            (format::days_in_month(py, pm) as i64 - d1 as i64 + d2 as i64).max(0) as f64
                        }
                    }
                    "YD" => {
                        let anniversary = format::serial_from_ymd(if (m2, d2) >= (m1, d1) { y2 } else { y2 - 1 }, m1 as i64, d1 as i64).unwrap_or(s);
                        e - anniversary
                    }
                    _ => return Err(ErrKind::Num),
                }))
            }
            "NETWORKDAYS" => {
                need(2, 2)?;
                let a = self.number(&args[0], at)?.floor();
                let b = self.number(&args[1], at)?.floor();
                let (lo, hi, sign) = if a <= b { (a, b, 1.0) } else { (b, a, -1.0) };
                if hi - lo > 1_000_000.0 {
                    return Err(ErrKind::Num);
                }
                self.charge((hi - lo) as u64 / 8);
                if self.halted() {
                    return Err(ErrKind::Num);
                }
                let mut count = 0.0;
                let mut d = lo;
                while d <= hi {
                    if !matches!(format::weekday(d), 0 | 6) {
                        count += 1.0;
                    }
                    d += 1.0;
                }
                v(Value::Num(count * sign))
            }

            // ---- financial
            "PMT" | "FV" | "PV" => {
                need(3, 5)?;
                let rate = self.number(&args[0], at)?;
                let nper = self.number(&args[1], at)?;
                let third = self.number(&args[2], at)?;
                let fourth = self.opt_number(args, 3, 0.0, at)?;
                let kind = if self.opt_number(args, 4, 0.0, at)? != 0.0 { 1.0 } else { 0.0 };
                let g = (1.0 + rate).powf(nper);
                v(num(match name {
                    "PMT" => {
                        let (pv, fv) = (third, fourth);
                        if rate == 0.0 {
                            -(pv + fv) / nper
                        } else {
                            -(rate * (fv + pv * g)) / ((1.0 + rate * kind) * (g - 1.0))
                        }
                    }
                    "FV" => {
                        let (pmt, pv) = (third, fourth);
                        if rate == 0.0 {
                            -(pv + pmt * nper)
                        } else {
                            -(pv * g + pmt * (1.0 + rate * kind) * (g - 1.0) / rate)
                        }
                    }
                    _ => {
                        let (pmt, fv) = (third, fourth);
                        if rate == 0.0 {
                            -(fv + pmt * nper)
                        } else {
                            -(fv + pmt * (1.0 + rate * kind) * (g - 1.0) / rate) / g
                        }
                    }
                }))
            }
            "NPV" => {
                if n < 2 {
                    return Err(ErrKind::Value);
                }
                let rate = self.number(&args[0], at)?;
                let flows = self.numbers(&args[1..], at)?;
                v(num(flows.iter().enumerate().map(|(i, x)| x / (1.0 + rate).powi(i as i32 + 1)).sum()))
            }
            _ => Err(ErrKind::Name),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::model::{Value, Workbook};

    fn book(cells: &[(u32, u32, &str)]) -> Workbook {
        let mut b = Workbook::new();
        let mut tx = b.begin(0);
        for (r, c, t) in cells {
            b.set_input(&mut tx, *r, *c, t).unwrap();
        }
        super::recalc(&mut b);
        b
    }

    fn at(b: &Workbook, r: u32, c: u32) -> Value {
        b.sheets[0].cells.get(&(r, c)).map(|c| c.value.clone()).unwrap_or_default()
    }

    /// However a non-finite number gets into a cell, sorting and ranking must not panic on it.
    #[test]
    fn sorting_functions_survive_a_non_finite_cell() {
        let mut b = book(&[(0, 0, "1"), (1, 0, "2"), (2, 0, "3"), (0, 1, "=MEDIAN(A1:A3)"), (1, 1, "=LARGE(A1:A3,A1)"), (2, 1, "=SMALL(A1:A3,2)")]);
        b.sheets[0].cells.get_mut(&(0, 0)).unwrap().value = Value::Num(f64::NAN);
        super::recalc(&mut b);
        assert!(matches!(at(&b, 1, 1), Value::Err(_)), "{:?}", at(&b, 1, 1));
    }

    #[test]
    fn functions_are_sorted_for_lookup() {
        assert!(super::FUNCTIONS.windows(2).all(|w| w[0].0 < w[1].0));
    }

    #[test]
    fn arithmetic_and_references() {
        let b = book(&[(0, 0, "2"), (1, 0, "3"), (2, 0, "=A1*A2+1"), (3, 0, "=-A1^2"), (4, 0, "=A1/0"), (5, 0, "=\"x\"&A1"), (6, 0, "=A3>A2")]);
        assert_eq!(at(&b, 2, 0), Value::Num(7.0));
        assert_eq!(at(&b, 3, 0), Value::Num(4.0));
        assert_eq!(at(&b, 4, 0), Value::Err(super::ErrKind::Div0));
        assert_eq!(at(&b, 5, 0), Value::Str("x2".into()));
        assert_eq!(at(&b, 6, 0), Value::Bool(true));
    }

    #[test]
    fn aggregates_and_conditions() {
        let b = book(&[
            (0, 0, "1"),
            (1, 0, "2"),
            (2, 0, "x"),
            (3, 0, "4"),
            (0, 1, "=SUM(A:A)"),
            (1, 1, "=AVERAGE(A1:A4)"),
            (2, 1, "=COUNT(A1:A4)"),
            (3, 1, "=COUNTA(A1:A4)"),
            (4, 1, "=COUNTIF(A1:A4,\">1\")"),
            (5, 1, "=SUMIF(A1:A4,\"<>2\")"),
            (6, 1, "=IF(A1=1,\"yes\",\"no\")"),
            (7, 1, "=IFERROR(1/0,\"bad\")"),
            (8, 1, "=ROUND(2.675,2)"),
            (9, 1, "=COUNTBLANK(A1:A6)"),
            (10, 1, "=SUMPRODUCT(A1:A2,A1:A2)"),
            (11, 1, "=MAX(A1:A4)-MIN(A1:A4)"),
        ]);
        assert_eq!(at(&b, 0, 1), Value::Num(7.0));
        assert_eq!(at(&b, 1, 1), Value::Num(7.0 / 3.0));
        assert_eq!(at(&b, 2, 1), Value::Num(3.0));
        assert_eq!(at(&b, 3, 1), Value::Num(4.0));
        assert_eq!(at(&b, 4, 1), Value::Num(2.0));
        assert_eq!(at(&b, 5, 1), Value::Num(5.0));
        assert_eq!(at(&b, 6, 1), Value::Str("yes".into()));
        assert_eq!(at(&b, 7, 1), Value::Str("bad".into()));
        assert_eq!(at(&b, 8, 1), Value::Num(2.68));
        assert_eq!(at(&b, 9, 1), Value::Num(2.0));
        assert_eq!(at(&b, 10, 1), Value::Num(5.0));
        assert_eq!(at(&b, 11, 1), Value::Num(3.0));
    }

    #[test]
    fn lookups() {
        let b = book(&[
            (0, 0, "apple"),
            (0, 1, "3"),
            (1, 0, "banana"),
            (1, 1, "5"),
            (2, 0, "cherry"),
            (2, 1, "7"),
            (0, 3, "=VLOOKUP(\"banana\",A1:B3,2,FALSE)"),
            (1, 3, "=MATCH(\"cherry\",A1:A3,0)"),
            (2, 3, "=INDEX(A1:B3,3,2)"),
            (3, 3, "=XLOOKUP(\"ch*\",A1:A3,B1:B3,\"none\",2)"),
            (4, 3, "=VLOOKUP(\"kiwi\",A1:B3,2,FALSE)"),
            (5, 3, "=SUM(INDEX(A1:B3,0,2))"),
            (6, 3, "=VLOOKUP(6,B1:B3,1)"),
            (7, 3, "=XLOOKUP(\"kiwi\",A1:A3,B1:B3,\"none\")"),
        ]);
        assert_eq!(at(&b, 0, 3), Value::Num(5.0));
        assert_eq!(at(&b, 1, 3), Value::Num(3.0));
        assert_eq!(at(&b, 2, 3), Value::Num(7.0));
        assert_eq!(at(&b, 3, 3), Value::Num(7.0));
        assert_eq!(at(&b, 4, 3), Value::Err(super::ErrKind::Na));
        assert_eq!(at(&b, 5, 3), Value::Num(15.0));
        assert_eq!(at(&b, 6, 3), Value::Num(5.0));
        assert_eq!(at(&b, 7, 3), Value::Str("none".into()));
    }

    #[test]
    fn text_and_dates() {
        let b = book(&[
            (0, 0, "  Hello   World "),
            (1, 0, "=TRIM(A1)"),
            (2, 0, "=UPPER(LEFT(A2,5))"),
            (3, 0, "=TEXTJOIN(\"-\",TRUE,\"a\",\"\",\"b\")"),
            (4, 0, "=TEXT(1234.5,\"#,##0.00\")"),
            (5, 0, "=DATE(2026,10,21)"),
            (6, 0, "=YEAR(A6)&\"/\"&MONTH(A6)"),
            (7, 0, "=EOMONTH(A6,1)-A6"),
            (8, 0, "=WEEKDAY(A6)"),
            (9, 0, "=SUBSTITUTE(\"a-b-c\",\"-\",\"+\",2)"),
            (10, 0, "=PROPER(\"hello wORLD\")"),
            (11, 0, "=DATEDIF(DATE(2020,1,15),DATE(2026,10,21),\"Y\")"),
            (12, 0, "=FIND(\"o\",\"Hello\")"),
        ]);
        assert_eq!(at(&b, 1, 0), Value::Str("Hello World".into()));
        assert_eq!(at(&b, 2, 0), Value::Str("HELLO".into()));
        assert_eq!(at(&b, 3, 0), Value::Str("a-b".into()));
        assert_eq!(at(&b, 4, 0), Value::Str("1,234.50".into()));
        assert_eq!(at(&b, 5, 0), Value::Num(46316.0));
        assert_eq!(at(&b, 6, 0), Value::Str("2026/10".into()));
        assert_eq!(at(&b, 7, 0), Value::Num(40.0));
        assert_eq!(at(&b, 8, 0), Value::Num(4.0));
        assert_eq!(at(&b, 9, 0), Value::Str("a-b+c".into()));
        assert_eq!(at(&b, 10, 0), Value::Str("Hello World".into()));
        assert_eq!(at(&b, 11, 0), Value::Num(6.0));
        assert_eq!(at(&b, 12, 0), Value::Num(5.0));
    }

    #[test]
    fn cycles_and_unknown_functions() {
        let b = book(&[(0, 0, "=B1"), (0, 1, "=A1"), (1, 0, "=FOO(1)"), (2, 0, "=A1+1")]);
        assert_eq!(at(&b, 0, 0), Value::Err(super::ErrKind::Circ));
        assert_eq!(at(&b, 1, 0), Value::Err(super::ErrKind::Name));
        assert_eq!(at(&b, 2, 0), Value::Err(super::ErrKind::Circ));
    }

    #[test]
    fn long_chains_do_not_overflow() {
        let mut b = Workbook::new();
        let mut tx = b.begin(0);
        b.set_input(&mut tx, 0, 0, "1").unwrap();
        for r in 1..5000 {
            b.set_input(&mut tx, r, 0, &format!("=A{}+1", r)).unwrap();
        }
        super::recalc(&mut b);
        assert_eq!(at(&b, 4999, 0), Value::Num(5000.0));
    }

    fn on_stack<T: Send + 'static>(mb: usize, f: impl FnOnce() -> T + Send + 'static) -> T {
        std::thread::Builder::new().stack_size(mb << 20).spawn(f).unwrap().join().unwrap()
    }

    #[test]
    fn forward_chains_calculate_on_a_small_stack() {
        // A1 = A2+1, A2 = A3+1, …: worked out from A1 this used to recurse once per cell,
        // overflowing the 8 MiB main-thread stack near 19,000 cells (a file opened from the
        // command line). Past 20,000 cells it gave #CIRC!. Unoptimised test builds use
        // stack frames many times larger, so they get more room for the same depth.
        let mb = if cfg!(debug_assertions) { 64 } else { 8 };
        let (a1, a2) = on_stack(mb, || {
            let n = 60_000;
            let mut b = Workbook::new();
            let mut tx = b.begin(0);
            for r in 0..n - 1 {
                b.set_input(&mut tx, r, 0, &format!("=A{}+1", r + 2)).unwrap();
                b.set_input(&mut tx, r, 1, &format!("=SUM(B{}:B{})+IF(A{}>0,1,0)", r + 2, r + 2, r + 1)).unwrap();
            }
            b.set_input(&mut tx, n - 1, 0, "1").unwrap();
            super::recalc(&mut b);
            (at(&b, 0, 0), at(&b, 0, 1))
        });
        assert_eq!(a1, Value::Num(60_000.0));
        assert_eq!(a2, Value::Num(59_999.0));
    }

    #[test]
    fn setting_cells_aside_changes_no_result() {
        // Small random books full of chains, ranges and cycles, calculated with references
        // set aside at every depth: the results match a plain recursive calculation.
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut rnd = move |n: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % n
        };
        for _ in 0..400 {
            let mut cells = Vec::new();
            for r in 0..6u32 {
                for c in 0..3u32 {
                    let kind = rnd(12);
                    let mut a = || crate::formula::a1(rnd(6) as u32, rnd(3) as u32);
                    let text = match kind {
                        0 => String::new(),
                        1 | 2 => rnd(9).to_string(),
                        3 => "x".into(),
                        4 => format!("={}+1", a()),
                        5 => format!("=SUM({}:{})", a(), a()),
                        6 => format!("=IFERROR({},-1)", a()),
                        7 => format!("=IF({}>3,{},{})", a(), a(), a()),
                        8 => format!("=COUNTIF({}:{},\">2\")+ISERROR({})", a(), a(), a()),
                        9 => format!("={}&{}", a(), a()),
                        10 => format!("=VLOOKUP({},{}:{},1,FALSE)", a(), a(), a()),
                        _ => format!("=MAX({},{})*2-{}", a(), a(), a()),
                    };
                    if !text.is_empty() {
                        cells.push((r, c, text));
                    }
                }
            }
            let mut want = None;
            for defer in [u32::MAX, 1, 2, 3, 5, 8] {
                let mut b = Workbook::new();
                let mut tx = b.begin(0);
                for (r, c, t) in &cells {
                    b.set_input(&mut tx, *r, *c, t).unwrap();
                }
                super::recalc_with(&mut b, super::BUDGET, defer);
                let got: Vec<Value> = cells.iter().map(|(r, c, _)| at(&b, *r, *c)).collect();
                match &want {
                    None => want = Some(got),
                    Some(w) => assert_eq!(&got, w, "set aside at depth {defer}: {cells:?}"),
                }
            }
        }
    }

    #[test]
    fn text_results_stop_at_excels_limit() {
        let mut cells = vec![(0, 0, "x".to_string())];
        for r in 1..26u32 {
            // Each cell doubles the one above: 2^25 characters by A26 without a limit.
            cells.push((r, 0, format!("=A{r}&A{r}")));
        }
        let more = [
            "=REPT(\"ab\",9223372036854775808)",
            "=LEN(REPT(\"ab\",16383))",
            "=REPT(\"ab\",16384)",
            "=LEN(\"a\"&REPT(\"b\",32766))",
            "=\"a\"&REPT(\"b\",32766)&\"c\"",
            "=SUBSTITUTE(REPT(\"x\",30000),\"x\",REPT(\"y\",30000))",
            "=TEXTJOIN(REPT(\"-\",30000),FALSE,B1:B5)",
            "=CONCATENATE(REPT(\"a\",20000),REPT(\"b\",20000))",
            "=CONCAT(REPT(\"a\",20000),REPT(\"b\",20000),1/0)",
            "=UPPER(REPT(\"ß\",20000))",
            "=MID(\"abc\",2,1E+300)",
            "=REPLACE(\"abc\",2,1E+300,\"x\")",
            "=LEN(SUBSTITUTE(\"a-b-c\",\"-\",REPT(\"=\",100)))",
        ];
        for (i, f) in more.iter().enumerate() {
            cells.push((i as u32, 2, f.to_string()));
        }
        let cells: Vec<(u32, u32, &str)> = cells.iter().map(|(r, c, t)| (*r, *c, t.as_str())).collect();
        let b = book(&cells);
        let value = Value::Err(super::ErrKind::Value);
        assert!(matches!(at(&b, 14, 0), Value::Str(s) if s.len() == 16_384));
        assert_eq!(at(&b, 15, 0), value);
        assert_eq!(at(&b, 25, 0), value);
        let want = [
            value.clone(),
            Value::Num(32_766.0),
            value.clone(),
            Value::Num(32_767.0),
            value.clone(),
            value.clone(),
            value.clone(),
            value.clone(),
            Value::Err(super::ErrKind::Div0),
            value.clone(),
            Value::Str("bc".into()),
            Value::Str("ax".into()),
            Value::Num(203.0),
        ];
        for (i, w) in want.iter().enumerate() {
            assert_eq!(&at(&b, i as u32, 2), w, "{}", more[i]);
        }
    }

    #[test]
    fn criteria_over_a_whole_sheet_stay_quick() {
        // One cell in the far corner makes the used block the whole sheet: 17 billion
        // positions, which COUNTIF used to visit one by one (hours) and SUMIF to list.
        let b = book(&[
            (1_048_575, 16_383, "x"),
            (0, 0, "=COUNTIF(A1:XFD1048576,\"\")"),
            (1, 0, "=SUMIF(A1:XFD1048576,\"\",A1:XFD1048576)"),
            (2, 0, "=COUNTIF(B1:B10,\"<>\")+COUNTIF(B1:B10,\"\")"),
            (3, 0, "=COUNTIFS(A1:XFD1048576,\"\")"),
        ]);
        assert_eq!(at(&b, 0, 0), Value::Num(17_179_869_184.0 - 5.0));
        assert_eq!(at(&b, 1, 0), Value::Err(super::ErrKind::Num));
        assert_eq!(at(&b, 2, 0), Value::Num(10.0));
        assert_eq!(at(&b, 3, 0), Value::Err(super::ErrKind::Num));
    }

    #[test]
    fn the_work_budget_ends_with_num() {
        // This search would take practically forever. With the budget spent it stops:
        // cells worked out before keep their values, the rest show #NUM!.
        let mut b = Workbook::new();
        let mut tx = b.begin(0);
        b.set_input(&mut tx, 0, 0, "=1+1").unwrap();
        b.set_input(&mut tx, 1, 0, "=SEARCH(\"*a*a*a*a*b\",REPT(\"a\",30000))").unwrap();
        b.set_input(&mut tx, 2, 0, "=A1*2").unwrap();
        b.set_input(&mut tx, 3, 0, "=COUNTIF(A1:A3,\"*a*a*a*a*b\")").unwrap();
        super::recalc_with(&mut b, 2_000_000, super::DEFER_DEPTH);
        assert_eq!(at(&b, 0, 0), Value::Num(2.0));
        assert_eq!(at(&b, 1, 0), Value::Err(super::ErrKind::Num));
        assert_eq!(at(&b, 2, 0), Value::Err(super::ErrKind::Num));
        assert_eq!(at(&b, 3, 0), Value::Err(super::ErrKind::Num));
        // Searches of a normal size are unaffected.
        let b = book(&[(0, 0, "=1+1"), (1, 0, "=A1*2"), (2, 0, "=SEARCH(\"a*b\",\"xxaxxbxx\")")]);
        assert_eq!(at(&b, 1, 0), Value::Num(4.0));
        assert_eq!(at(&b, 2, 0), Value::Num(3.0));
    }

    #[test]
    fn too_long_or_deep_formulas_are_refused() {
        let mut b = Workbook::new();
        let mut tx = b.begin(0);
        let err = b.set_input(&mut tx, 0, 0, &format!("=1{}", "+1".repeat(5_000))).unwrap_err();
        assert!(err.contains("8,192"), "{err}");
        let err = b.set_input(&mut tx, 0, 0, &format!("={}1{}", "(".repeat(65), ")".repeat(65))).unwrap_err();
        assert!(err.contains("64 levels"), "{err}");
        // The deepest formula Excel's limits allow still calculates.
        let worst = format!("={}1=1&1+1*1^1{}", "1=1&1+1*1^SUM(".repeat(64), ")".repeat(64));
        b.set_input(&mut tx, 0, 0, &worst).unwrap();
        let b = on_stack(64, move || {
            let mut b = b;
            super::recalc(&mut b);
            b
        });
        assert_eq!(at(&b, 0, 0), Value::Bool(false));
    }
}

/// AXX_LO_DIR=dir cargo test lo_crosscheck -- --ignored
/// Writes formulas without saved results so another spreadsheet must calculate them;
/// ours go to ours.txt for comparison.
#[cfg(test)]
#[test]
#[ignore]
fn lo_crosscheck() {
    use crate::model::Workbook;
    let Some(dir) = std::env::var_os("AXX_LO_DIR").map(std::path::PathBuf::from) else { return };
    let data = [
        ["Name", "Qty", "Price", "Date", "Group"],
        ["apple", "3", "1.25", "2026-01-15", "fruit"],
        ["banana", "12", "0.5", "2026-02-28", "fruit"],
        ["carrot", "7", "0.8", "2025-12-31", "veg"],
        ["daikon", "", "2.75", "2024-02-29", "veg"],
        ["eggplant", "5", "3.1", "2026-10-21", "veg"],
        ["fig", "9", "4.4", "2023-07-04", "fruit"],
    ];
    let formulas = [
        "SUM(B2:B7)", "AVERAGE(B2:B7)", "COUNT(B2:B7)", "COUNTA(A1:E7)", "COUNTBLANK(B2:B7)", "MAX(C2:C7)", "MIN(C2:C7)",
        "MEDIAN(C2:C7)", "PRODUCT(B2:B4)", "SUMPRODUCT(B2:B7,C2:C7)", "SUMIF(E2:E7,\"fruit\",B2:B7)", "SUMIFS(B2:B7,E2:E7,\"veg\",C2:C7,\">1\")",
        "COUNTIF(A2:A7,\"*an*\")", "COUNTIFS(E2:E7,\"fruit\",B2:B7,\">=5\")", "AVERAGEIF(E2:E7,\"veg\",C2:C7)", "AVERAGEIFS(C2:C7,E2:E7,\"fruit\")",
        "MAXIFS(C2:C7,E2:E7,\"veg\")", "MINIFS(B2:B7,E2:E7,\"fruit\")", "VLOOKUP(\"carrot\",A2:C7,3,FALSE)", "VLOOKUP(\"c\",A2:C7,2,TRUE)",
        "HLOOKUP(\"Price\",A1:E7,3,FALSE)", "MATCH(\"fig\",A2:A7,0)", "MATCH(4,B2:B7,1)", "INDEX(A1:E7,4,1)", "INDEX(C2:C7,5)",
        "IFERROR(VLOOKUP(\"kiwi\",A2:C7,2,FALSE),\"none\")", "IFNA(MATCH(\"x\",A2:A7,0),-1)", "STDEV(C2:C7)", "STDEVP(C2:C7)", "VAR(C2:C7)",
        "VARP(C2:C7)", "LARGE(C2:C7,2)", "SMALL(B2:B7,2)", "SUBTOTAL(9,B2:B7)", "SUBTOTAL(1,C2:C7)", "ROUND(2.675,2)", "ROUND(-1234.5678,-2)",
        "ROUNDUP(3.14159,3)", "ROUNDDOWN(-3.14159,1)", "INT(-2.5)", "TRUNC(-2.5)", "MOD(-7,3)", "MOD(7,-3)", "QUOTIENT(-7,2)", "POWER(2,10)",
        "SQRT(2)", "EXP(1)", "LN(10)", "LOG(8,2)", "LOG10(1000)", "ABS(-4)", "SIGN(-0.5)", "CEILING(2.31,0.05)", "FLOOR(-2.5,-2)", "FACT(10)",
        "PI()*2", "2^-2", "-2^2", "10/4", "1/0", "\"a\"&1.5&TRUE", "5>\"a\"", "\"b\">\"A\"", "TRUE+1", "\"3\"*2", "AND(B2>1,C2<2)", "OR(B5>1,FALSE)",
        "XOR(TRUE,TRUE,TRUE)", "NOT(0)", "IF(B5=\"\",\"blank\",\"value\")", "IFS(B3>10,\"big\",B3>5,\"mid\")", "SWITCH(E4,\"fruit\",1,\"veg\",2,0)",
        "CHOOSE(2,\"x\",\"y\",\"z\")", "LEN(A6)", "UPPER(A2)&LOWER(\"ABC\")", "PROPER(\"the QUICK brown\")", "TRIM(\"  a   b  \")", "LEFT(A6,3)",
        "RIGHT(A6,5)", "MID(A6,3,4)", "FIND(\"p\",A6)", "SEARCH(\"P\",A6)", "SUBSTITUTE(\"a-b-c-d\",\"-\",\"/\")", "SUBSTITUTE(\"a-b-c-d\",\"-\",\"/\",3)",
        "REPLACE(\"abcdef\",2,3,\"X\")", "REPT(\"ab\",3)", "EXACT(\"a\",\"A\")", "CONCATENATE(A2,\"-\",B2)", "TEXTJOIN(\",\",TRUE,A2:A4,\"\",\"z\")",
        "CONCAT(A2:A3)", "TEXT(1234.567,\"#,##0.00\")", "TEXT(0.256,\"0.0%\")", "TEXT(D2,\"yyyy-mm-dd\")", "TEXT(D2,\"dddd mmm d\")", "VALUE(\"1,234.5\")",
        "CODE(\"A\")", "CHAR(66)", "DATE(2026,14,35)", "YEAR(D3)", "MONTH(D3)", "DAY(D5)", "WEEKDAY(D6)", "WEEKDAY(D6,2)", "EDATE(D3,1)", "EOMONTH(D3,-1)",
        "DAYS(D6,D2)", "DATEDIF(D7,D6,\"M\")", "DATEDIF(D7,D6,\"YD\")", "NETWORKDAYS(D2,D3)", "TIME(25,30,0)", "HOUR(0.75)", "MINUTE(0.7604)",
        "DATEVALUE(\"2026-03-01\")", "PMT(0.05/12,360,250000)", "FV(0.04,10,-100,-1000)", "PV(0.06,20,-500)", "NPV(0.1,-1000,300,400,500)",
        "ROWS(A1:C9)", "COLUMNS(A1:C9)", "ROW(C5)", "COLUMN(D1)", "ISBLANK(B5)", "ISNUMBER(B2)", "ISTEXT(A2)", "ISERROR(1/0)", "ISNA(NA())",
        "ISEVEN(4)", "ISODD(4)", "XLOOKUP(\"fig\",A2:A7,C2:C7)", "XLOOKUP(8,B2:B7,A2:A7,\"?\",1)", "XLOOKUP(8,B2:B7,A2:A7,\"?\",-1)",
        "SUMSQ(1,2,3)", "SUM(B:B)", "COUNTIF(B2:B7,\"\")", "COUNTIF(C2:C7,\">=\"&C3)", "INDEX(B2:C7,MATCH(\"fig\",A2:A7,0),2)",
    ];
    let mut b = Workbook::new();
    let mut tx = b.begin(0);
    for (r, row) in data.iter().enumerate() {
        for (c, v) in row.iter().enumerate() {
            if !v.is_empty() {
                b.set_input(&mut tx, r as u32, c as u32, v).unwrap();
            }
        }
    }
    for (i, f) in formulas.iter().enumerate() {
        b.set_input(&mut tx, i as u32, 7, &format!("={f}")).unwrap();
    }
    recalc(&mut b);
    let ours: Vec<String> = (0..formulas.len())
        .map(|i| {
            let c = &b.sheets[0].cells[&(i as u32, 7)];
            let v = match &c.value {
                Value::Num(n) => format!("{:.9}", n).trim_end_matches('0').trim_end_matches('.').to_string(),
                Value::Bool(x) => if *x { "TRUE".into() } else { "FALSE".into() },
                Value::Err(e) => e.text().into(),
                Value::Str(s) => s.clone(),
                Value::Empty => String::new(),
            };
            format!("{}\t{}", formulas[i], v)
        })
        .collect();
    std::fs::write(dir.join("ours.txt"), ours.join("\n") + "\n").unwrap();
    for cell in b.sheets[0].cells.values_mut() {
        if cell.is_formula() {
            cell.value = Value::Empty;
        }
    }
    crate::xlsx::write(&b, &dir.join("check.xlsx")).unwrap();
}
