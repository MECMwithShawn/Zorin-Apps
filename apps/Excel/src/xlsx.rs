//! Office Open XML workbooks (.xlsx): cells, formulas, styles, column widths, row heights,
//! frozen panes and merged cells. Parts this app doesn't edit are reported as `lossy`.
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read, Seek, Write};
use std::path::Path;

use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::format;
use crate::formula;
use crate::model::{Cell, ErrKind, FileKind, Rect, Sheet, Style, Value, Workbook, MAX_COLS, MAX_ROWS};

const DEFAULT_FONT: &str = "Calibri";

fn attr(e: &BytesStart, name: &[u8]) -> Option<String> {
    e.attributes().flatten().find(|a| a.key.as_ref() == name || a.key.local_name().as_ref() == name).and_then(|a| a.unescape_value().ok().map(|v| v.into_owned()))
}

fn local(name: &[u8]) -> &[u8] {
    match name.iter().rposition(|b| *b == b':') {
        Some(i) => &name[i + 1..],
        None => name,
    }
}

const MIB: u64 = 1024 * 1024;

/// Zip-bomb guards for workbooks opened from disk. Each limit is checked against the bytes
/// actually inflated (reading stops one byte past what a part may hold), never only against
/// the sizes the zip headers declare.
#[derive(Clone, Copy, Debug)]
struct ZipLimits {
    /// Most entries the archive may list.
    entries: usize,
    /// Largest part read into memory (a worksheet, the shared strings, the styles...).
    part: u64,
    /// Largest total of all the parts read.
    total: u64,
    /// Parts up to this size may have any compression ratio; larger ones must not inflate to
    /// more than `max_ratio` times their compressed size.
    ratio_allowance: u64,
    max_ratio: u64,
}

const LIMITS: ZipLimits = ZipLimits { entries: 10_000, part: 64 * MIB, total: 256 * MIB, ratio_allowance: MIB, max_ratio: 200 };

fn too_large(why: String) -> String {
    format!("This workbook is too large or damaged to open safely ({why}).")
}

/// The parts of a workbook zip, read within `ZipLimits`.
struct Parts<R: Read + Seek> {
    zip: ZipArchive<R>,
    lim: ZipLimits,
    /// Bytes inflated so far.
    read: u64,
}

impl<R: Read + Seek> Parts<R> {
    fn open(reader: R, lim: ZipLimits) -> Result<Self, String> {
        let zip = ZipArchive::new(reader).map_err(|_| "This isn't a valid .xlsx file.".to_string())?;
        if zip.len() > lim.entries {
            return Err(too_large(format!("it lists {} parts; at most {} are allowed", zip.len(), lim.entries)));
        }
        Ok(Self { zip, lim, read: 0 })
    }

    /// A part as text: `None` when it's missing, unreadable or not UTF-8 (as before), an error
    /// when it goes past a limit.
    fn read_part(&mut self, name: &str) -> Result<Option<String>, String> {
        let Ok(mut f) = self.zip.by_name(name) else { return Ok(None) };
        let (size, csize) = (f.size(), f.compressed_size());
        if size > self.lim.part {
            return Err(too_large(format!("{name} unpacks to {size} bytes; a part may hold at most {} MB", self.lim.part / MIB)));
        }
        if size > csize.saturating_mul(self.lim.max_ratio).max(self.lim.ratio_allowance) {
            return Err(too_large(format!("{name} unpacks to {size} bytes from {csize}, more than {} times its packed size", self.lim.max_ratio)));
        }
        if size > self.lim.total.saturating_sub(self.read) {
            return Err(too_large(format!("the parts unpack to more than {} MB in total", self.lim.total / MIB)));
        }
        // `size` is now within every limit. Inflate at most one byte past it, so a part whose
        // data holds more than its header says stops there.
        let mut buf = Vec::with_capacity(size as usize);
        if (&mut f).take(size + 1).read_to_end(&mut buf).is_err() {
            return Ok(None);
        }
        if buf.len() as u64 > size {
            return Err(too_large(format!("{name} is larger than its header says")));
        }
        self.read += buf.len() as u64;
        Ok(String::from_utf8(buf).ok())
    }
}

fn resolve(base_dir: &str, target: &str) -> String {
    if let Some(t) = target.strip_prefix('/') {
        return t.to_string();
    }
    let mut parts: Vec<&str> = base_dir.split('/').filter(|p| !p.is_empty()).collect();
    for seg in target.split('/') {
        match seg {
            ".." => {
                parts.pop();
            }
            "." | "" => {}
            s => parts.push(s),
        }
    }
    parts.join("/")
}

fn rels(xml: &str, base_dir: &str) -> Vec<(String, String, String)> {
    // (Id, Type, resolved target)
    let mut out = Vec::new();
    let mut r = Reader::from_str(xml);
    loop {
        match r.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) if local(e.name().as_ref()) == b"Relationship" => {
                if let (Some(id), Some(t), Some(target)) = (attr(&e, b"Id"), attr(&e, b"Type"), attr(&e, b"Target")) {
                    if attr(&e, b"TargetMode").as_deref() == Some("External") {
                        continue;
                    }
                    out.push((id, t, resolve(base_dir, &target)));
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    out
}

// ---------------------------------------------------------------- colours

fn hex_color(s: &str) -> Option<u32> {
    let s = s.trim_start_matches('#');
    let s = if s.len() == 8 { &s[2..] } else { s };
    u32::from_str_radix(s, 16).ok().filter(|_| s.len() == 6)
}

const INDEXED: [u32; 64] = [
    0x000000, 0xFFFFFF, 0xFF0000, 0x00FF00, 0x0000FF, 0xFFFF00, 0xFF00FF, 0x00FFFF, 0x000000, 0xFFFFFF, 0xFF0000, 0x00FF00,
    0x0000FF, 0xFFFF00, 0xFF00FF, 0x00FFFF, 0x800000, 0x008000, 0x000080, 0x808000, 0x800080, 0x008080, 0xC0C0C0, 0x808080,
    0x9999FF, 0x993366, 0xFFFFCC, 0xCCFFFF, 0x660066, 0xFF8080, 0x0066CC, 0xCCCCFF, 0x000080, 0xFF00FF, 0xFFFF00, 0x00FFFF,
    0x800080, 0x800000, 0x008080, 0x0000FF, 0x00CCFF, 0xCCFFFF, 0xCCFFCC, 0xFFFF99, 0x99CCFF, 0xFF99CC, 0xCC99FF, 0xFFCC99,
    0x3366FF, 0x33CCCC, 0x99CC00, 0xFFCC00, 0xFF9900, 0xFF6600, 0x666699, 0x969696, 0x003366, 0x339966, 0x003300, 0x333300,
    0x993300, 0x993366, 0x333399, 0x333333,
];

fn apply_tint(rgb: u32, tint: f64) -> u32 {
    if tint == 0.0 {
        return rgb;
    }
    let (r, g, b) = (((rgb >> 16) & 255) as f64 / 255.0, ((rgb >> 8) & 255) as f64 / 255.0, (rgb & 255) as f64 / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let mut l = (max + min) / 2.0;
    let d = max - min;
    let (mut h, s) = if d == 0.0 {
        (0.0, 0.0)
    } else {
        let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
        let h = if max == r {
            (g - b) / d + if g < b { 6.0 } else { 0.0 }
        } else if max == g {
            (b - r) / d + 2.0
        } else {
            (r - g) / d + 4.0
        };
        (h / 6.0, s)
    };
    l = if tint < 0.0 { l * (1.0 + tint) } else { l * (1.0 - tint) + tint };
    let hue = |p: f64, q: f64, mut t: f64| {
        if t < 0.0 {
            t += 1.0;
        }
        if t > 1.0 {
            t -= 1.0;
        }
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    let (r, g, b) = if s == 0.0 {
        (l, l, l)
    } else {
        let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
        let p = 2.0 * l - q;
        h = h.rem_euclid(1.0);
        (hue(p, q, h + 1.0 / 3.0), hue(p, q, h), hue(p, q, h - 1.0 / 3.0))
    };
    let c = |x: f64| ((x * 255.0).round().clamp(0.0, 255.0)) as u32;
    (c(r) << 16) | (c(g) << 8) | c(b)
}

fn theme_colors(xml: &str) -> Vec<u32> {
    // clrScheme order: dk1 lt1 dk2 lt2 accent1..6 hlink folHlink; theme indexes swap the
    // first two pairs (0 = lt1, 1 = dk1, 2 = lt2, 3 = dk2).
    let mut found: Vec<u32> = Vec::new();
    let mut r = Reader::from_str(xml);
    let mut in_scheme = false;
    let mut depth_slot = false;
    loop {
        match r.read_event() {
            Ok(Event::Start(e)) => {
                let n = local(e.name().as_ref()).to_vec();
                if n == b"clrScheme" {
                    in_scheme = true;
                } else if in_scheme && matches!(n.as_slice(), b"dk1" | b"lt1" | b"dk2" | b"lt2" | b"accent1" | b"accent2" | b"accent3" | b"accent4" | b"accent5" | b"accent6" | b"hlink" | b"folHlink") {
                    depth_slot = true;
                }
            }
            Ok(Event::Empty(e)) if in_scheme && depth_slot => {
                let n = local(e.name().as_ref()).to_vec();
                let c = match n.as_slice() {
                    b"srgbClr" => attr(&e, b"val").and_then(|v| hex_color(&v)),
                    b"sysClr" => attr(&e, b"lastClr").and_then(|v| hex_color(&v)),
                    _ => None,
                };
                if let Some(c) = c {
                    found.push(c);
                    depth_slot = false;
                }
            }
            Ok(Event::End(e)) if local(e.name().as_ref()) == b"clrScheme" => break,
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    if found.len() >= 4 {
        found.swap(0, 1);
        found.swap(2, 3);
    }
    found
}

fn color_of(e: &BytesStart, theme: &[u32]) -> Option<u32> {
    if attr(e, b"auto").as_deref() == Some("1") {
        return None;
    }
    let base = if let Some(rgb) = attr(e, b"rgb") {
        hex_color(&rgb)
    } else if let Some(t) = attr(e, b"theme") {
        t.parse::<usize>().ok().and_then(|i| theme.get(i).copied())
    } else if let Some(i) = attr(e, b"indexed") {
        i.parse::<usize>().ok().and_then(|i| INDEXED.get(i).copied())
    } else {
        None
    }?;
    let tint = attr(e, b"tint").and_then(|t| t.parse::<f64>().ok()).unwrap_or(0.0);
    Some(apply_tint(base, tint))
}

// ---------------------------------------------------------------- styles

#[derive(Default, Clone)]
struct Font {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    size: f64,
    color: Option<u32>,
    name: String,
}

fn flag(e: &BytesStart) -> bool {
    !matches!(attr(e, b"val").as_deref(), Some("0") | Some("false") | Some("none"))
}

fn read_styles(xml: &str, theme: &[u32]) -> Vec<Style> {
    let mut numfmts: HashMap<u32, String> = HashMap::new();
    let mut fonts: Vec<Font> = Vec::new();
    let mut fills: Vec<Option<u32>> = Vec::new();
    let mut borders: Vec<u8> = Vec::new();
    let mut xfs: Vec<Style> = Vec::new();
    let mut r = Reader::from_str(xml);
    let mut section = Vec::<u8>::new();
    let mut font = Font::default();
    let mut fill: Option<u32> = None;
    let mut solid = false;
    let mut border = 0u8;
    let mut xf: Option<Style> = None;
    loop {
        let ev = r.read_event();
        let (e, empty) = match &ev {
            Ok(Event::Start(e)) => (Some(e.clone()), false),
            Ok(Event::Empty(e)) => (Some(e.clone()), true),
            Ok(Event::End(end)) => {
                match local(end.name().as_ref()) {
                    b"font" if section == b"fonts" => fonts.push(std::mem::take(&mut font)),
                    b"fill" if section == b"fills" => {
                        fills.push(if solid { fill } else { None });
                        fill = None;
                        solid = false;
                    }
                    b"border" if section == b"borders" => borders.push(std::mem::take(&mut border)),
                    b"xf" if section == b"cellXfs" => xfs.extend(xf.take()),
                    b"fonts" | b"fills" | b"borders" | b"cellXfs" | b"numFmts" => section.clear(),
                    _ => {}
                }
                continue;
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => continue,
        };
        let Some(e) = e else { continue };
        let name = local(e.name().as_ref()).to_vec();
        match name.as_slice() {
            b"numFmts" | b"fonts" | b"fills" | b"borders" | b"cellXfs" | b"cellStyleXfs" | b"dxfs" => {
                if !empty {
                    section = name.clone();
                }
            }
            b"numFmt" if section == b"numFmts" => {
                if let (Some(id), Some(code)) = (attr(&e, b"numFmtId").and_then(|v| v.parse().ok()), attr(&e, b"formatCode")) {
                    numfmts.insert(id, code);
                }
            }
            b"font" if section == b"fonts" && empty => fonts.push(Font::default()),
            b"b" if section == b"fonts" => font.bold = flag(&e),
            b"i" if section == b"fonts" => font.italic = flag(&e),
            b"u" if section == b"fonts" => font.underline = flag(&e),
            b"strike" if section == b"fonts" => font.strike = flag(&e),
            b"sz" if section == b"fonts" => font.size = attr(&e, b"val").and_then(|v| v.parse().ok()).unwrap_or(11.0),
            b"color" if section == b"fonts" => font.color = color_of(&e, theme),
            b"name" if section == b"fonts" => font.name = attr(&e, b"val").unwrap_or_default(),
            b"fill" if section == b"fills" && empty => fills.push(None),
            b"patternFill" if section == b"fills" => solid = attr(&e, b"patternType").as_deref() == Some("solid"),
            b"fgColor" if section == b"fills" => fill = color_of(&e, theme),
            b"border" if section == b"borders" && empty => borders.push(0),
            b"left" | b"right" | b"top" | b"bottom" | b"start" | b"end" if section == b"borders" => {
                if attr(&e, b"style").is_some_and(|s| s != "none") {
                    border |= match name.as_slice() {
                        b"left" | b"start" => 1,
                        b"top" => 2,
                        b"right" | b"end" => 4,
                        _ => 8,
                    };
                }
            }
            b"xf" if section == b"cellXfs" => {
                let num = |k: &[u8]| attr(&e, k).and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
                let f = fonts.get(num(b"fontId")).cloned().unwrap_or_default();
                let fmt_id = num(b"numFmtId") as u32;
                let fmt = numfmts.get(&fmt_id).cloned().or_else(|| format::builtin_format(fmt_id).map(String::from)).unwrap_or_default();
                let style = Style {
                    bold: f.bold,
                    italic: f.italic,
                    underline: f.underline,
                    strike: f.strike,
                    size: if f.size == 0.0 || (f.size - 11.0).abs() < 0.01 { 0 } else { f.size.round().clamp(1.0, 255.0) as u8 },
                    color: f.color.filter(|c| *c != 0),
                    fill: fills.get(num(b"fillId")).copied().flatten(),
                    border: borders.get(num(b"borderId")).copied().unwrap_or(0),
                    fmt: if fmt == "General" { String::new() } else { fmt },
                    font: if f.name.is_empty() || f.name == DEFAULT_FONT { String::new() } else { f.name },
                    ..Default::default()
                };
                if empty {
                    xfs.push(style);
                } else {
                    xf = Some(style);
                }
            }
            b"alignment" if section == b"cellXfs" => {
                if let Some(s) = xf.as_mut() {
                    s.align = match attr(&e, b"horizontal").as_deref() {
                        Some("left") => "left",
                        Some("center") | Some("centerContinuous") => "center",
                        Some("right") => "right",
                        _ => "",
                    }
                    .into();
                    s.valign = match attr(&e, b"vertical").as_deref() {
                        Some("top") => "top",
                        Some("center") => "center",
                        _ => "",
                    }
                    .into();
                    s.wrap = attr(&e, b"wrapText").is_some_and(|v| v == "1" || v == "true");
                }
            }
            _ => {}
        }
    }
    xfs
}

// ---------------------------------------------------------------- reading

fn shared_strings(xml: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut r = Reader::from_str(xml);
    let (mut cur, mut in_si, mut in_t, mut in_rph) = (String::new(), false, false, false);
    loop {
        match r.read_event() {
            Ok(Event::Start(e)) => match local(e.name().as_ref()) {
                b"si" => {
                    in_si = true;
                    cur.clear();
                }
                b"t" if in_si && !in_rph => in_t = true,
                b"rPh" => in_rph = true,
                _ => {}
            },
            Ok(Event::Empty(e)) if local(e.name().as_ref()) == b"si" => out.push(String::new()),
            Ok(Event::Text(t)) if in_t => cur.push_str(&t.unescape().unwrap_or_default()),
            Ok(Event::CData(t)) if in_t => cur.push_str(&String::from_utf8_lossy(&t)),
            Ok(Event::End(e)) => match local(e.name().as_ref()) {
                b"t" => in_t = false,
                b"rPh" => in_rph = false,
                b"si" => {
                    in_si = false;
                    out.push(unescape_xml_codes(&cur));
                }
                _ => {}
            },
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    out
}

/// Excel escapes control characters as _x000D_.
fn unescape_xml_codes(s: &str) -> String {
    if !s.contains("_x") {
        return s.to_string();
    }
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find("_x") {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        if tail.len() >= 7 && tail.as_bytes()[6] == b'_' {
            if let Ok(code) = u32::from_str_radix(&tail[2..6], 16) {
                if let Some(c) = char::from_u32(code) {
                    out.push(c);
                    rest = &tail[7..];
                    continue;
                }
            }
        }
        out.push_str("_x");
        rest = &tail[2..];
    }
    out.push_str(rest);
    out
}

struct SheetCtx<'a> {
    strings: &'a [String],
    styles: &'a [u32],
}

fn read_sheet(xml: &str, book: &mut Workbook, si: usize, ctx: &SheetCtx, lossy: &mut Vec<String>) {
    let mut r = Reader::from_str(xml);
    r.config_mut().trim_text(false);
    let mut shared: HashMap<String, (u32, u32, String)> = HashMap::new();
    // Current cell.
    let (mut row, mut col) = (0u32, 0u32);
    let mut next_row = 0u32;
    let mut t = String::new();
    let mut style = 0u32;
    let mut v_text = String::new();
    let mut f_text: Option<String> = None;
    let mut f_attrs: (Option<String>, Option<String>) = (None, None); // (t, si)
    let mut inline = String::new();
    let mut in_c = false;
    let mut field = 0u8; // 1 v, 2 f, 3 inline t
    let note = |lossy: &mut Vec<String>, what: &str| {
        if !lossy.iter().any(|x| x == what) {
            lossy.push(what.to_string());
        }
    };
    loop {
        let ev = r.read_event();
        match ev {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e)) => {
                let empty = matches!(ev, Ok(Event::Empty(_)));
                match local(e.name().as_ref()) {
                    b"row" => {
                        row = attr(e, b"r").and_then(|v| v.parse::<u32>().ok()).map(|v| v.saturating_sub(1)).unwrap_or(next_row);
                        next_row = row + 1;
                        col = 0;
                        if row < MAX_ROWS {
                            let hidden = attr(e, b"hidden").is_some_and(|v| v == "1" || v == "true");
                            if hidden {
                                book.sheets[si].rows.insert(row, 0.0);
                            } else if let Some(ht) = attr(e, b"ht").and_then(|v| v.parse::<f64>().ok()) {
                                if (ht - 15.0).abs() > 0.3 {
                                    book.sheets[si].rows.insert(row, (ht * 4.0 / 3.0).round() as f32);
                                }
                            }
                        }
                    }
                    b"c" => {
                        if let Some(rf) = attr(e, b"r") {
                            if let Some(rect) = formula::parse_a1(&rf) {
                                row = rect.r1;
                                col = rect.c1;
                            }
                        }
                        t = attr(e, b"t").unwrap_or_default();
                        style = attr(e, b"s").and_then(|v| v.parse::<usize>().ok()).and_then(|i| ctx.styles.get(i).copied()).unwrap_or(0);
                        v_text.clear();
                        inline.clear();
                        f_text = None;
                        f_attrs = (None, None);
                        in_c = true;
                        if empty {
                            finish_cell(book, si, row, col, &t, style, "", None, (None, None), "", ctx, &mut shared);
                            in_c = false;
                            col += 1;
                        }
                    }
                    b"v" if in_c => field = if empty { 0 } else { 1 },
                    b"f" if in_c => {
                        f_attrs = (attr(e, b"t"), attr(e, b"si"));
                        f_text = Some(String::new());
                        field = if empty { 0 } else { 2 };
                    }
                    b"t" if in_c => field = if empty { 0 } else { 3 },
                    b"col" => {
                        let min = attr(e, b"min").and_then(|v| v.parse::<u32>().ok()).unwrap_or(1).max(1);
                        let max = attr(e, b"max").and_then(|v| v.parse::<u32>().ok()).unwrap_or(min).min(MAX_COLS);
                        let hidden = attr(e, b"hidden").is_some_and(|v| v == "1" || v == "true");
                        let width = attr(e, b"width").and_then(|v| v.parse::<f64>().ok());
                        if max >= min && max - min < 2000 {
                            for c in min - 1..max {
                                if hidden {
                                    book.sheets[si].cols.insert(c, 0.0);
                                } else if let Some(w) = width {
                                    let px = (w * 7.0 + 5.0).round() as f32;
                                    if (px - 64.0).abs() > 1.0 {
                                        book.sheets[si].cols.insert(c, px);
                                    }
                                }
                            }
                        }
                    }
                    b"pane" => {
                        if matches!(attr(e, b"state").as_deref(), Some("frozen") | Some("frozenSplit")) {
                            let ys = attr(e, b"ySplit").and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0) as u32;
                            let xs = attr(e, b"xSplit").and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0) as u32;
                            book.sheets[si].freeze = (ys.min(1000), xs.min(200));
                        }
                    }
                    b"sheetView" => {
                        if attr(e, b"showGridLines").is_some_and(|v| v == "0" || v == "false") {
                            book.sheets[si].gridlines = false;
                        }
                    }
                    b"mergeCell" => {
                        if let Some(rect) = attr(e, b"ref").and_then(|v| formula::parse_a1(&v)) {
                            book.sheets[si].merges.push(rect);
                        }
                    }
                    b"conditionalFormatting" => note(lossy, "conditional formatting"),
                    b"dataValidations" => note(lossy, "data validation"),
                    b"hyperlinks" => note(lossy, "hyperlinks"),
                    b"autoFilter" => note(lossy, "filters"),
                    b"sheetProtection" => note(lossy, "sheet protection"),
                    _ => {}
                }
            }
            Ok(Event::Text(ref x)) if field != 0 => {
                let s = x.unescape().map(|c| c.into_owned()).unwrap_or_default();
                match field {
                    1 => v_text.push_str(&s),
                    2 => f_text.get_or_insert_with(String::new).push_str(&s),
                    _ => inline.push_str(&s),
                }
            }
            Ok(Event::End(ref e)) => match local(e.name().as_ref()) {
                b"v" | b"f" | b"t" => field = 0,
                b"c" if in_c => {
                    let fa = std::mem::take(&mut f_attrs);
                    finish_cell(book, si, row, col, &t, style, &v_text, f_text.take(), fa, &inline, ctx, &mut shared);
                    in_c = false;
                    col += 1;
                }
                _ => {}
            },
            Ok(Event::Eof) => break,
            Err(_) => {
                note(lossy, "parts of a sheet that couldn't be read");
                break;
            }
            _ => {}
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn finish_cell(
    book: &mut Workbook,
    si: usize,
    row: u32,
    col: u32,
    t: &str,
    style: u32,
    v: &str,
    f: Option<String>,
    f_attrs: (Option<String>, Option<String>),
    inline: &str,
    ctx: &SheetCtx,
    shared: &mut HashMap<String, (u32, u32, String)>,
) {
    if row >= MAX_ROWS || col >= MAX_COLS {
        return;
    }
    let value = match t {
        "s" => v.trim().parse::<usize>().ok().and_then(|i| ctx.strings.get(i)).map(|s| Value::Str(s.clone())).unwrap_or(Value::Empty),
        "str" => Value::Str(unescape_xml_codes(v)),
        "inlineStr" => Value::Str(unescape_xml_codes(inline)),
        "b" => Value::Bool(v.trim() == "1"),
        "e" => Value::Err(ErrKind::parse(v.trim()).unwrap_or(ErrKind::Value)),
        "d" => format::parse_number(v.trim()).map(|x| Value::Num(x.0)).unwrap_or(Value::Str(v.to_string())),
        _ if v.trim().is_empty() => Value::Empty,
        // Rust parses "NaN", "inf" and "infinity" as numbers; a sheet has no such value, so they load as #NUM!.
        _ => match v.trim().parse::<f64>() {
            Ok(n) if n.is_finite() => Value::Num(n),
            Ok(_) => Value::Err(ErrKind::Num),
            Err(_) => Value::Empty,
        },
    };
    // Shared formulas: the first cell carries the text, the rest are offsets from it.
    let body = match (f, f_attrs.0.as_deref(), f_attrs.1) {
        (Some(text), Some("shared"), Some(si_id)) if !text.trim().is_empty() => {
            shared.insert(si_id, (row, col, text.clone()));
            Some(text)
        }
        (_, Some("shared"), Some(si_id)) => shared.get(&si_id).map(|(r0, c0, text)| formula::shift_formula(text, row as i64 - *r0 as i64, col as i64 - *c0 as i64)),
        (Some(text), _, _) if !text.trim().is_empty() => Some(text),
        _ => None,
    };
    let cell = match body {
        Some(b) => book.file_formula(&b, value, style),
        None => {
            let input = match &value {
                Value::Empty => String::new(),
                Value::Num(n) => format!("{n}"),
                Value::Str(s) => {
                    if s.starts_with('=') || !matches!(format::parse_literal(s).value, Value::Str(_)) {
                        format!("'{s}")
                    } else {
                        s.clone()
                    }
                }
                Value::Bool(b) => if *b { "TRUE" } else { "FALSE" }.into(),
                Value::Err(e) => e.text().into(),
            };
            Cell { input, value, style, formula: None }
        }
    };
    book.put(si, row, col, Some(cell));
}

pub fn read(path: &Path) -> Result<Workbook, String> {
    let mut book = read_saved(path)?;
    crate::eval::recalc(&mut book);
    Ok(book)
}

/// The workbook with the values Excel saved, before recalculating.
pub fn read_saved(path: &Path) -> Result<Workbook, String> {
    read_saved_within(path, LIMITS)
}

fn read_saved_within(path: &Path, lim: ZipLimits) -> Result<Workbook, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let mut zip = Parts::open(BufReader::new(file), lim)?;
    let names: Vec<String> = zip.zip.file_names().filter_map(Result::ok).map(|n| n.into_owned()).collect();
    let mut lossy: Vec<String> = Vec::new();
    for (prefix, what) in [
        ("xl/charts/", "charts"),
        ("xl/drawings/", "drawings and images"),
        ("xl/pivotTables/", "pivot tables"),
        ("xl/tables/", "tables"),
        ("xl/vbaProject.bin", "macros"),
        ("xl/comments", "comments"),
        ("xl/threadedComments/", "comments"),
        ("xl/externalLinks/", "links to other workbooks"),
        ("xl/slicers/", "slicers"),
    ] {
        if names.iter().any(|n| n.starts_with(prefix)) && !lossy.iter().any(|x| x == what) {
            lossy.push(what.into());
        }
    }
    let root_rels = zip.read_part("_rels/.rels")?.map(|x| rels(&x, "")).unwrap_or_default();
    let wb_path = root_rels.iter().find(|r| r.1.ends_with("/officeDocument")).map(|r| r.2.clone()).unwrap_or_else(|| "xl/workbook.xml".into());
    let wb_dir = wb_path.rsplit_once('/').map(|x| x.0.to_string()).unwrap_or_default();
    let wb_xml = zip.read_part(&wb_path)?.ok_or("The workbook part is missing from this file.")?;
    let rels_path = format!("{}/_rels/{}.rels", wb_dir, wb_path.rsplit('/').next().unwrap_or("workbook.xml"));
    let wb_rels = zip.read_part(rels_path.trim_start_matches('/'))?.map(|x| rels(&x, &wb_dir)).unwrap_or_default();
    let target = |kind: &str| wb_rels.iter().find(|r| r.1.ends_with(kind)).map(|r| r.2.clone());

    let theme = target("/theme").map(|p| zip.read_part(&p)).transpose()?.flatten().map(|x| theme_colors(&x)).unwrap_or_default();
    let strings = target("/sharedStrings").map(|p| zip.read_part(&p)).transpose()?.flatten().map(|x| shared_strings(&x)).unwrap_or_default();
    let xf_styles = target("/styles").map(|p| zip.read_part(&p)).transpose()?.flatten().map(|x| read_styles(&x, &theme)).unwrap_or_default();

    // Sheets in workbook order.
    let mut sheets: Vec<(String, String)> = Vec::new();
    let mut active = 0usize;
    let mut r = Reader::from_str(&wb_xml);
    loop {
        match r.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => match local(e.name().as_ref()) {
                b"sheet" => {
                    let name = attr(&e, b"name").unwrap_or_else(|| format!("Sheet{}", sheets.len() + 1));
                    let rid = e.attributes().flatten().find(|a| a.key.local_name().as_ref() == b"id").and_then(|a| a.unescape_value().ok().map(|v| v.into_owned()));
                    if let Some(p) = rid.and_then(|id| wb_rels.iter().find(|r| r.0 == id).map(|r| r.2.clone())) {
                        if attr(&e, b"state").is_some_and(|s| s != "visible") && !lossy.iter().any(|x| x == "hidden sheets") {
                            lossy.push("hidden sheets".into());
                        }
                        sheets.push((name, p));
                    }
                }
                b"workbookView" => active = attr(&e, b"activeTab").and_then(|v| v.parse().ok()).unwrap_or(0),
                b"definedName" if !lossy.iter().any(|x| x == "named ranges") => lossy.push("named ranges".into()),
                b"workbookPr" if attr(&e, b"date1904").is_some_and(|v| v == "1" || v == "true") => lossy.push("the 1904 date system".into()),
                _ => {}
            },
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }

    let mut book = Workbook::empty();
    let style_ids: Vec<u32> = xf_styles.into_iter().map(|s| book.style_id(s)).collect();
    let ctx = SheetCtx { strings: &strings, styles: &style_ids };
    for (name, part) in sheets {
        let Some(xml) = zip.read_part(&part)? else { continue };
        let name = if book.sheet_index(&name).is_some() { book.unique_sheet_name(&name) } else { name };
        book.sheets.push(Sheet::new(&name));
        let si = book.sheets.len() - 1;
        read_sheet(&xml, &mut book, si, &ctx, &mut lossy);
    }
    if book.sheets.is_empty() {
        return Err("This workbook has no worksheets that can be opened.".into());
    }
    if names.iter().any(|n| n.starts_with("xl/chartsheets/")) && !lossy.iter().any(|x| x == "chart sheets") {
        lossy.push("chart sheets".into());
    }
    book.active = active.min(book.sheets.len() - 1);
    book.lossy = lossy;
    book.kind = FileKind::Xlsx;
    book.path = Some(path.to_path_buf());
    Ok(book)
}

// ---------------------------------------------------------------- writing

pub fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\t' | '\n' | '\r' => out.push(ch),
            c if (c as u32) < 0x20 => out.push_str(&format!("_x{:04X}_", c as u32)),
            '\u{FFFE}' | '\u{FFFF}' => {}
            c => out.push(c),
        }
    }
    out
}

fn text_el(s: &str) -> String {
    let space = if s.starts_with([' ', '\t', '\n']) || s.ends_with([' ', '\t', '\n']) { " xml:space=\"preserve\"" } else { "" };
    format!("<t{space}>{}</t>", esc(s))
}

fn num_text(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

fn styles_xml(book: &Workbook) -> String {
    let mut numfmts: Vec<(u32, String)> = Vec::new();
    let mut fonts: Vec<String> = Vec::new();
    let mut fills: Vec<String> = vec!["<fill><patternFill patternType=\"none\"/></fill>".into(), "<fill><patternFill patternType=\"gray125\"/></fill>".into()];
    let mut borders: Vec<String> = vec!["<border><left/><right/><top/><bottom/><diagonal/></border>".into()];
    let mut xfs = Vec::new();
    let find_or_push = |list: &mut Vec<String>, item: String| -> usize {
        match list.iter().position(|x| *x == item) {
            Some(i) => i,
            None => {
                list.push(item);
                list.len() - 1
            }
        }
    };
    for s in &book.styles {
        let fmt_id = match format::builtin_id(&s.fmt) {
            Some(id) => id,
            None => match numfmts.iter().find(|(_, f)| *f == s.fmt) {
                Some((id, _)) => *id,
                None => {
                    let id = 164 + numfmts.len() as u32;
                    numfmts.push((id, s.fmt.clone()));
                    id
                }
            },
        };
        let mut font = String::from("<font>");
        if s.bold {
            font.push_str("<b/>");
        }
        if s.italic {
            font.push_str("<i/>");
        }
        if s.strike {
            font.push_str("<strike/>");
        }
        if s.underline {
            font.push_str("<u/>");
        }
        font.push_str(&format!("<sz val=\"{}\"/>", if s.size == 0 { 11 } else { s.size }));
        match s.color {
            Some(c) => font.push_str(&format!("<color rgb=\"FF{c:06X}\"/>")),
            None => font.push_str("<color theme=\"1\"/>"),
        }
        font.push_str(&format!("<name val=\"{}\"/><family val=\"2\"/>", esc(if s.font.is_empty() { DEFAULT_FONT } else { &s.font })));
        if s.font.is_empty() {
            font.push_str("<scheme val=\"minor\"/>");
        }
        font.push_str("</font>");
        let font_id = find_or_push(&mut fonts, font);
        let fill_id = match s.fill {
            Some(c) => find_or_push(&mut fills, format!("<fill><patternFill patternType=\"solid\"><fgColor rgb=\"FF{c:06X}\"/><bgColor indexed=\"64\"/></patternFill></fill>")),
            None => 0,
        };
        let border_id = if s.border == 0 {
            0
        } else {
            let side = |bit: u8, name: &str| {
                if s.border & bit != 0 {
                    format!("<{name} style=\"thin\"><color indexed=\"64\"/></{name}>")
                } else {
                    format!("<{name}/>")
                }
            };
            find_or_push(&mut borders, format!("<border>{}{}{}{}<diagonal/></border>", side(1, "left"), side(4, "right"), side(2, "top"), side(8, "bottom")))
        };
        let mut xf = format!("<xf numFmtId=\"{fmt_id}\" fontId=\"{font_id}\" fillId=\"{fill_id}\" borderId=\"{border_id}\" xfId=\"0\"");
        if fmt_id != 0 {
            xf.push_str(" applyNumberFormat=\"1\"");
        }
        if font_id != 0 {
            xf.push_str(" applyFont=\"1\"");
        }
        if fill_id != 0 {
            xf.push_str(" applyFill=\"1\"");
        }
        if border_id != 0 {
            xf.push_str(" applyBorder=\"1\"");
        }
        if !s.align.is_empty() || !s.valign.is_empty() || s.wrap {
            xf.push_str(" applyAlignment=\"1\"><alignment");
            if !s.align.is_empty() {
                xf.push_str(&format!(" horizontal=\"{}\"", s.align));
            }
            if !s.valign.is_empty() {
                xf.push_str(&format!(" vertical=\"{}\"", s.valign));
            }
            if s.wrap {
                xf.push_str(" wrapText=\"1\"");
            }
            xf.push_str("/></xf>");
        } else {
            xf.push_str("/>");
        }
        xfs.push(xf);
    }
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<styleSheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\">");
    if !numfmts.is_empty() {
        out.push_str(&format!("<numFmts count=\"{}\">", numfmts.len()));
        for (id, f) in &numfmts {
            out.push_str(&format!("<numFmt numFmtId=\"{id}\" formatCode=\"{}\"/>", esc(f)));
        }
        out.push_str("</numFmts>");
    }
    out.push_str(&format!("<fonts count=\"{}\">{}</fonts>", fonts.len(), fonts.concat()));
    out.push_str(&format!("<fills count=\"{}\">{}</fills>", fills.len(), fills.concat()));
    out.push_str(&format!("<borders count=\"{}\">{}</borders>", borders.len(), borders.concat()));
    out.push_str("<cellStyleXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/></cellStyleXfs>");
    out.push_str(&format!("<cellXfs count=\"{}\">{}</cellXfs>", xfs.len(), xfs.concat()));
    out.push_str("<cellStyles count=\"1\"><cellStyle name=\"Normal\" xfId=\"0\" builtinId=\"0\"/></cellStyles>");
    out.push_str("<dxfs count=\"0\"/><tableStyles count=\"0\" defaultTableStyle=\"TableStyleMedium2\" defaultPivotStyle=\"PivotStyleLight16\"/></styleSheet>");
    out
}

fn sheet_xml(book: &Workbook, si: usize, strings: &mut Vec<String>, string_ids: &mut HashMap<String, usize>) -> String {
    let sheet = &book.sheets[si];
    let (rows, cols) = sheet.extent();
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\">");
    let dim = if rows == 0 { "A1".to_string() } else { formula::rect_a1(&Rect::new(0, 0, rows - 1, cols.max(1) - 1)) };
    out.push_str(&format!("<dimension ref=\"{dim}\"/>"));
    out.push_str("<sheetViews><sheetView workbookViewId=\"0\"");
    if !sheet.gridlines {
        out.push_str(" showGridLines=\"0\"");
    }
    if si == book.active {
        out.push_str(" tabSelected=\"1\"");
    }
    let (fr, fc) = sheet.freeze;
    if fr > 0 || fc > 0 {
        let pane = match (fr > 0, fc > 0) {
            (true, true) => "bottomRight",
            (true, false) => "bottomLeft",
            _ => "topRight",
        };
        out.push('>');
        out.push_str("<pane");
        if fc > 0 {
            out.push_str(&format!(" xSplit=\"{fc}\""));
        }
        if fr > 0 {
            out.push_str(&format!(" ySplit=\"{fr}\""));
        }
        out.push_str(&format!(" topLeftCell=\"{}\" activePane=\"{pane}\" state=\"frozen\"/>", formula::a1(fr, fc)));
        out.push_str(&format!("<selection pane=\"{pane}\"/></sheetView>"));
    } else {
        out.push_str("/>");
    }
    out.push_str("</sheetViews><sheetFormatPr defaultRowHeight=\"15\"/>");
    let custom_cols: Vec<(&u32, &f32)> = sheet.cols.iter().collect();
    if !custom_cols.is_empty() {
        out.push_str("<cols>");
        for (c, w) in custom_cols {
            let chars = if *w <= 0.0 { 0.0 } else { ((*w as f64 - 5.0) / 7.0).max(0.5) };
            out.push_str(&format!("<col min=\"{0}\" max=\"{0}\" width=\"{1:.2}\" customWidth=\"1\"{2}/>", c + 1, if *w <= 0.0 { 8.43 } else { chars }, if *w <= 0.0 { " hidden=\"1\"" } else { "" }));
        }
        out.push_str("</cols>");
    }
    out.push_str("<sheetData>");
    let mut current_row: Option<u32> = None;
    let open_row = |out: &mut String, r: u32| {
        out.push_str(&format!("<row r=\"{}\"", r + 1));
        if let Some(h) = sheet.rows.get(&r) {
            if *h <= 0.0 {
                out.push_str(" hidden=\"1\"");
            } else {
                out.push_str(&format!(" ht=\"{:.2}\" customHeight=\"1\"", *h as f64 * 0.75));
            }
        }
        out.push('>');
    };
    // Rows that only have a custom height still need a <row> element.
    let mut height_rows = sheet.rows.keys().copied().filter(|r| !sheet.cells.range((*r, 0)..=(*r, MAX_COLS)).any(|_| true)).peekable();
    for (&(r, c), cell) in &sheet.cells {
        while let Some(&hr) = height_rows.peek() {
            if hr >= r {
                break;
            }
            if let Some(cr) = current_row.take() {
                let _ = cr;
                out.push_str("</row>");
            }
            open_row(&mut out, hr);
            out.push_str("</row>");
            height_rows.next();
        }
        if current_row != Some(r) {
            if current_row.is_some() {
                out.push_str("</row>");
            }
            open_row(&mut out, r);
            current_row = Some(r);
        }
        let reference = formula::a1(r, c);
        let s_attr = if cell.style != 0 { format!(" s=\"{}\"", cell.style) } else { String::new() };
        if cell.is_formula() {
            let body = formula::for_file(&cell.input[1..]);
            let (t, v) = match &cell.value {
                Value::Num(n) => ("", format!("<v>{}</v>", num_text(*n))),
                Value::Str(s) => (" t=\"str\"", format!("<v>{}</v>", esc(s))),
                Value::Bool(b) => (" t=\"b\"", format!("<v>{}</v>", *b as u8)),
                Value::Err(ErrKind::Circ) => ("", String::new()),
                Value::Err(e) => (" t=\"e\"", format!("<v>{}</v>", e.text())),
                Value::Empty => ("", String::new()),
            };
            out.push_str(&format!("<c r=\"{reference}\"{s_attr}{t}><f>{}</f>{v}</c>", esc(&body)));
        } else {
            match &cell.value {
                Value::Empty => out.push_str(&format!("<c r=\"{reference}\"{s_attr}/>")),
                Value::Num(n) => out.push_str(&format!("<c r=\"{reference}\"{s_attr}><v>{}</v></c>", num_text(*n))),
                Value::Str(s) => {
                    let id = *string_ids.entry(s.clone()).or_insert_with(|| {
                        strings.push(s.clone());
                        strings.len() - 1
                    });
                    out.push_str(&format!("<c r=\"{reference}\"{s_attr} t=\"s\"><v>{id}</v></c>"));
                }
                Value::Bool(b) => out.push_str(&format!("<c r=\"{reference}\"{s_attr} t=\"b\"><v>{}</v></c>", *b as u8)),
                Value::Err(e) => out.push_str(&format!("<c r=\"{reference}\"{s_attr} t=\"e\"><v>{}</v></c>", e.text())),
            }
        }
    }
    if current_row.is_some() {
        out.push_str("</row>");
    }
    for hr in height_rows {
        open_row(&mut out, hr);
        out.push_str("</row>");
    }
    out.push_str("</sheetData>");
    if !sheet.merges.is_empty() {
        out.push_str(&format!("<mergeCells count=\"{}\">", sheet.merges.len()));
        for m in &sheet.merges {
            out.push_str(&format!("<mergeCell ref=\"{}\"/>", formula::rect_a1(m)));
        }
        out.push_str("</mergeCells>");
    }
    out.push_str("<pageMargins left=\"0.7\" right=\"0.7\" top=\"0.75\" bottom=\"0.75\" header=\"0.3\" footer=\"0.3\"/></worksheet>");
    out
}

pub fn write(book: &Workbook, path: &Path) -> Result<(), String> {
    let mut strings = Vec::new();
    let mut string_ids = HashMap::new();
    let sheets: Vec<String> = (0..book.sheets.len()).map(|i| sheet_xml(book, i, &mut strings, &mut string_ids)).collect();
    let mut parts: Vec<(String, String)> = Vec::new();
    let mut types = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/>");
    for i in 0..sheets.len() {
        types.push_str(&format!("<Override PartName=\"/xl/worksheets/sheet{}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>", i + 1));
    }
    types.push_str("<Override PartName=\"/xl/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml\"/><Override PartName=\"/xl/sharedStrings.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sharedStrings+xml\"/><Override PartName=\"/docProps/app.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.extended-properties+xml\"/></Types>");
    parts.push(("[Content_Types].xml".into(), types));
    parts.push(("_rels/.rels".into(), "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"xl/workbook.xml\"/><Relationship Id=\"rId2\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/extended-properties\" Target=\"docProps/app.xml\"/></Relationships>".into()));
    parts.push(("docProps/app.xml".into(), format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Properties xmlns=\"http://schemas.openxmlformats.org/officeDocument/2006/extended-properties\"><Application>Axentra Excel</Application><AppVersion>{}</AppVersion></Properties>", env!("CARGO_PKG_VERSION").split('.').take(2).collect::<Vec<_>>().join("."))));
    let mut wb = format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><bookViews><workbookView activeTab=\"{}\"/></bookViews><sheets>", book.active);
    let mut wb_rels = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">");
    for (i, s) in book.sheets.iter().enumerate() {
        wb.push_str(&format!("<sheet name=\"{}\" sheetId=\"{}\" r:id=\"rId{}\"/>", esc(&s.name), i + 1, i + 1));
        wb_rels.push_str(&format!("<Relationship Id=\"rId{}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet{}.xml\"/>", i + 1, i + 1));
    }
    let n = book.sheets.len();
    wb.push_str("</sheets><calcPr calcId=\"191029\" fullCalcOnLoad=\"1\"/></workbook>");
    wb_rels.push_str(&format!("<Relationship Id=\"rId{}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/><Relationship Id=\"rId{}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/sharedStrings\" Target=\"sharedStrings.xml\"/></Relationships>", n + 1, n + 2));
    parts.push(("xl/workbook.xml".into(), wb));
    parts.push(("xl/_rels/workbook.xml.rels".into(), wb_rels));
    parts.push(("xl/styles.xml".into(), styles_xml(book)));
    for (i, x) in sheets.into_iter().enumerate() {
        parts.push((format!("xl/worksheets/sheet{}.xml", i + 1), x));
    }
    let mut sst = format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<sst xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" count=\"{0}\" uniqueCount=\"{0}\">", strings.len());
    for s in &strings {
        sst.push_str(&format!("<si>{}</si>", text_el(s)));
    }
    sst.push_str("</sst>");
    parts.push(("xl/sharedStrings.xml".into(), sst));

    crate::files::atomic_write(path, |f| {
        let mut zip = ZipWriter::new(f);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for (name, body) in &parts {
            zip.start_file(name.as_str(), opts).map_err(|e| e.to_string())?;
            zip.write_all(body.as_bytes()).map_err(|e| e.to_string())?;
        }
        zip.finish().map_err(|e| e.to_string())?;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_keeps_values_formulas_and_styles() {
        let dir = std::env::temp_dir().join(format!("axx-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("round.xlsx");
        let mut b = Workbook::new();
        let mut tx = b.begin(0);
        for (r, c, t) in [(0, 0, "Item"), (0, 1, "Qty"), (1, 0, "Pens"), (1, 1, "4"), (2, 0, "Ink"), (2, 1, "$3.50"), (3, 1, "=SUM(B2:B3)"), (4, 0, "=IFS(B4>5,\"big\",TRUE,\"small\")"), (5, 0, " spaced ")] {
            b.set_input(&mut tx, r, c, t).unwrap();
        }
        let bold = b.style_id(Style { bold: true, fill: Some(0x1F4E78), color: Some(0xFFFFFF), border: 15, ..Default::default() });
        b.sheets[0].cells.get_mut(&(0, 0)).unwrap().style = bold;
        b.sheets[0].cols.insert(0, 120.0);
        b.sheets[0].rows.insert(9, 40.0);
        b.sheets[0].freeze = (1, 0);
        b.sheets[0].merges.push(Rect::new(7, 0, 7, 2));
        b.sheets.push(Sheet::new("Other Data"));
        let mut tx = b.begin(1);
        b.set_input(&mut tx, 0, 0, "='Sheet1'!B4*2").unwrap();
        crate::eval::recalc(&mut b);
        write(&b, &path).unwrap();
        let back = read(&path).unwrap();
        assert_eq!(back.sheets.len(), 2);
        let s = &back.sheets[0];
        assert_eq!(s.cells[&(3, 1)].input, "=SUM(B2:B3)");
        assert_eq!(s.cells[&(3, 1)].value, Value::Num(7.5));
        assert_eq!(s.cells[&(4, 0)].input, "=IFS(B4>5,\"big\",TRUE,\"small\")");
        assert_eq!(s.cells[&(4, 0)].value, Value::Str("big".into()));
        assert_eq!(s.cells[&(5, 0)].value, Value::Str(" spaced ".into()));
        assert_eq!(back.style(s.cells[&(2, 1)].style).fmt, "\"$\"#,##0.00");
        let st = back.style(s.cells[&(0, 0)].style);
        assert!(st.bold && st.fill == Some(0x1F4E78) && st.color == Some(0xFFFFFF) && st.border == 15);
        assert_eq!(s.cols.get(&0).copied(), Some(120.0));
        assert_eq!(s.rows.get(&9).copied(), Some(40.0));
        assert_eq!(s.freeze, (1, 0));
        assert_eq!(s.merges, vec![Rect::new(7, 0, 7, 2)]);
        assert_eq!(back.sheets[1].cells[&(0, 0)].value, Value::Num(15.0));
        assert!(back.lossy.is_empty());
        std::fs::remove_dir_all(dir).ok();
    }

    /// AXX_SAMPLES=dir cargo test samples -- --ignored --nocapture
    /// Recalculates real workbooks against the values Excel saved, then round-trips them.
    #[test]
    #[ignore]
    fn samples() {
        let Some(dir) = std::env::var_os("AXX_SAMPLES") else { return };
        let mut files: Vec<_> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "xlsx")).collect();
        files.sort();
        for path in files {
            let t = std::time::Instant::now();
            let saved = read_saved(&path).unwrap();
            let mut book = read_saved(&path).unwrap();
            crate::eval::recalc(&mut book);
            let (mut formulas, mut unsupported, mut differ) = (0, 0, Vec::new());
            for (si, s) in book.sheets.iter().enumerate() {
                for (k, c) in &s.cells {
                    let Some(f) = &c.formula else { continue };
                    formulas += 1;
                    if !f.supported {
                        unsupported += 1;
                        continue;
                    }
                    let before = &saved.sheets[si].cells[k].value;
                    let same = match (before, &c.value) {
                        (Value::Num(a), Value::Num(b)) => (a - b).abs() <= 1e-9 * a.abs().max(1.0),
                        (a, b) => a == b,
                    };
                    if !same {
                        differ.push(format!("{}!{} {} saved {:?} got {:?}", s.name, formula::a1(k.0, k.1), c.input, before, c.value));
                    }
                }
            }
            let cells: usize = book.sheets.iter().map(|s| s.cells.len()).sum();
            println!("{}: {} sheets, {cells} cells, {formulas} formulas ({unsupported} unsupported), lossy {:?}, {:?}", path.file_name().unwrap().to_string_lossy(), book.sheets.len(), book.lossy, t.elapsed());
            for d in differ.iter().take(10) {
                println!("   DIFF {d}");
            }
            let out = std::env::temp_dir().join(format!("axx-rt-{}.xlsx", std::process::id()));
            write(&book, &out).unwrap();
            let back = read(&out).unwrap();
            for (a, b) in book.sheets.iter().zip(&back.sheets) {
                assert_eq!(a.name, b.name);
                assert_eq!(a.cells.len(), b.cells.len(), "cell count on {}", a.name);
                for (k, c) in &a.cells {
                    let d = &b.cells[k];
                    assert_eq!(c.input, d.input, "{}!{}", a.name, formula::a1(k.0, k.1));
                    assert_eq!(book.style(c.style), back.style(d.style), "style {}!{}", a.name, formula::a1(k.0, k.1));
                }
                assert_eq!(a.cols, b.cols);
                assert_eq!(a.rows, b.rows);
                assert_eq!(a.merges, b.merges);
                assert_eq!(a.freeze, b.freeze);
            }
            std::fs::remove_file(out).ok();
        }
    }

    #[test]
    fn tints_like_excel() {
        assert_eq!(apply_tint(0x4472C4, 0.0), 0x4472C4);
        assert_eq!(apply_tint(0x000000, 0.5), 0x808080);
        assert_eq!(apply_tint(0xFFFFFF, -0.5), 0x808080);
    }

    const TOO_LARGE: &str = "This workbook is too large or damaged to open safely";
    const WB: &str = r#"<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="A" sheetId="1" r:id="rId1"/><sheet name="B" sheetId="2" r:id="rId2"/><sheet name="C" sheetId="3" r:id="rId3"/></sheets></workbook>"#;
    const WB_RELS: &str = r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet2.xml"/><Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet3.xml"/></Relationships>"#;

    fn test_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("axx-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Lower-case letters that don't compress much (xorshift64*).
    fn letters(n: usize, mut seed: u64) -> String {
        (0..n)
            .map(|_| {
                seed ^= seed >> 12;
                seed ^= seed << 25;
                seed ^= seed >> 27;
                (b'a' + (seed.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 59) as u8 % 26) as char
            })
            .collect()
    }

    /// A worksheet with A1 = 7, then `filler` in a comment and `rows` extra rows.
    fn sheet(filler: &str, rows: &str) -> Vec<u8> {
        format!(r#"<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1"><v>7</v></c></row>{rows}</sheetData><!--{filler}--></worksheet>"#).into_bytes()
    }

    /// Writes a zip of (name, bytes, stored) to `path`; other parts are deflated at the best level.
    fn zip_file(path: &Path, entries: &[(&str, Vec<u8>, bool)]) {
        let mut zip = ZipWriter::new(File::create(path).unwrap());
        for (name, body, stored) in entries {
            let opts = if *stored { SimpleFileOptions::default().compression_method(CompressionMethod::Stored) } else { SimpleFileOptions::default().compression_method(CompressionMethod::Deflated).compression_level(Some(9)) };
            zip.start_file(*name, opts).unwrap();
            zip.write_all(body).unwrap();
        }
        zip.finish().unwrap();
    }

    fn workbook(s1: (Vec<u8>, bool), s2: Vec<u8>, s3: Vec<u8>) -> Vec<(&'static str, Vec<u8>, bool)> {
        vec![
            ("xl/workbook.xml", WB.as_bytes().to_vec(), true),
            ("xl/_rels/workbook.xml.rels", WB_RELS.as_bytes().to_vec(), true),
            ("xl/worksheets/sheet1.xml", s1.0, s1.1),
            ("xl/worksheets/sheet2.xml", s2, true),
            ("xl/worksheets/sheet3.xml", s3, true),
        ]
    }

    /// A workbook may carry "NaN" or "INF" as a cell's number. Such a value must not reach the evaluator as a
    /// number: MEDIAN, LARGE and SMALL sort and index by it.
    #[test]
    fn non_finite_numbers_in_a_file_do_not_crash_recalculation() {
        let dir = test_dir("nan");
        let path = dir.join("nan.xlsx");
        let rows = r#"<row r="2"><c r="A2"><v>NaN</v></c><c r="B2"><f>MEDIAN(A1:A4)</f></c></row><row r="3"><c r="A3"><v>INF</v></c><c r="B3"><f>LARGE(A1:A4,A2)</f></c></row><row r="4"><c r="A4"><v>3</v></c><c r="B4"><f>SMALL(A1:A4,1)</f></c></row>"#;
        let empty = || sheet("", "");
        zip_file(&path, &workbook((sheet("", rows), true), empty(), empty()));
        let mut book = read(&path).unwrap();
        crate::eval::recalc(&mut book);
        let cells = &book.sheets[0].cells;
        for at in [(1, 0), (2, 0)] {
            assert!(!matches!(cells[&at].value, Value::Num(n) if !n.is_finite()), "{:?}", cells[&at].value);
        }
        assert_eq!(cells[&(1, 0)].value, Value::Err(ErrKind::Num));
        // As in Excel, an error in the range is the result of a function over it.
        assert_eq!(cells[&(3, 1)].value, Value::Err(ErrKind::Num));
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn workbook_zip_limits_apply_to_every_part_read() {
        const SMALL: ZipLimits = ZipLimits { entries: 6, part: 5000, total: 12_000, ratio_allowance: 1000, max_ratio: 10 };
        let dir = test_dir("limits");
        let path = dir.join("w.xlsx");
        let open = |entries: &[(&str, Vec<u8>, bool)]| {
            zip_file(&path, entries);
            read_saved_within(&path, SMALL)
        };
        let refused = |entries: &[(&str, Vec<u8>, bool)], why: &str| match open(entries) {
            Err(e) => assert!(e.starts_with(TOO_LARGE) && e.contains(why), "{e}"),
            Ok(_) => panic!("opened; expected: {why}"),
        };
        let small = || sheet("", "");
        // Within every limit.
        let book = open(&workbook((small(), true), small(), small())).unwrap();
        assert_eq!(book.sheets.len(), 3);
        assert_eq!(book.sheets[0].cells[&(0, 0)].value, Value::Num(7.0));
        // Too many entries, even ones that are never read.
        let mut e = workbook((small(), true), small(), small());
        e.push(("xl/media/a.png", vec![1], true));
        e.push(("xl/media/b.png", vec![2], true));
        refused(&e, "at most 6 are allowed");
        // One part over the part limit.
        refused(&workbook((sheet(&letters(4900, 1), ""), true), small(), small()), "xl/worksheets/sheet1.xml unpacks to");
        // Parts that each fit but not together.
        let mid = |seed| sheet(&letters(3700, seed), "");
        refused(&workbook((mid(2), true), mid(3), mid(4)), "in total");
        // A part above the allowance that compresses too well...
        refused(&workbook((sheet(&"a".repeat(4000), ""), false), small(), small()), "times its packed size");
        // ...while a small one may.
        assert!(open(&workbook((sheet(&"a".repeat(800), ""), false), small(), small())).is_ok());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn workbook_limits_hold_against_headers_that_understate_the_size() {
        let dir = test_dir("header");
        let path = dir.join("w.xlsx");
        zip_file(&path, &workbook((sheet(&letters(900, 5), ""), true), sheet("", ""), sheet("", "")));
        // Claim 10 bytes for sheet1.xml in its local header (size at offset 22) and in the central
        // directory (offset 24).
        let mut bytes = std::fs::read(&path).unwrap();
        let name = b"xl/worksheets/sheet1.xml";
        let local = bytes.windows(name.len()).position(|w| w == name).unwrap() - 30;
        assert_eq!(&bytes[local..local + 4], b"PK\x03\x04");
        bytes[local + 22..local + 26].copy_from_slice(&10u32.to_le_bytes());
        let central = bytes.windows(name.len()).rposition(|w| w == name).unwrap() - 46;
        assert_eq!(&bytes[central..central + 4], b"PK\x01\x02");
        bytes[central + 24..central + 28].copy_from_slice(&10u32.to_le_bytes());
        std::fs::write(&path, &bytes).unwrap();
        // Either refused, or the part is left out as unreadable: never read past its 10 bytes.
        match read_saved_within(&path, LIMITS) {
            Err(e) => assert!(e.starts_with(TOO_LARGE) && e.contains("larger than its header says"), "{e}"),
            Ok(book) => assert_eq!(book.sheets.len(), 2),
        }
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_small_workbook_cannot_unpack_to_a_huge_part() {
        // 72 MB of empty rows deflate to well under 1 MB.
        let dir = test_dir("bomb");
        let path = dir.join("bomb.xlsx");
        let rows = "<row/>".repeat(12 * 1024 * 1024);
        zip_file(&path, &workbook((sheet("", &rows), false), sheet("", ""), sheet("", "")));
        assert!(std::fs::metadata(&path).unwrap().len() < 1024 * 1024);
        match read_saved(&path) {
            Err(e) => assert!(e.starts_with(TOO_LARGE), "{e}"),
            Ok(_) => panic!("a 72 MB worksheet from a small file was read"),
        }
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn large_ordinary_workbooks_still_open() {
        // 60,000 rows of three numbers: about 3.6 MB of sheet XML, well past the ratio allowance.
        let dir = test_dir("large");
        let path = dir.join("large.xlsx");
        let mut rows = String::new();
        for r in 2..=60_001u32 {
            rows.push_str(&format!(r#"<row r="{r}"><c r="A{r}"><v>{r}</v></c><c r="B{r}"><v>{}</v></c><c r="C{r}"><v>{}.25</v></c></row>"#, r * 7 % 1000, r % 97));
        }
        assert!(rows.len() > 3_000_000);
        zip_file(&path, &workbook((sheet("", &rows), false), sheet("", ""), sheet("", "")));
        let book = read_saved(&path).unwrap();
        assert_eq!(book.sheets[0].cells.len(), 1 + 3 * 60_000);
        assert_eq!(book.sheets[0].cells[&(60_000, 2)].value, Value::Num(60_001.0 % 97.0 + 0.25));
        std::fs::remove_dir_all(dir).ok();
    }
}
