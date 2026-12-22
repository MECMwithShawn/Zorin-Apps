//! Formula text: tokens, the expression tree, and reference rewriting
//! (copy/fill offsets, inserted or deleted rows and columns, renamed or deleted sheets).
use crate::model::{ErrKind, Rect, MAX_COLS, MAX_ROWS};

#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    Num(f64),
    Str(String),
    Ident(String),
    Sheet(String),
    Cell(CellRef),
    Err(ErrKind),
    Op(&'static str),
    LParen,
    RParen,
    Comma,
    Colon,
    LBrace,
    RBrace,
    Semi,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CellRef {
    pub col: u32,
    pub row: u32,
    pub abs_c: bool,
    pub abs_r: bool,
}

#[derive(Clone, Debug)]
pub struct Token {
    pub tok: Tok,
    pub start: usize,
    pub end: usize,
}

pub fn col_name(mut c: u32) -> String {
    let mut s = Vec::new();
    loop {
        s.push(b'A' + (c % 26) as u8);
        if c < 26 {
            break;
        }
        c = c / 26 - 1;
    }
    s.reverse();
    String::from_utf8(s).unwrap()
}

pub fn col_index(letters: &str) -> Option<u32> {
    if letters.is_empty() || letters.len() > 3 || !letters.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    let mut n: u32 = 0;
    for b in letters.bytes() {
        n = n * 26 + (b.to_ascii_uppercase() - b'A') as u32 + 1;
    }
    (n >= 1 && n <= MAX_COLS).then(|| n - 1)
}

pub fn a1(row: u32, col: u32) -> String {
    format!("{}{}", col_name(col), row + 1)
}

pub fn rect_a1(r: &Rect) -> String {
    if r.r1 == r.r2 && r.c1 == r.c2 {
        a1(r.r1, r.c1)
    } else {
        format!("{}:{}", a1(r.r1, r.c1), a1(r.r2, r.c2))
    }
}

/// "B7" or "$B$7" (also "A1:C3") → a rectangle.
pub fn parse_a1(text: &str) -> Option<Rect> {
    let text = text.trim();
    let (a, b) = text.split_once(':').unwrap_or((text, text));
    let a = parse_cell_word(a.trim())?;
    let b = parse_cell_word(b.trim())?;
    Some(Rect::new(a.row, a.col, b.row, b.col))
}

fn parse_cell_word(w: &str) -> Option<CellRef> {
    let b = w.as_bytes();
    let mut i = 0;
    let abs_c = b.first() == Some(&b'$');
    if abs_c {
        i += 1;
    }
    let ls = i;
    while i < b.len() && b[i].is_ascii_alphabetic() {
        i += 1;
    }
    let col = col_index(&w[ls..i])?;
    let abs_r = b.get(i) == Some(&b'$');
    if abs_r {
        i += 1;
    }
    let ds = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    if i != b.len() || ds == i || i - ds > 7 {
        return None;
    }
    let row: u32 = w[ds..i].parse().ok()?;
    (1..=MAX_ROWS).contains(&row).then(|| CellRef { col, row: row - 1, abs_c, abs_r })
}

/// "$C" in "$C:$E"
fn col_word(w: &str) -> Option<(u32, bool)> {
    let (abs, rest) = match w.strip_prefix('$') {
        Some(r) => (true, r),
        None => (false, w),
    };
    col_index(rest).map(|c| (c, abs))
}

/// "$3" in "$3:$5"
fn row_word(w: &str) -> Option<(u32, bool)> {
    let (abs, rest) = match w.strip_prefix('$') {
        Some(r) => (true, r),
        None => (false, w),
    };
    if rest.is_empty() || rest.len() > 7 || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let r: u32 = rest.parse().ok()?;
    (1..=MAX_ROWS).contains(&r).then(|| (r - 1, abs))
}

fn ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_' || c == '\\' || c == '$'
}
fn ident_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '.' | '$' | '\\' | '?')
}

pub fn lex(src: &str) -> Result<Vec<Token>, String> {
    let mut out = Vec::new();
    let chars: Vec<(usize, char)> = src.char_indices().collect();
    let at = |k: usize| chars.get(k).map(|x| x.1);
    let pos = |k: usize| chars.get(k).map(|x| x.0).unwrap_or(src.len());
    let mut k = 0;
    while k < chars.len() {
        let (start, ch) = chars[k];
        let push = |out: &mut Vec<Token>, tok: Tok, end_k: usize| out.push(Token { tok, start, end: pos(end_k) });
        match ch {
            ' ' | '\t' | '\n' | '\r' => k += 1,
            '"' => {
                let mut s = String::new();
                k += 1;
                loop {
                    match at(k) {
                        None => return Err("a text value is missing its closing quote".into()),
                        Some('"') if at(k + 1) == Some('"') => {
                            s.push('"');
                            k += 2;
                        }
                        Some('"') => {
                            k += 1;
                            break;
                        }
                        Some(c) => {
                            s.push(c);
                            k += 1;
                        }
                    }
                }
                push(&mut out, Tok::Str(s), k);
            }
            '\'' => {
                let mut s = String::new();
                k += 1;
                loop {
                    match at(k) {
                        None => return Err("a sheet name is missing its closing quote".into()),
                        Some('\'') if at(k + 1) == Some('\'') => {
                            s.push('\'');
                            k += 2;
                        }
                        Some('\'') => {
                            k += 1;
                            break;
                        }
                        Some(c) => {
                            s.push(c);
                            k += 1;
                        }
                    }
                }
                if at(k) != Some('!') {
                    return Err("a quoted sheet name must be followed by !".into());
                }
                k += 1;
                push(&mut out, Tok::Sheet(s), k);
            }
            '#' => {
                let rest = &src[start..];
                let upper = rest.to_ascii_uppercase();
                let e = [
                    ErrKind::Null,
                    ErrKind::Div0,
                    ErrKind::Value,
                    ErrKind::Ref,
                    ErrKind::Name,
                    ErrKind::Num,
                    ErrKind::Na,
                    ErrKind::Circ,
                ]
                .into_iter()
                .find(|e| upper.starts_with(e.text()))
                .ok_or("unknown error value")?;
                let len = e.text().chars().count();
                k += len;
                push(&mut out, Tok::Err(e), k);
            }
            '0'..='9' | '.' => {
                let s = k;
                while at(k).is_some_and(|c| c.is_ascii_digit()) {
                    k += 1;
                }
                if at(k) == Some('.') {
                    k += 1;
                    while at(k).is_some_and(|c| c.is_ascii_digit()) {
                        k += 1;
                    }
                }
                if matches!(at(k), Some('e') | Some('E'))
                    && (at(k + 1).is_some_and(|c| c.is_ascii_digit())
                        || (matches!(at(k + 1), Some('+') | Some('-')) && at(k + 2).is_some_and(|c| c.is_ascii_digit())))
                {
                    k += 2;
                    while at(k).is_some_and(|c| c.is_ascii_digit()) {
                        k += 1;
                    }
                }
                let text = &src[pos(s)..pos(k)];
                let n: f64 = text.parse().map_err(|_| format!("{text} isn't a number"))?;
                if at(k).is_some_and(ident_start) {
                    return Err(format!("{} isn't a valid reference", &src[pos(s)..]));
                }
                push(&mut out, Tok::Num(n), k);
            }
            '+' | '-' | '*' | '/' | '^' | '&' | '%' | '=' => {
                let op = match ch {
                    '+' => "+",
                    '-' => "-",
                    '*' => "*",
                    '/' => "/",
                    '^' => "^",
                    '&' => "&",
                    '%' => "%",
                    _ => "=",
                };
                k += 1;
                push(&mut out, Tok::Op(op), k);
            }
            '<' => {
                let op = match at(k + 1) {
                    Some('=') => "<=",
                    Some('>') => "<>",
                    _ => "<",
                };
                k += op.len();
                push(&mut out, Tok::Op(op), k);
            }
            '>' => {
                let op = if at(k + 1) == Some('=') { ">=" } else { ">" };
                k += op.len();
                push(&mut out, Tok::Op(op), k);
            }
            '(' | ')' | ',' | ':' | '{' | '}' | ';' => {
                let tok = match ch {
                    '(' => Tok::LParen,
                    ')' => Tok::RParen,
                    ',' => Tok::Comma,
                    ':' => Tok::Colon,
                    '{' => Tok::LBrace,
                    '}' => Tok::RBrace,
                    _ => Tok::Semi,
                };
                k += 1;
                push(&mut out, tok, k);
            }
            c if ident_start(c) => {
                let s = k;
                while at(k).is_some_and(ident_char) {
                    k += 1;
                }
                let word = &src[pos(s)..pos(k)];
                if at(k) == Some('!') {
                    k += 1;
                    push(&mut out, Tok::Sheet(word.to_string()), k);
                } else if at(k) == Some('(') {
                    push(&mut out, Tok::Ident(word.to_string()), k);
                } else if let Some(cell) = parse_cell_word(word) {
                    push(&mut out, Tok::Cell(cell), k);
                } else {
                    push(&mut out, Tok::Ident(word.to_string()), k);
                }
            }
            c => return Err(format!("“{c}” can't be used here")),
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------- expression tree

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Op {
    Add,
    Sub,
    Mul,
    Div,
    Pow,
    Cat,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Clone, Debug)]
pub enum Expr {
    Num(f64),
    Str(String),
    Bool(bool),
    Err(ErrKind),
    Cell { sheet: Option<String>, row: u32, col: u32 },
    Area { sheet: Option<String>, rect: Rect },
    Array(Vec<Vec<Expr>>),
    Neg(Box<Expr>),
    Pct(Box<Expr>),
    Bin(Op, Box<Expr>, Box<Expr>),
    Call(String, Vec<Expr>),
    /// A defined name; these aren't calculated yet.
    #[allow(dead_code)]
    Name(String),
    Missing,
}

/// Function names without the _xlfn./_xlws. prefixes Excel writes for newer functions.
pub fn function_name(raw: &str) -> String {
    let mut s = raw.to_ascii_uppercase();
    for p in ["_XLFN.", "_XLWS.", "_XLL."] {
        while let Some(r) = s.strip_prefix(p) {
            s = r.to_string();
        }
    }
    s
}

/// Excel's own limits on formula text: its length and how deeply functions,
/// parentheses and signs may nest.
pub const MAX_FORMULA_CHARS: usize = 8_192;
pub const MAX_NESTING: usize = 64;
/// How deep the calculator may recurse into one formula (see `calc_depth`). Formulas
/// within Excel's nesting limit stay below it (at most about 6 levels per nesting
/// level); long runs of % signs can't pass it.
pub const MAX_CALC_DEPTH: usize = 512;

const TOO_DEEP: &str = "the formula nests too deeply (Excel allows 64 levels)";

struct Parser {
    toks: Vec<Token>,
    pos: usize,
    /// Parentheses, function calls and signs open around the current token.
    depth: usize,
}

impl Parser {
    fn enter(&mut self) -> Result<(), String> {
        self.depth += 1;
        if self.depth > MAX_NESTING {
            return Err(TOO_DEEP.into());
        }
        Ok(())
    }

    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos).map(|t| &t.tok)
    }
    fn peek_at(&self, n: usize) -> Option<&Tok> {
        self.toks.get(self.pos + n).map(|t| &t.tok)
    }
    fn next(&mut self) -> Option<Tok> {
        let t = self.toks.get(self.pos).map(|t| t.tok.clone());
        self.pos += 1;
        t
    }

    fn expr(&mut self, min_bp: u8) -> Result<Expr, String> {
        let mut lhs = self.prefix()?;
        loop {
            let (op, l, r) = match self.peek() {
                Some(Tok::Op("%")) => {
                    if 11 < min_bp {
                        break;
                    }
                    self.pos += 1;
                    lhs = Expr::Pct(Box::new(lhs));
                    continue;
                }
                Some(Tok::Op(o)) => match *o {
                    "=" => (Op::Eq, 1, 2),
                    "<>" => (Op::Ne, 1, 2),
                    "<" => (Op::Lt, 1, 2),
                    "<=" => (Op::Le, 1, 2),
                    ">" => (Op::Gt, 1, 2),
                    ">=" => (Op::Ge, 1, 2),
                    "&" => (Op::Cat, 3, 4),
                    "+" => (Op::Add, 5, 6),
                    "-" => (Op::Sub, 5, 6),
                    "*" => (Op::Mul, 7, 8),
                    "/" => (Op::Div, 7, 8),
                    "^" => (Op::Pow, 9, 10),
                    _ => break,
                },
                _ => break,
            };
            if l < min_bp {
                break;
            }
            self.pos += 1;
            let rhs = self.expr(r)?;
            lhs = Expr::Bin(op, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    fn prefix(&mut self) -> Result<Expr, String> {
        match self.next() {
            Some(Tok::Op("-")) => {
                self.enter()?;
                let e = self.expr(12)?;
                self.depth -= 1;
                Ok(Expr::Neg(Box::new(e)))
            }
            Some(Tok::Op("+")) => {
                self.enter()?;
                let e = self.expr(12)?;
                self.depth -= 1;
                Ok(e)
            }
            Some(Tok::Num(n)) => {
                if self.peek() == Some(&Tok::Colon) {
                    if let (Some(r1), Some(Tok::Num(_))) = (row_from_num(n), self.peek_at(1)) {
                        self.pos += 1;
                        let Some(Tok::Num(m)) = self.next() else { unreachable!() };
                        let r2 = row_from_num(m).ok_or("that row is outside the sheet")?;
                        return Ok(Expr::Area { sheet: None, rect: Rect::new(r1, 0, r2, MAX_COLS - 1) });
                    }
                }
                Ok(Expr::Num(n))
            }
            Some(Tok::Str(s)) => Ok(Expr::Str(s)),
            Some(Tok::Err(e)) => Ok(Expr::Err(e)),
            Some(Tok::LParen) => {
                self.enter()?;
                let e = self.expr(0)?;
                self.depth -= 1;
                match self.next() {
                    Some(Tok::RParen) => Ok(e),
                    _ => Err("a closing parenthesis is missing".into()),
                }
            }
            Some(Tok::LBrace) => self.array(),
            Some(Tok::Sheet(s)) => self.reference(Some(s)),
            Some(Tok::Cell(_)) => {
                self.pos -= 1;
                self.reference(None)
            }
            Some(Tok::Ident(w)) => {
                if self.peek() == Some(&Tok::LParen) {
                    self.pos += 1;
                    self.enter()?;
                    let name = function_name(&w);
                    let mut args = Vec::new();
                    if self.peek() == Some(&Tok::RParen) {
                        self.pos += 1;
                        self.depth -= 1;
                        return Ok(Expr::Call(name, args));
                    }
                    loop {
                        if matches!(self.peek(), Some(Tok::Comma) | Some(Tok::RParen)) {
                            args.push(Expr::Missing);
                        } else {
                            args.push(self.expr(0)?);
                        }
                        match self.next() {
                            Some(Tok::Comma) => continue,
                            Some(Tok::RParen) => break,
                            _ => return Err(format!("{name} is missing a closing parenthesis")),
                        }
                    }
                    self.depth -= 1;
                    return Ok(Expr::Call(name, args));
                }
                let upper = w.to_ascii_uppercase();
                if upper == "TRUE" || upper == "FALSE" {
                    return Ok(Expr::Bool(upper == "TRUE"));
                }
                if self.peek() == Some(&Tok::Colon) {
                    self.pos -= 1;
                    return self.reference(None);
                }
                Ok(Expr::Name(w))
            }
            Some(t) => Err(format!("{} isn't expected here", describe(&t))),
            None => Err("the formula ends too early".into()),
        }
    }

    fn array(&mut self) -> Result<Expr, String> {
        let mut rows = vec![Vec::new()];
        loop {
            let item = match self.next() {
                Some(Tok::Num(n)) => Expr::Num(n),
                Some(Tok::Op("-")) => match self.next() {
                    Some(Tok::Num(n)) => Expr::Num(-n),
                    _ => return Err("array constants may only hold values".into()),
                },
                Some(Tok::Str(s)) => Expr::Str(s),
                Some(Tok::Err(e)) => Expr::Err(e),
                Some(Tok::Ident(w)) if w.eq_ignore_ascii_case("true") => Expr::Bool(true),
                Some(Tok::Ident(w)) if w.eq_ignore_ascii_case("false") => Expr::Bool(false),
                _ => return Err("array constants may only hold values".into()),
            };
            rows.last_mut().unwrap().push(item);
            match self.next() {
                Some(Tok::Comma) => {}
                Some(Tok::Semi) => rows.push(Vec::new()),
                Some(Tok::RBrace) => break,
                _ => return Err("an array constant is missing its closing brace".into()),
            }
        }
        let w = rows[0].len();
        if rows.iter().any(|r| r.len() != w) {
            return Err("every row of an array constant needs the same number of values".into());
        }
        Ok(Expr::Array(rows))
    }

    fn reference(&mut self, sheet: Option<String>) -> Result<Expr, String> {
        let first = self.next().ok_or("a reference is missing after the sheet name")?;
        match first {
            Tok::Cell(a) => {
                if self.peek() == Some(&Tok::Colon) {
                    if let Some(Tok::Cell(b)) = self.peek_at(1).cloned() {
                        self.pos += 2;
                        return Ok(Expr::Area { sheet, rect: Rect::new(a.row, a.col, b.row, b.col) });
                    }
                }
                Ok(Expr::Cell { sheet, row: a.row, col: a.col })
            }
            Tok::Ident(w) => {
                if let (Some((c1, _)), Some(Tok::Colon)) = (col_word(&w), self.peek()) {
                    if let Some(Tok::Ident(w2)) = self.peek_at(1).cloned() {
                        if let Some((c2, _)) = col_word(&w2) {
                            self.pos += 2;
                            return Ok(Expr::Area { sheet, rect: Rect::new(0, c1, MAX_ROWS - 1, c2) });
                        }
                    }
                }
                if let (Some((r1, _)), Some(Tok::Colon)) = (row_word(&w), self.peek()) {
                    let second = self.peek_at(1).cloned();
                    let r2 = match second {
                        Some(Tok::Ident(w2)) => row_word(&w2).map(|x| x.0),
                        Some(Tok::Num(n)) => row_from_num(n),
                        _ => None,
                    };
                    if let Some(r2) = r2 {
                        self.pos += 2;
                        return Ok(Expr::Area { sheet, rect: Rect::new(r1, 0, r2, MAX_COLS - 1) });
                    }
                }
                if sheet.is_some() {
                    return Err(format!("{w} isn't a valid reference"));
                }
                Ok(Expr::Name(w))
            }
            Tok::Num(n) => {
                if let (Some(r1), Some(Tok::Colon)) = (row_from_num(n), self.peek()) {
                    let second = self.peek_at(1).cloned();
                    let r2 = match second {
                        Some(Tok::Num(m)) => row_from_num(m),
                        Some(Tok::Ident(w2)) => row_word(&w2).map(|x| x.0),
                        _ => None,
                    };
                    if let Some(r2) = r2 {
                        self.pos += 2;
                        return Ok(Expr::Area { sheet, rect: Rect::new(r1, 0, r2, MAX_COLS - 1) });
                    }
                }
                Err("a reference is missing after the sheet name".into())
            }
            Tok::Err(ErrKind::Ref) => Ok(Expr::Err(ErrKind::Ref)),
            t => Err(format!("{} isn't a valid reference", describe(&t))),
        }
    }
}

fn row_from_num(n: f64) -> Option<u32> {
    (n.fract() == 0.0 && n >= 1.0 && n <= MAX_ROWS as f64).then(|| n as u32 - 1)
}

fn describe(t: &Tok) -> String {
    match t {
        Tok::Op(o) => format!("“{o}”"),
        Tok::RParen => "“)”".into(),
        Tok::Comma => "“,”".into(),
        Tok::Colon => "“:”".into(),
        Tok::Semi => "“;”".into(),
        Tok::RBrace => "“}”".into(),
        _ => "this".into(),
    }
}

/// Parses a formula body (the text after "=").
pub fn parse(body: &str) -> Result<Expr, String> {
    if body.len() > MAX_FORMULA_CHARS && body.chars().count() > MAX_FORMULA_CHARS {
        return Err("the formula is longer than 8,192 characters".into());
    }
    let toks = lex(body)?;
    if toks.is_empty() {
        return Err("the formula is empty".into());
    }
    let mut p = Parser { toks, pos: 0, depth: 0 };
    let e = p.expr(0)?;
    if p.pos < p.toks.len() {
        return Err(format!("{} isn't expected here", describe(&p.toks[p.pos].tok)));
    }
    if calc_depth(&e) > MAX_CALC_DEPTH {
        return Err(TOO_DEEP.into());
    }
    Ok(e)
}

/// How many levels the calculator recurses through to work out `e`: one for each
/// function, sign, % and operand. A run of operators like 1+2+3 (which nests to the
/// left) is worked through in a loop, so it adds one level however long it is.
pub fn calc_depth(e: &Expr) -> usize {
    let mut deepest = 0;
    let mut todo = vec![(e, 1)];
    while let Some((e, d)) = todo.pop() {
        deepest = deepest.max(d);
        match e {
            Expr::Neg(x) | Expr::Pct(x) => todo.push((x, d + 1)),
            Expr::Call(_, args) => todo.extend(args.iter().map(|a| (a, d + 1))),
            Expr::Array(rows) => todo.extend(rows.iter().flatten().map(|a| (a, d + 1))),
            Expr::Bin(_, a, b) => {
                todo.push((a, if matches!(**a, Expr::Bin(..)) { d } else { d + 1 }));
                todo.push((b, d + 1));
            }
            _ => {}
        }
    }
    deepest
}

// ---------------------------------------------------------------- rewriting references

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RefKind {
    Cell(CellRef),
    Area(CellRef, CellRef),
    Cols((u32, bool), (u32, bool)),
    Rows((u32, bool), (u32, bool)),
}

#[derive(Clone, Debug)]
pub struct RefUnit {
    pub start: usize,
    pub end: usize,
    pub sheet: Option<String>,
    pub kind: RefKind,
}

fn units(src: &str, toks: &[Token]) -> Vec<RefUnit> {
    let mut out = Vec::new();
    let mut i = 0;
    let row_tok = |t: &Token| -> Option<(u32, bool)> {
        match &t.tok {
            Tok::Num(_) => row_word(&src[t.start..t.end]),
            Tok::Ident(w) => row_word(w),
            _ => None,
        }
    };
    while i < toks.len() {
        let start = toks[i].start;
        let mut j = i;
        let sheet = if let Tok::Sheet(s) = &toks[j].tok {
            j += 1;
            Some(s.clone())
        } else {
            None
        };
        let Some(t) = toks.get(j) else { break };
        let colon = toks.get(j + 1).is_some_and(|t| t.tok == Tok::Colon);
        let found = match &t.tok {
            Tok::Cell(a) => match toks.get(j + 2).map(|t| &t.tok) {
                Some(Tok::Cell(b)) if colon => Some((RefKind::Area(*a, *b), j + 2)),
                _ => Some((RefKind::Cell(*a), j)),
            },
            Tok::Ident(w) if colon && toks.get(j + 2).is_some() => {
                let t2 = &toks[j + 2];
                match (col_word(w), &t2.tok) {
                    (Some(a), Tok::Ident(w2)) if col_word(w2).is_some() => Some((RefKind::Cols(a, col_word(w2).unwrap()), j + 2)),
                    _ => match (row_tok(t), row_tok(t2)) {
                        (Some(a), Some(b)) => Some((RefKind::Rows(a, b), j + 2)),
                        _ => None,
                    },
                }
            }
            Tok::Num(_) if colon && toks.get(j + 2).is_some() => match (row_tok(t), row_tok(&toks[j + 2])) {
                (Some(a), Some(b)) => Some((RefKind::Rows(a, b), j + 2)),
                _ => None,
            },
            _ => None,
        };
        match found {
            Some((kind, last)) => {
                out.push(RefUnit { start, end: toks[last].end, sheet, kind });
                i = last + 1;
            }
            None => i = j.max(i) + 1,
        }
    }
    out
}

pub fn quote_sheet(name: &str) -> String {
    let plain = !name.is_empty()
        && name.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.')
        && !name.chars().next().unwrap().is_ascii_digit()
        && parse_cell_word(name).is_none()
        && !name.eq_ignore_ascii_case("true")
        && !name.eq_ignore_ascii_case("false");
    if plain {
        name.to_string()
    } else {
        format!("'{}'", name.replace('\'', "''"))
    }
}

fn cell_text(c: &CellRef) -> String {
    format!("{}{}{}{}", if c.abs_c { "$" } else { "" }, col_name(c.col), if c.abs_r { "$" } else { "" }, c.row + 1)
}

pub fn unit_text(sheet: Option<&str>, kind: &RefKind) -> String {
    let prefix = sheet.map(|s| format!("{}!", quote_sheet(s))).unwrap_or_default();
    let body = match kind {
        RefKind::Cell(c) => cell_text(c),
        RefKind::Area(a, b) => format!("{}:{}", cell_text(a), cell_text(b)),
        RefKind::Cols(a, b) => format!(
            "{}{}:{}{}",
            if a.1 { "$" } else { "" },
            col_name(a.0),
            if b.1 { "$" } else { "" },
            col_name(b.0)
        ),
        RefKind::Rows(a, b) => format!("{}{}:{}{}", if a.1 { "$" } else { "" }, a.0 + 1, if b.1 { "$" } else { "" }, b.0 + 1),
    };
    format!("{prefix}{body}")
}

fn splice(src: &str, mut edits: Vec<(usize, usize, String)>) -> String {
    edits.sort_by_key(|e| e.0);
    let mut out = String::with_capacity(src.len() + 8);
    let mut last = 0;
    for (s, e, text) in edits {
        if s < last {
            continue;
        }
        out.push_str(&src[last..s]);
        out.push_str(&text);
        last = e;
    }
    out.push_str(&src[last..]);
    out
}

/// Rewrites each reference for which `f` returns new text (None leaves it as written).
/// Text that doesn't tokenize is returned unchanged.
pub fn map_refs(body: &str, mut f: impl FnMut(&RefUnit) -> Option<String>) -> String {
    let Ok(toks) = lex(body) else { return body.to_string() };
    let edits: Vec<_> = units(body, &toks).iter().filter_map(|u| f(u).map(|t| (u.start, u.end, t))).collect();
    if edits.is_empty() {
        body.to_string()
    } else {
        splice(body, edits)
    }
}

fn shift(v: u32, d: i64, max: u32) -> Option<u32> {
    let n = v as i64 + d;
    (0..max as i64).contains(&n).then_some(n as u32)
}

fn shift_cell(c: CellRef, dr: i64, dc: i64) -> Option<CellRef> {
    Some(CellRef {
        row: if c.abs_r { c.row } else { shift(c.row, dr, MAX_ROWS)? },
        col: if c.abs_c { c.col } else { shift(c.col, dc, MAX_COLS)? },
        ..c
    })
}

/// A formula copied `dr` rows down and `dc` columns right: relative references move with it.
pub fn shift_formula(body: &str, dr: i64, dc: i64) -> String {
    if dr == 0 && dc == 0 {
        return body.to_string();
    }
    map_refs(body, |u| {
        let moved = match u.kind {
            RefKind::Cell(c) => shift_cell(c, dr, dc).map(RefKind::Cell),
            RefKind::Area(a, b) => shift_cell(a, dr, dc).zip(shift_cell(b, dr, dc)).map(|(a, b)| RefKind::Area(a, b)),
            RefKind::Cols(a, b) => {
                let m = |x: (u32, bool)| if x.1 { Some(x) } else { shift(x.0, dc, MAX_COLS).map(|v| (v, false)) };
                m(a).zip(m(b)).map(|(a, b)| RefKind::Cols(a, b))
            }
            RefKind::Rows(a, b) => {
                let m = |x: (u32, bool)| if x.1 { Some(x) } else { shift(x.0, dr, MAX_ROWS).map(|v| (v, false)) };
                m(a).zip(m(b)).map(|(a, b)| RefKind::Rows(a, b))
            }
        };
        Some(match moved {
            Some(k) => unit_text(u.sheet.as_deref(), &k),
            None => format!("{}#REF!", u.sheet.as_deref().map(|s| format!("{}!", quote_sheet(s))).unwrap_or_default()),
        })
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Rows,
    Cols,
}

fn targets(u: &RefUnit, own_sheet: &str, sheet: &str) -> bool {
    u.sheet.as_deref().unwrap_or(own_sheet).eq_ignore_ascii_case(sheet)
}

/// References after `count` rows/columns are inserted at `at` (count > 0) or deleted from
/// `at` (count < 0) on `sheet`. `own_sheet` is the sheet holding the formula.
pub fn adjust_for(body: &str, own_sheet: &str, sheet: &str, axis: Axis, at: u32, count: i64) -> String {
    let max = if axis == Axis::Rows { MAX_ROWS } else { MAX_COLS };
    let point = |v: u32| -> Option<u32> {
        if count > 0 {
            if v >= at { shift(v, count, max) } else { Some(v) }
        } else {
            let n = (-count) as u32;
            if v >= at + n {
                Some(v - n)
            } else if v >= at {
                None
            } else {
                Some(v)
            }
        }
    };
    // Range ends: deleting part of a range shrinks it; deleting all of it is #REF!.
    let span = |a: u32, b: u32| -> Option<(u32, u32)> {
        if count > 0 {
            let a2 = if a >= at { shift(a, count, max)? } else { a };
            let b2 = if b >= at { shift(b, count, max)? } else { b };
            Some((a2, b2))
        } else {
            let n = (-count) as u32;
            let end = at + n - 1;
            if a >= at && b <= end {
                return None;
            }
            let a2 = if a > end { a - n } else if a >= at { at } else { a };
            let b2 = if b > end { b - n } else if b >= at { at.checked_sub(1)? } else { b };
            Some((a2, b2))
        }
    };
    map_refs(body, |u| {
        if !targets(u, own_sheet, sheet) {
            return None;
        }
        let new = match (u.kind, axis) {
            (RefKind::Cell(c), Axis::Rows) => point(c.row).map(|row| RefKind::Cell(CellRef { row, ..c })),
            (RefKind::Cell(c), Axis::Cols) => point(c.col).map(|col| RefKind::Cell(CellRef { col, ..c })),
            (RefKind::Area(a, b), Axis::Rows) => {
                span(a.row, b.row).map(|(r1, r2)| RefKind::Area(CellRef { row: r1, ..a }, CellRef { row: r2, ..b }))
            }
            (RefKind::Area(a, b), Axis::Cols) => {
                span(a.col, b.col).map(|(c1, c2)| RefKind::Area(CellRef { col: c1, ..a }, CellRef { col: c2, ..b }))
            }
            (RefKind::Cols(a, b), Axis::Cols) => span(a.0, b.0).map(|(x, y)| RefKind::Cols((x, a.1), (y, b.1))),
            (RefKind::Rows(a, b), Axis::Rows) => span(a.0, b.0).map(|(x, y)| RefKind::Rows((x, a.1), (y, b.1))),
            (k, _) => Some(k),
        };
        if new == Some(u.kind) {
            return None;
        }
        Some(match new {
            Some(k) => unit_text(u.sheet.as_deref(), &k),
            None => format!("{}#REF!", u.sheet.as_deref().map(|s| format!("{}!", quote_sheet(s))).unwrap_or_default()),
        })
    })
}

/// References into a block of cells that was cut and pasted elsewhere follow the cells.
pub fn move_refs(body: &str, own_sheet: &str, from_sheet: &str, from: Rect, to_sheet: &str, dr: i64, dc: i64) -> String {
    map_refs(body, |u| {
        if !targets(u, own_sheet, from_sheet) {
            return None;
        }
        let inside = |c: &CellRef| from.contains(c.row, c.col);
        let moved = |c: CellRef| -> Option<CellRef> { Some(CellRef { row: shift(c.row, dr, MAX_ROWS)?, col: shift(c.col, dc, MAX_COLS)?, ..c }) };
        let new = match u.kind {
            RefKind::Cell(c) if inside(&c) => RefKind::Cell(moved(c)?),
            RefKind::Area(a, b) if inside(&a) && inside(&b) => RefKind::Area(moved(a)?, moved(b)?),
            _ => return None,
        };
        let sheet = if to_sheet.eq_ignore_ascii_case(own_sheet) && u.sheet.is_none() {
            None
        } else if to_sheet.eq_ignore_ascii_case(from_sheet) {
            u.sheet.clone()
        } else {
            Some(to_sheet.to_string())
        };
        Some(unit_text(sheet.as_deref(), &new))
    })
}

/// A renamed sheet (new = Some) or a deleted one (new = None, references become #REF!).
pub fn rename_sheet(body: &str, old: &str, new: Option<&str>) -> String {
    let Ok(toks) = lex(body) else { return body.to_string() };
    let mut edits = Vec::new();
    let unit_list = units(body, &toks);
    for t in &toks {
        if let Tok::Sheet(s) = &t.tok {
            if s.eq_ignore_ascii_case(old) {
                match new {
                    Some(n) => edits.push((t.start, t.end, format!("{}!", quote_sheet(n)))),
                    None => {
                        let end = unit_list.iter().find(|u| u.start == t.start).map(|u| u.end).unwrap_or(t.end);
                        edits.push((t.start, end, "#REF!".into()));
                    }
                }
            }
        }
    }
    if edits.is_empty() {
        body.to_string()
    } else {
        splice(body, edits)
    }
}

/// Uppercases function names and references the way Excel does after Enter.
pub fn normalize(body: &str) -> String {
    let Ok(toks) = lex(body) else { return body.to_string() };
    let mut edits = Vec::new();
    for (i, t) in toks.iter().enumerate() {
        match &t.tok {
            Tok::Ident(w) if toks.get(i + 1).is_some_and(|n| n.tok == Tok::LParen) => {
                let up = w.to_ascii_uppercase();
                if up != *w {
                    edits.push((t.start, t.end, up));
                }
            }
            Tok::Ident(w) if w.eq_ignore_ascii_case("true") || w.eq_ignore_ascii_case("false") => {
                edits.push((t.start, t.end, w.to_ascii_uppercase()));
            }
            Tok::Ident(w) if col_word(w).is_some() || row_word(w).is_some() => {
                let up = w.to_ascii_uppercase();
                if up != *w {
                    edits.push((t.start, t.end, up));
                }
            }
            Tok::Cell(c) => {
                let text = cell_text(c);
                if text != body[t.start..t.end] {
                    edits.push((t.start, t.end, text));
                }
            }
            _ => {}
        }
    }
    if edits.is_empty() {
        body.to_string()
    } else {
        splice(body, edits)
    }
}

/// Functions added after Excel 2007 are stored with an _xlfn. prefix in .xlsx files.
const FUTURE: &[&str] = &[
    "IFS", "SWITCH", "XLOOKUP", "XMATCH", "CONCAT", "TEXTJOIN", "MAXIFS", "MINIFS", "IFNA", "XOR", "DAYS", "STDEV.S",
    "STDEV.P", "VAR.S", "VAR.P", "CEILING.MATH", "FLOOR.MATH", "ISOWEEKNUM", "UNIQUE", "SORT", "FILTER", "SEQUENCE",
];

pub fn for_file(body: &str) -> String {
    let Ok(toks) = lex(body) else { return body.to_string() };
    let mut edits = Vec::new();
    for (i, t) in toks.iter().enumerate() {
        if let Tok::Ident(w) = &t.tok {
            if toks.get(i + 1).is_some_and(|n| n.tok == Tok::LParen) {
                let name = function_name(w);
                if FUTURE.contains(&name.as_str()) && !w.to_ascii_uppercase().starts_with("_XLFN.") {
                    edits.push((t.start, t.end, format!("_xlfn.{name}")));
                }
            }
        }
    }
    if edits.is_empty() {
        body.to_string()
    } else {
        splice(body, edits)
    }
}

pub fn from_file(body: &str) -> String {
    let Ok(toks) = lex(body) else { return body.to_string() };
    let mut edits = Vec::new();
    for t in &toks {
        if let Tok::Ident(w) = &t.tok {
            let name = function_name(w);
            if name.len() != w.len() && w.starts_with('_') {
                edits.push((t.start, t.end, name));
            }
        }
    }
    if edits.is_empty() {
        body.to_string()
    } else {
        splice(body, edits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_addresses() {
        assert_eq!(col_name(0), "A");
        assert_eq!(col_name(25), "Z");
        assert_eq!(col_name(26), "AA");
        assert_eq!(col_name(16383), "XFD");
        assert_eq!(col_index("xfd"), Some(16383));
        assert_eq!(col_index("XFE"), None);
        assert_eq!(parse_a1("b3:a1"), Some(Rect::new(0, 0, 2, 1)));
    }

    #[test]
    fn parses_precedence_like_excel() {
        assert!(matches!(parse("-2^2").unwrap(), Expr::Bin(Op::Pow, ..)));
        assert!(matches!(parse("1+2*3").unwrap(), Expr::Bin(Op::Add, ..)));
        assert!(matches!(parse("A1&\"x\"=\"1x\"").unwrap(), Expr::Bin(Op::Eq, ..)));
        assert!(matches!(parse("SUM(A:A)").unwrap(), Expr::Call(..)));
        assert!(matches!(parse("LOG10(100)").unwrap(), Expr::Call(ref n, _) if n == "LOG10"));
        assert!(matches!(parse("'My Sheet'!B2:C3").unwrap(), Expr::Area { sheet: Some(ref s), .. } if s == "My Sheet"));
        assert!(matches!(parse("Sheet2!3:5").unwrap(), Expr::Area { .. }));
        assert!(matches!(parse("IF(A1,,2)").unwrap(), Expr::Call(_, ref a) if matches!(a[1], Expr::Missing)));
        assert!(matches!(parse("_xlfn.XLOOKUP(1,A:A,B:B)").unwrap(), Expr::Call(ref n, _) if n == "XLOOKUP"));
        assert!(parse("SUM(1,2").is_err());
        assert!(parse("1+").is_err());
        assert!(parse("{1,2;3,4}").is_ok());
    }

    #[test]
    fn formulas_stay_within_excels_limits() {
        // 8,192 characters parse; one more doesn't.
        let long = format!("1{}0", "+1".repeat(4_095));
        assert_eq!(long.chars().count(), MAX_FORMULA_CHARS);
        assert!(parse(&long).is_ok());
        assert!(parse(&format!("{long}0")).unwrap_err().contains("8,192"));
        // 64 levels of functions, parentheses or signs parse; 65 don't.
        let nest = |open: &str, n: usize, close: &str| format!("{}1{}", open.repeat(n), close.repeat(n));
        for (open, close) in [("SUM(", ")"), ("(", ")"), ("-", ""), ("+", "")] {
            assert!(parse(&nest(open, MAX_NESTING, close)).is_ok(), "{open}");
            assert!(parse(&nest(open, MAX_NESTING + 1, close)).unwrap_err().contains("64 levels"), "{open}");
        }
        // The deepest formula within those limits is still calculated.
        let worst = format!("{}1=1&1+1*1^1{}", "1=1&1+1*1^SUM(".repeat(MAX_NESTING), ")".repeat(MAX_NESTING));
        let e = parse(&worst).unwrap();
        assert!(calc_depth(&e) <= MAX_CALC_DEPTH, "{}", calc_depth(&e));
        // Long flat runs of operators stay one level deep; runs of % signs can't nest
        // the calculator deeper than it allows.
        assert_eq!(calc_depth(&parse(&long).unwrap()), 2);
        assert!(parse(&format!("1{}", "%".repeat(MAX_CALC_DEPTH))).unwrap_err().contains("64 levels"));
        // A file with 50,000 nested parentheses is refused instead of overflowing the stack.
        assert!(parse(&format!("{}1{}", "(".repeat(50_000), ")".repeat(50_000))).is_err());
    }

    #[test]
    fn copying_moves_relative_references() {
        assert_eq!(shift_formula("A1+$B$2+C$3+$D4", 2, 1), "B3+$B$2+D$3+$D6");
        assert_eq!(shift_formula("SUM(A1:A3)", 1, 0), "SUM(A2:A4)");
        assert_eq!(shift_formula("A1", -1, 0), "#REF!");
        assert_eq!(shift_formula("Sheet2!A1*2", 0, 1), "Sheet2!B1*2");
        assert_eq!(shift_formula("SUM(A:A)", 0, 1), "SUM(B:B)");
        assert_eq!(shift_formula("\"A1\"&A1", 1, 0), "\"A1\"&A2");
    }

    #[test]
    fn inserting_and_deleting_rows() {
        assert_eq!(adjust_for("A5+A1", "S", "S", Axis::Rows, 2, 3), "A8+A1");
        assert_eq!(adjust_for("SUM(A1:A10)", "S", "S", Axis::Rows, 4, 2), "SUM(A1:A12)");
        assert_eq!(adjust_for("A3", "S", "S", Axis::Rows, 2, -1), "#REF!");
        assert_eq!(adjust_for("SUM(A1:A10)", "S", "S", Axis::Rows, 2, -3), "SUM(A1:A7)");
        assert_eq!(adjust_for("Other!A5", "S", "S", Axis::Rows, 0, 1), "Other!A5");
        assert_eq!(adjust_for("S!A5", "Other", "S", Axis::Rows, 0, 1), "S!A6");
        assert_eq!(adjust_for("B1+C1", "S", "S", Axis::Cols, 1, -1), "#REF!+B1");
    }

    #[test]
    fn sheets_and_names() {
        assert_eq!(rename_sheet("Data!A1+'Data'!B2", "data", Some("Q3 Data")), "'Q3 Data'!A1+'Q3 Data'!B2");
        assert_eq!(rename_sheet("Data!A1:B2+1", "Data", None), "#REF!+1");
        assert_eq!(normalize("sum(a1:b2)+true"), "SUM(A1:B2)+TRUE");
        assert_eq!(for_file("IFS(A1,1)+SUM(1)"), "_xlfn.IFS(A1,1)+SUM(1)");
        assert_eq!(from_file("_xlfn.IFS(A1,1)"), "IFS(A1,1)");
        assert_eq!(quote_sheet("Sheet1"), "Sheet1");
        assert_eq!(quote_sheet("A1"), "'A1'");
        assert_eq!(quote_sheet("Bob's"), "'Bob''s'");
        assert_eq!(move_refs("A1+B5", "S", "S", Rect::new(0, 0, 1, 0), "S", 4, 2), "C5+B5");
    }
}
