//! Property tests for text files: random mostly-UTF-8, Windows-1252 and UTF-16 files
//! with mixed or uniform line ends, edited at random through the editor (typing,
//! deleting within and across lines, Enter, joining lines, moving and copying lines
//! through the clipboard's .docx form, sorting lines, Replace All, Undo and Redo, saves
//! in between). An oracle replays every edit on its own model of the lines, where each
//! character knows which byte sequence of the file (if any) it was read from, and says
//! what the saved bytes must be. Checked after each step and save:
//!
//! * the document's text is the oracle's, and every U+FFFD holds the bytes of exactly
//!   the character it was read at (none for a typed one);
//! * the saved file is the oracle's byte for byte: every byte that is not text sits at
//!   the character it was read at, every line ends as it should;
//! * a line nobody edited (moved or not) is written exactly as it was in the file;
//! * the saved file opens again as the lines the oracle has, or the save says it won't.

use std::path::Path;

use super::tests::TextDoc;
use super::*;

/// A small deterministic generator (xorshift64*).
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next() % n as u64) as usize
        }
    }

    fn chance(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }

    fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    MostlyUtf8,
    Windows1252,
    Utf16Le,
    Utf16Be,
}

/// One character of the oracle: which byte sequence of the file it was read from.
#[derive(Clone, Debug, PartialEq)]
struct Tok {
    c: char,
    raw: Option<usize>,
}

#[derive(Clone, Debug)]
struct Line {
    toks: Vec<Tok>,
    end: Option<LineEnd>,
    /// The file's line this is, while nothing in it was edited.
    orig: Option<usize>,
}

impl Line {
    fn text(&self) -> String {
        self.toks.iter().map(|t| t.c).collect()
    }

    /// Byte offset of character `col`.
    fn offset(&self, col: usize) -> usize {
        self.toks[..col].iter().map(|t| t.c.len_utf8()).sum()
    }
}

/// A generated file: its bytes, and each line's content bytes and line end bytes.
struct File {
    bytes: Vec<u8>,
    lines: Vec<(Vec<u8>, Vec<u8>)>,
}

const WORDS: &[&str] = &[
    "alpha", "beta", "gamma", "plain", "data", "row", "name", "city", "note", "x",
];

fn gen_file(rng: &mut Rng, kind: Kind) -> File {
    let n = 2 + rng.below(14);
    let mixed = rng.chance(60);
    let ends: [&[u8]; 3] = [b"\n", b"\r\n", b"\r"];
    let uniform = rng.below(3);
    let final_newline = rng.chance(75);
    let mut lines: Vec<(Vec<u8>, Vec<u8>)> = Vec::new();
    for i in 0..n {
        let mut chars: Vec<u8> = Vec::new();
        // Each line starts with its own tag (no edit touches it), so lines differ.
        let mut units: Vec<Unit> = vec![Unit::Text(format!("#{i:02} "))];
        for w in 0..1 + rng.below(5) {
            if w > 0 {
                units.push(Unit::Text(if rng.chance(20) { "," } else { " " }.into()));
            }
            units.push(Unit::Text((*rng.pick(WORDS)).into()));
            match kind {
                Kind::MostlyUtf8 => {
                    if rng.chance(45) {
                        units.push(Unit::Text(
                            rng.pick(&["\u{e9}", "\u{fc}r", " \u{4e2d}\u{6587}"])
                                .to_string(),
                        ));
                    }
                    if rng.chance(30) {
                        let bad: &[&[u8]] =
                            &[b"\xe9", b"\xff", b"\xfe", b"\x80", b"\xf1", b"\xe2\x82"];
                        units.push(Unit::Bad(rng.pick(bad).to_vec()));
                        units.push(Unit::Text("x".into()));
                    }
                }
                Kind::Windows1252 => {
                    if rng.chance(40) {
                        units.push(Unit::Bad(vec![0x80 + rng.below(0x80) as u8]));
                        units.push(Unit::Text("q".into()));
                    }
                }
                Kind::Utf16Le | Kind::Utf16Be => {
                    if rng.chance(30) {
                        units.push(Unit::Text(
                            rng.pick(&["\u{e9}", "\u{4e2d}", "\u{1F600}"]).to_string(),
                        ));
                    }
                    if rng.chance(25) {
                        units.push(Unit::Surrogate(0xD800 + rng.below(0x800) as u16));
                        units.push(Unit::Text("s".into()));
                    }
                }
            }
        }
        // Enough valid UTF-8 for the file to stay UTF-8.
        if kind == Kind::MostlyUtf8 {
            units.push(Unit::Text(" caf\u{e9}".into()));
        }
        for u in &units {
            encode_unit(u, kind, &mut chars);
        }
        let end: Vec<u8> = if i + 1 == n && !final_newline {
            Vec::new()
        } else {
            let e = if mixed {
                ends[rng.below(3)]
            } else {
                ends[uniform]
            };
            let mut out = Vec::new();
            encode_unit(
                &Unit::Text(String::from_utf8(e.to_vec()).unwrap()),
                kind,
                &mut out,
            );
            out
        };
        lines.push((chars, end));
    }
    let mut bytes: Vec<u8> = match kind {
        Kind::Utf16Le => vec![0xFF, 0xFE],
        Kind::Utf16Be => vec![0xFE, 0xFF],
        _ => Vec::new(),
    };
    for (c, e) in &lines {
        bytes.extend_from_slice(c);
        bytes.extend_from_slice(e);
    }
    File { bytes, lines }
}

enum Unit {
    Text(String),
    Bad(Vec<u8>),
    Surrogate(u16),
}

fn encode_unit(u: &Unit, kind: Kind, out: &mut Vec<u8>) {
    let utf16 = |units: &mut dyn Iterator<Item = u16>, out: &mut Vec<u8>| {
        for u in units {
            out.extend_from_slice(&if kind == Kind::Utf16Le {
                u.to_le_bytes()
            } else {
                u.to_be_bytes()
            });
        }
    };
    match (u, kind) {
        (Unit::Text(t), Kind::MostlyUtf8) => out.extend_from_slice(t.as_bytes()),
        (Unit::Text(t), Kind::Windows1252) => out.extend(t.chars().map(|c| c as u8)),
        (Unit::Text(t), _) => utf16(&mut t.encode_utf16(), out),
        (Unit::Bad(b), _) => out.extend_from_slice(b),
        (Unit::Surrogate(s), _) => utf16(&mut std::iter::once(*s), out),
    }
}

/// The oracle's lines for a decoded file, and the byte sequences that are not text.
fn oracle_of(d: &DecodedText) -> (Vec<Line>, Vec<Vec<u8>>) {
    let replaced: Vec<Option<Vec<u8>>> = d
        .undecodable
        .as_deref()
        .map(|u| u.replaced.clone())
        .unwrap_or_default();
    let mut raws: Vec<Vec<u8>> = Vec::new();
    let mut lines: Vec<Line> = Vec::new();
    let mut cur: Vec<Tok> = Vec::new();
    let mut k = 0usize;
    let mut chars = d.text.chars().peekable();
    let push_line = |toks: Vec<Tok>, end: Option<LineEnd>, lines: &mut Vec<Line>| {
        let orig = Some(lines.len());
        lines.push(Line { toks, end, orig });
    };
    while let Some(c) = chars.next() {
        let end = match c {
            '\r' if chars.peek() == Some(&'\n') => {
                chars.next();
                Some(LineEnd::CrLf)
            }
            '\r' => Some(LineEnd::Cr),
            '\n' => Some(LineEnd::Lf),
            _ => None,
        };
        if let Some(e) = end {
            push_line(std::mem::take(&mut cur), Some(e), &mut lines);
            continue;
        }
        assert!(
            c == '\t' || (c as u32) >= 0x80 || !c.is_control(),
            "generated a control"
        );
        let raw = if c == '\u{FFFD}' {
            let r = replaced.get(k).cloned().flatten().map(|b| {
                raws.push(b);
                raws.len() - 1
            });
            k += 1;
            r
        } else {
            None
        };
        cur.push(Tok { c, raw });
    }
    if !cur.is_empty() || lines.is_empty() {
        push_line(cur, None, &mut lines);
    }
    (lines, raws)
}

/// What a save of `lines` in `fmt` must write.
fn expected(lines: &[Line], raws: &[Vec<u8>], fmt: &TextFormat) -> Vec<u8> {
    let mut enc = fmt.encoding;
    let chars = lines.iter().flat_map(|l| l.toks.iter().map(|t| t.c));
    if enc == TextEncoding::Windows1252 && chars.clone().any(|c| cp1252_byte(c).is_none()) {
        enc = TextEncoding::Utf8Bom;
    }
    let mut out: Vec<u8> = match enc {
        TextEncoding::Utf8Bom => vec![0xEF, 0xBB, 0xBF],
        TextEncoding::Utf16Le => vec![0xFF, 0xFE],
        TextEncoding::Utf16Be => vec![0xFE, 0xFF],
        _ => Vec::new(),
    };
    let put = |c: char, out: &mut Vec<u8>| put_char(enc, c, out);
    let mut last: Option<LineEnd> = None;
    for (i, l) in lines.iter().enumerate() {
        out.extend(line_bytes(l, raws, &put));
        if i + 1 < lines.len() || fmt.final_newline {
            let mut end = match l.end {
                Some(e) if fmt.mixed => e,
                _ => fmt.line_end,
            };
            // An empty LF line after a CR line ends in CR (CR then LF would read back
            // as one CRLF).
            if end == LineEnd::Lf && l.toks.is_empty() && last == Some(LineEnd::Cr) {
                end = LineEnd::Cr;
            }
            for c in end.as_str().chars() {
                put(c, &mut out);
            }
            last = Some(end);
        }
    }
    out
}

/// Check a save of `lines` in `fmt`: the file opens again as their text, or the save
/// said it would not.
fn check_reopen(e: &Encoded, lines: &[Line], fmt: &TextFormat, what: &str) {
    let mut want = String::new();
    for (i, l) in lines.iter().enumerate() {
        want.push_str(&l.text());
        if i + 1 < lines.len() || fmt.final_newline {
            want.push('\n');
        }
    }
    let got = decode_text_exact(&e.bytes)
        .text
        .replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\u{FFFC}', "\u{FFFD}");
    assert_eq!(
        e.reopens_differently.is_some(),
        got != want,
        "{what}: {:?}\n got {got:?}\nwant {want:?}",
        e.reopens_differently
    );
}

/// One character in `enc`.
fn put_char(enc: TextEncoding, c: char, out: &mut Vec<u8>) {
    match enc {
        TextEncoding::Utf8 | TextEncoding::Utf8Bom => {
            out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes())
        }
        TextEncoding::Windows1252 => out.push(cp1252_byte(c).unwrap()),
        e => {
            let (le, _) = e.utf16().unwrap();
            for u in c.encode_utf16(&mut [0; 2]) {
                out.extend_from_slice(&if le { u.to_le_bytes() } else { u.to_be_bytes() });
            }
        }
    }
}

/// The bytes of a line's characters: each one read from bytes that are not text is
/// those bytes.
fn line_bytes(l: &Line, raws: &[Vec<u8>], put: &dyn Fn(char, &mut Vec<u8>)) -> Vec<u8> {
    let mut out = Vec::new();
    for t in &l.toks {
        match t.raw {
            Some(k) => out.extend_from_slice(&raws[k]),
            None => put(t.c, &mut out),
        }
    }
    out
}

/// The document's lines as the oracle sees them: text, and for each U+FFFD which of
/// the file's byte sequences it holds (by the id it was given when the file was read).
fn doc_lines(t: &TextDoc, ids: &std::collections::HashMap<u64, usize>) -> Vec<Vec<Tok>> {
    (0..t.lines())
        .map(|i| {
            let p = t.line(i);
            let raw_at: std::collections::HashMap<u32, usize> =
                p.raw_chars().map(|(o, r)| (o, ids[&r.id])).collect();
            p.text
                .char_indices()
                .map(|(o, c)| Tok {
                    c,
                    raw: raw_at.get(&(o as u32)).copied(),
                })
                .collect()
        })
        .collect()
}

fn typed(rng: &mut Rng) -> String {
    let n = 1 + rng.below(4);
    (0..n)
        .map(|_| *rng.pick(&['y', 'z', ' ', 'k', '\u{FFFD}']))
        .collect()
}

/// A column of line `l` at or after its tag.
fn col_after_tag(rng: &mut Rng, l: &Line) -> usize {
    let tag = l
        .toks
        .iter()
        .take_while(|t| t.c != ' ')
        .count()
        .min(l.toks.len());
    tag + rng.below(l.toks.len() - tag + 1)
}

#[test]
fn random_edits_keep_every_byte_with_its_character() {
    let runs: usize = std::env::var("AXENTRA_WORD_TEXT_FUZZ_RUNS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(160);
    let seed: u64 = std::env::var("AXENTRA_WORD_TEXT_FUZZ_SEED")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0x9E37_79B9_7F4A_7C15);
    let mut rng = Rng(seed | 1);
    let kinds = [
        Kind::MostlyUtf8,
        Kind::Windows1252,
        Kind::Utf16Le,
        Kind::Utf16Be,
    ];
    let mut stats = [0usize; 16];
    for run in 0..runs {
        let kind = kinds[run % kinds.len()];
        let file = gen_file(&mut rng, kind);
        let decoded = decode_text_exact(&file.bytes);
        let want_enc = match kind {
            Kind::MostlyUtf8 => TextEncoding::Utf8,
            Kind::Windows1252 => decoded.encoding,
            Kind::Utf16Le => TextEncoding::Utf16Le,
            Kind::Utf16Be => TextEncoding::Utf16Be,
        };
        assert_eq!(decoded.encoding, want_enc, "run {run}: {:?}", file.bytes);
        let (mut lines, raws) = oracle_of(&decoded);
        let mut t = TextDoc::open(&file.bytes);
        // The ids the document's U+FFFDs were given, in order, are the file's sequences.
        let mut ids: std::collections::HashMap<u64, usize> = std::collections::HashMap::new();
        let mut k = 0usize;
        for i in 0..t.lines() {
            for (_, r) in t.line(i).raw_chars() {
                ids.insert(r.id, k);
                k += 1;
            }
        }
        assert_eq!(k, raws.len(), "run {run}");
        let check = |t: &TextDoc, lines: &[Line], what: &str| {
            let doc = doc_lines(t, &ids);
            let ora: Vec<Vec<Tok>> = lines.iter().map(|l| l.toks.clone()).collect();
            assert_eq!(doc, ora, "run {run}, after {what}");
        };
        check(&t, &lines, "opening");
        let mut undo: Vec<Vec<Line>> = Vec::new();
        let mut redo: Vec<Vec<Line>> = Vec::new();
        let steps = 1 + rng.below(12);
        let mut log: Vec<String> = Vec::new();
        for _ in 0..steps {
            let mut before = lines.clone();
            let mut depth = t.ed.undo_labels().len();
            let n = lines.len();
            let op = rng.below(16);
            match op {
                // Type at a column after the tag.
                0 | 1 => {
                    let i = rng.below(n);
                    let c = col_after_tag(&mut rng, &lines[i]);
                    let s = typed(&mut rng);
                    t.type_at(t.pos(i, lines[i].offset(c)), &s);
                    let toks: Vec<Tok> = s.chars().map(|c| Tok { c, raw: None }).collect();
                    lines[i].toks.splice(c..c, toks);
                    lines[i].orig = None;
                    log.push(format!("type {s:?} at {i}:{c}"));
                }
                // Delete within a line.
                2 => {
                    let i = rng.below(n);
                    let a = col_after_tag(&mut rng, &lines[i]);
                    let b = a + rng.below(lines[i].toks.len() - a + 1);
                    if a < b {
                        t.delete(t.pos(i, lines[i].offset(a)), t.pos(i, lines[i].offset(b)));
                        lines[i].toks.drain(a..b);
                        lines[i].orig = None;
                    }
                    log.push(format!("delete {i}:{a}..{b}"));
                }
                // Delete across lines.
                3 if n > 1 => {
                    let i = rng.below(n - 1);
                    let j = i + 1 + rng.below((n - i - 1).min(3));
                    let a = col_after_tag(&mut rng, &lines[i]);
                    let b = rng.below(lines[j].toks.len() + 1);
                    t.delete(t.pos(i, lines[i].offset(a)), t.pos(j, lines[j].offset(b)));
                    let tail: Vec<Tok> = lines[j].toks[b..].to_vec();
                    let end = lines[j].end;
                    lines[i].toks.truncate(a);
                    lines[i].toks.extend(tail);
                    lines[i].end = end;
                    lines[i].orig = None;
                    lines.drain(i + 1..=j);
                    log.push(format!("delete {i}:{a}..{j}:{b}"));
                }
                // Enter.
                4 => {
                    let i = rng.below(n);
                    let c = rng.below(lines[i].toks.len() + 1);
                    t.enter(t.pos(i, lines[i].offset(c)));
                    let tail: Vec<Tok> = lines[i].toks.split_off(c);
                    let end = lines[i].end;
                    lines[i].orig = None;
                    lines.insert(
                        i + 1,
                        Line {
                            toks: tail,
                            end,
                            orig: None,
                        },
                    );
                    log.push(format!("enter {i}:{c}"));
                }
                // Join a line with the next.
                5 if n > 1 => {
                    let i = rng.below(n - 1);
                    t.join(i);
                    let next = lines.remove(i + 1);
                    lines[i].toks.extend(next.toks);
                    lines[i].end = next.end;
                    lines[i].orig = None;
                    log.push(format!("join {i}"));
                }
                // Move a line (cut, paste before another).
                6 | 7 if n > 1 => {
                    let i = rng.below(n - 1);
                    let to = rng.below(n - 1);
                    // The cut and the paste are an undo step each.
                    let frag = t.take_lines(i, i + 1, true);
                    let l = lines.remove(i);
                    log.push(format!("cut {i}"));
                    assert_eq!(t.ed.undo_labels().len(), depth + 1, "run {run}: cut");
                    undo.push(std::mem::replace(&mut before, lines.clone()));
                    redo.clear();
                    check(&t, &lines, &log.join("; "));
                    depth = t.ed.undo_labels().len();
                    t.paste_at(&frag, t.pos(to, 0));
                    lines.insert(to, l);
                    log.push(format!("paste before {to}"));
                }
                // Copy a line and paste it before another.
                8 if n > 1 => {
                    let i = rng.below(n - 1);
                    let to = rng.below(n);
                    let frag = t.take_lines(i, i + 1, false);
                    t.paste_at(&frag, t.pos(to, 0));
                    let l = lines[i].clone();
                    lines.insert(to, l);
                    log.push(format!("copy {i} before {to}"));
                }
                // Sort the lines (whole paragraphs move).
                9 => {
                    t.ed.edit_document("Sort", &mut |doc, _| {
                        let mut blocks = std::mem::take(&mut doc.body.blocks);
                        blocks.sort_by_key(|b| b.as_paragraph().map(|p| p.text.clone()));
                        doc.body.blocks = blocks;
                    });
                    lines.sort_by_key(Line::text);
                    log.push("sort".into());
                }
                // Replace All of a word or letter.
                10 => {
                    let what = *rng.pick(&["a", "e", "plain", "ta", "row", "x"]);
                    let with = *rng.pick(&["A", "", "EE", "\u{FFFD}", "pl"]);
                    let count = t.replace_all(what, with);
                    let mut hits = 0usize;
                    let w: Vec<char> = what.chars().collect();
                    for l in &mut lines {
                        let mut out: Vec<Tok> = Vec::new();
                        let mut c = 0usize;
                        let mut edited = false;
                        while c < l.toks.len() {
                            let matches = l.toks.len() - c >= w.len()
                                && l.toks[c..c + w.len()]
                                    .iter()
                                    .map(|t| t.c)
                                    .eq(w.iter().copied());
                            if matches {
                                out.extend(with.chars().map(|c| Tok { c, raw: None }));
                                c += w.len();
                                hits += 1;
                                edited = true;
                            } else {
                                out.push(l.toks[c].clone());
                                c += 1;
                            }
                        }
                        if edited {
                            l.toks = out;
                            l.orig = None;
                        }
                    }
                    assert_eq!(count, hits, "run {run}: replace {what:?}");
                    log.push(format!("replace {what:?} -> {with:?}"));
                }
                // Wildcard Replace All that swaps each U+FFFD with the character after
                // it (groups in another order): every byte goes with its character.
                12 => {
                    let count = t.replace_all_with("(\u{FFFD})(?)", "\\2\\1", true);
                    let mut hits = 0usize;
                    for l in &mut lines {
                        let mut c = 0usize;
                        let mut edited = false;
                        while c + 1 < l.toks.len() {
                            if l.toks[c].c == '\u{FFFD}' {
                                l.toks.swap(c, c + 1);
                                hits += 1;
                                edited = true;
                                c += 2;
                            } else {
                                c += 1;
                            }
                        }
                        if edited {
                            l.orig = None;
                        }
                    }
                    assert_eq!(count, hits, "run {run}: wildcard swap");
                    log.push("wildcard swap".into());
                }
                // Replace All of U+FFFD with ^&^& (the found character twice).
                13 => {
                    let count = t.replace_all_with("\u{FFFD}", "^&^&", false);
                    let mut hits = 0usize;
                    for l in &mut lines {
                        let mut out: Vec<Tok> = Vec::new();
                        for tok in &l.toks {
                            out.push(tok.clone());
                            if tok.c == '\u{FFFD}' {
                                out.push(tok.clone());
                                hits += 1;
                            }
                        }
                        if out.len() != l.toks.len() {
                            l.toks = out;
                            l.orig = None;
                        }
                    }
                    assert_eq!(count, hits, "run {run}: ^&^&");
                    log.push("double".into());
                }
                // Move a line with Keep Text Only.
                14 if n > 1 => {
                    let i = rng.below(n - 1);
                    let to = rng.below(n - 1);
                    let frag = t.take_lines(i, i + 1, true);
                    let l = lines.remove(i);
                    log.push(format!("cut {i}"));
                    undo.push(std::mem::replace(&mut before, lines.clone()));
                    redo.clear();
                    check(&t, &lines, &log.join("; "));
                    depth = t.ed.undo_labels().len();
                    t.ed.sel = aw_model::Selection::caret(t.pos(to, 0));
                    t.ed.paste(&frag, aw_edit::PasteMode::TextOnly);
                    // Word's text of a copy: no optional (soft) hyphens.
                    let mut l = l;
                    if l.toks.iter().any(|t| t.c == aw_model::CH_SOFT_HYPHEN) {
                        l.toks.retain(|t| t.c != aw_model::CH_SOFT_HYPHEN);
                        l.orig = None;
                    }
                    lines.insert(to, l);
                    log.push(format!("paste text only before {to}"));
                }
                // Undo.
                11 => {
                    if t.ed.undo() {
                        let back = undo.pop().expect("an oracle state to undo to");
                        redo.push(std::mem::replace(&mut lines, back));
                    }
                    log.push("undo".into());
                    check(&t, &lines, &log.join("; "));
                    stats[op] += 1;
                    continue;
                }
                // Redo, or save and go on from what was written.
                _ => {
                    if rng.chance(50) && t.ed.redo() {
                        let fwd = redo.pop().expect("an oracle state to redo");
                        undo.push(std::mem::replace(&mut lines, fwd));
                        log.push("redo".into());
                    } else {
                        let fmt = t.fmt.clone();
                        let e = t.save();
                        assert_eq!(
                            e.bytes,
                            expected(&lines, &raws, &fmt),
                            "run {run}, saved after {}",
                            log.join("; ")
                        );
                        assert_eq!(e.raw_unwritten, 0);
                        check_reopen(&e, &lines, &fmt, &format!("run {run}, {}", log.join("; ")));
                        log.push("save".into());
                    }
                    check(&t, &lines, &log.join("; "));
                    stats[op] += 1;
                    continue;
                }
            }
            stats[op] += 1;
            // A step that changed the document is an undo step of its own (and clears
            // Redo), or typing that went into the last one (Undo takes both back; Redo
            // is empty then). One that changed nothing is no step.
            if t.ed.undo_labels().len() > depth {
                undo.push(before);
                redo.clear();
            }
            check(&t, &lines, &log.join("; "));
        }
        // The final save: every byte where it belongs, and every line nobody edited
        // written exactly as the file had it.
        let fmt = t.fmt.clone();
        let e = t.save();
        check_reopen(&e, &lines, &fmt, &format!("run {run}: {}", log.join("; ")));
        let want = expected(&lines, &raws, &fmt);
        assert!(
            e.bytes == want,
            "run {run}: {}\n got {:?}\nwant {:?}",
            log.join("; "),
            String::from_utf8_lossy(&e.bytes),
            String::from_utf8_lossy(&want)
        );
        let enc = t.fmt.encoding;
        // (A Windows-1252 file that became UTF-8 has other bytes for every character.)
        if enc == decoded.encoding {
            let put = |c: char, out: &mut Vec<u8>| put_char(enc, c, out);
            for l in &lines {
                if let Some(o) = l.orig {
                    assert_eq!(
                        line_bytes(l, &raws, &put),
                        file.lines[o].0,
                        "run {run}: line {o} was not edited ({})",
                        log.join("; ")
                    );
                }
            }
        }
    }
    // Every kind of step ran.
    assert!(stats.iter().all(|n| *n > 0), "{stats:?}");
}

#[test]
fn the_generator_makes_the_files_it_means_to() {
    let mut rng = Rng(7);
    for kind in [
        Kind::MostlyUtf8,
        Kind::Windows1252,
        Kind::Utf16Le,
        Kind::Utf16Be,
    ] {
        for _ in 0..20 {
            let f = gen_file(&mut rng, kind);
            let d = decode_text_exact(&f.bytes);
            let (lines, _) = oracle_of(&d);
            assert_eq!(lines.len(), f.lines.len(), "{kind:?} {:?}", f.bytes);
        }
    }
    let _ = Path::new("");
}
