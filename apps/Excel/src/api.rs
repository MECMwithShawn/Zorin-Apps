//! What the page asks for. Every request names an `op`; edits recalculate the workbook and
//! reply with the cells that changed (or the whole sheet after structural changes).
use std::collections::BTreeMap;
use std::path::PathBuf;

use serde_json::{json, Value as J};

use crate::formula::{self, Axis};
use crate::model::{value_input, Cell, ErrKind, Rect, Sheet, Style, Value, Workbook, MAX_COLS, MAX_ROWS};
use crate::{eval, files, format};

enum Out {
    Cells(Vec<(u32, u32)>),
    Sheet,
    Data(J),
    CellsData(Vec<(u32, u32)>, J),
}

type Res = Result<Out, String>;

pub fn handle(book: &mut Workbook, req: &J) -> J {
    let op = req["op"].as_str().unwrap_or("");
    let styles_before = book.styles.len();
    let active_before = book.active;
    let mut reply = match dispatch(book, op, req) {
        Ok(out) => {
            let changed: Vec<(usize, u32, u32)> = match &out {
                Out::Cells(_) | Out::CellsData(..) | Out::Sheet => eval::recalc(book),
                Out::Data(_) => Vec::new(),
            };
            let active = book.active;
            let mut j = match out {
                Out::Data(d) => d,
                Out::Sheet => json!({ "sheet": sheet_json(book, active) }),
                Out::Cells(keys) | Out::CellsData(keys, _) if book.active != active_before => {
                    let _ = keys;
                    json!({ "sheet": sheet_json(book, active) })
                }
                Out::Cells(keys) => changes(book, keys, &changed),
                Out::CellsData(keys, data) => {
                    let mut j = changes(book, keys, &changed);
                    if let (Some(o), J::Object(d)) = (j.as_object_mut(), data) {
                        o.extend(d);
                    }
                    j
                }
            };
            if j.get("sheet").is_some() || book.styles.len() != styles_before {
                j["styles"] = json!(book.styles);
            }
            j["ok"] = json!(true);
            j
        }
        Err(e) => json!({ "ok": false, "error": e }),
    };
    reply["state"] = state(book);
    reply
}

fn changes(book: &Workbook, mut keys: Vec<(u32, u32)>, changed: &[(usize, u32, u32)]) -> J {
    let active = book.active;
    keys.extend(changed.iter().filter(|k| k.0 == active).map(|k| (k.1, k.2)));
    keys.sort_unstable();
    keys.dedup();
    if keys.len() > 50_000 {
        return json!({ "sheet": sheet_json(book, active) });
    }
    json!({ "changes": keys.iter().map(|&(r, c)| cell_json(book, active, r, c)).collect::<Vec<_>>() })
}

pub fn state(book: &Workbook) -> J {
    json!({
        "title": book.title(),
        "path": book.path.as_ref().map(|p| p.display().to_string()),
        "kind": book.kind,
        "dirty": book.dirty,
        "sheets": book.sheets.iter().map(|s| s.name.clone()).collect::<Vec<_>>(),
        "active": book.active,
        "undo": book.undo.last().map(|u| u.label().to_string()),
        "redo": book.redo.last().map(|u| u.label().to_string()),
        "lossy": book.lossy,
        "pristine": book.is_pristine(),
    })
}

/// [row, col, shown text, style, kind, number?, typed text?]
fn cell_json(book: &Workbook, si: usize, r: u32, c: u32) -> J {
    let Some(cell) = book.sheets[si].cells.get(&(r, c)) else { return json!([r, c, null]) };
    let shown = book.display(cell);
    // Dates from files are stored as serial numbers; the formula bar shows them as dates.
    let fmt = &book.style(cell.style).fmt;
    let input = match cell.value {
        Value::Num(n) if !cell.is_formula() && format::is_date_format(fmt) && cell.input.parse::<f64>().is_ok() => {
            format::format_number(n, if n.fract() == 0.0 { "m/d/yyyy" } else if n < 1.0 { "h:mm:ss AM/PM" } else { "m/d/yyyy h:mm:ss AM/PM" })
        }
        _ => cell.input.clone(),
    };
    let (kind, num) = match &cell.value {
        Value::Num(n) => ("n", json!(n)),
        Value::Str(_) => ("s", J::Null),
        Value::Bool(_) => ("b", J::Null),
        Value::Err(_) => ("e", J::Null),
        Value::Empty => ("", J::Null),
    };
    if input != shown {
        json!([r, c, shown, cell.style, kind, num, input])
    } else if !num.is_null() {
        json!([r, c, shown, cell.style, kind, num])
    } else {
        json!([r, c, shown, cell.style, kind])
    }
}

pub fn sheet_json(book: &Workbook, si: usize) -> J {
    let s = &book.sheets[si];
    json!({
        "index": si,
        "name": s.name,
        "cells": s.cells.keys().map(|&(r, c)| cell_json(book, si, r, c)).collect::<Vec<_>>(),
        "cols": s.cols.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>(),
        "rows": s.rows.iter().map(|(k, v)| json!([k, v])).collect::<Vec<_>>(),
        "freeze": [s.freeze.0, s.freeze.1],
        "merges": s.merges,
        "gridlines": s.gridlines,
        "extent": [s.extent().0, s.extent().1],
    })
}

fn rect(j: &J) -> Result<Rect, String> {
    let a: [u32; 4] = serde_json::from_value(j.clone()).map_err(|_| "A cell range is missing.".to_string())?;
    Ok(Rect::from(a))
}

fn num(j: &J, key: &str) -> Result<u32, String> {
    j[key].as_u64().map(|v| v as u32).ok_or_else(|| format!("{key} is missing"))
}

fn axis(j: &J) -> Axis {
    if j["axis"].as_str() == Some("cols") {
        Axis::Cols
    } else {
        Axis::Rows
    }
}

fn dispatch(book: &mut Workbook, op: &str, req: &J) -> Res {
    match op {
        "init" => Ok(Out::Data(json!({
            "sheet": sheet_json(book, book.active),
            "styles": book.styles,
            "functions": eval::FUNCTIONS.iter().map(|f| json!([f.0, f.1, f.2])).collect::<Vec<_>>(),
            "recent": files::recent(),
            "version": env!("CARGO_PKG_VERSION"),
        }))),
        "state" => Ok(Out::Data(json!({}))),
        "recent" => Ok(Out::Data(json!({ "recent": files::recent() }))),
        "sheet" => {
            let i = num(req, "index")? as usize;
            if i >= book.sheets.len() {
                return Err("That sheet doesn't exist.".into());
            }
            book.active = i;
            Ok(Out::Data(json!({ "sheet": sheet_json(book, i), "styles": book.styles })))
        }
        "edit" => edit(book, req),
        "style" => style(book, rect(&req["rect"])?, &req["patch"]),
        "clear" => clear(book, rect(&req["rect"])?, req["what"].as_str().unwrap_or("contents")),
        "paste" => {
            let src = &req["src"];
            let si = src["sheet"].as_u64().map(|v| v as usize).filter(|v| *v < book.sheets.len()).ok_or("The copied cells are gone.")?;
            paste(book, si, rect(&src["rect"])?, rect(&req["dst"])?, req["cut"].as_bool().unwrap_or(false), req["mode"].as_str().unwrap_or("all"))
        }
        "pasteText" => paste_text(book, rect(&req["dst"])?, req["text"].as_str().unwrap_or("")),
        "fill" => fill(book, rect(&req["src"])?, rect(&req["dst"])?),
        "insert" => insert(book, axis(req), num(req, "at")?, num(req, "count")?.max(1) as i64),
        "delete" => insert(book, axis(req), num(req, "at")?, -(num(req, "count")?.max(1) as i64)),
        "resize" => {
            let si = book.active;
            let ax = axis(req);
            let idx: Vec<u32> = serde_json::from_value(req["indices"].clone()).unwrap_or_default();
            if idx.is_empty() {
                return Ok(Out::Data(json!({})));
            }
            book.snapshot_meta(si, if ax == Axis::Rows { "Row height" } else { "Column width" });
            let size = req["size"].as_f64().map(|v| v.clamp(0.0, 2000.0) as f32);
            let map = if ax == Axis::Rows { &mut book.sheets[si].rows } else { &mut book.sheets[si].cols };
            for i in idx {
                match size {
                    Some(s) => {
                        map.insert(i, s);
                    }
                    None => {
                        map.remove(&i);
                    }
                }
            }
            Ok(Out::Sheet)
        }
        "freeze" => {
            let si = book.active;
            book.snapshot_meta(si, "Freeze panes");
            book.sheets[si].freeze = (num(req, "rows")?.min(MAX_ROWS - 1), num(req, "cols")?.min(MAX_COLS - 1));
            Ok(Out::Sheet)
        }
        "gridlines" => {
            let si = book.active;
            book.snapshot_meta(si, "Gridlines");
            book.sheets[si].gridlines = req["on"].as_bool().unwrap_or(true);
            Ok(Out::Sheet)
        }
        "merge" => merge(book, rect(&req["rect"])?, req["center"].as_bool().unwrap_or(true)),
        "unmerge" => {
            let r = rect(&req["rect"])?;
            let si = book.active;
            if !book.sheets[si].merges.iter().any(|m| m.intersects(&r)) {
                return Ok(Out::Data(json!({})));
            }
            book.snapshot_meta(si, "Unmerge cells");
            book.sheets[si].merges.retain(|m| !m.intersects(&r));
            Ok(Out::Sheet)
        }
        "sort" => sort(book, rect(&req["rect"])?, num(req, "col")?, req["desc"].as_bool().unwrap_or(false), req["header"].as_bool().unwrap_or(false)),
        "find" => {
            let matches = find(book, req);
            Ok(Out::Data(json!({ "matches": matches.iter().map(|m| json!([m.0, m.1, m.2])).collect::<Vec<_>>() })))
        }
        "replace" => replace(book, req),
        "autosum" => autosum(book, rect(&req["rect"])?, req["func"].as_str().unwrap_or("SUM")),
        "undo" | "redo" => {
            let step = if op == "undo" { book.undo_step() } else { book.redo_step() };
            match step {
                None => Ok(Out::Data(json!({}))),
                Some(true) => Ok(Out::Sheet),
                Some(false) => {
                    let list = if op == "undo" { &book.redo } else { &book.undo };
                    match list.last() {
                        Some(crate::model::Undo::Cells { cells, .. }) => Ok(Out::Cells(cells.iter().map(|x| x.0).collect())),
                        _ => Ok(Out::Sheet),
                    }
                }
            }
        }
        "addSheet" => {
            book.snapshot("Insert sheet");
            let name = book.next_sheet_name();
            let at = (book.active + 1).min(book.sheets.len());
            book.sheets.insert(at, Sheet::new(&name));
            book.active = at;
            Ok(Out::Sheet)
        }
        "duplicateSheet" => {
            let i = num(req, "index")? as usize;
            let src = book.sheets.get(i).cloned().ok_or("That sheet doesn't exist.")?;
            book.snapshot("Duplicate sheet");
            let mut copy = src;
            copy.name = book.unique_sheet_name(&copy.name);
            book.sheets.insert(i + 1, copy);
            book.active = i + 1;
            Ok(Out::Sheet)
        }
        "renameSheet" => {
            let i = num(req, "index")? as usize;
            let name = req["name"].as_str().unwrap_or("").trim().to_string();
            check_sheet_name(book, i, &name)?;
            let old = book.sheets.get(i).ok_or("That sheet doesn't exist.")?.name.clone();
            if old == name {
                return Ok(Out::Data(json!({})));
            }
            book.snapshot("Rename sheet");
            book.rewrite_formulas(|body, _| formula::rename_sheet(body, &old, Some(&name)));
            book.sheets[i].name = name;
            Ok(Out::Sheet)
        }
        "deleteSheet" => {
            let i = num(req, "index")? as usize;
            if book.sheets.len() <= 1 {
                return Err("A workbook needs at least one sheet.".into());
            }
            let old = book.sheets.get(i).ok_or("That sheet doesn't exist.")?.name.clone();
            book.snapshot("Delete sheet");
            book.sheets.remove(i);
            book.rewrite_formulas(|body, _| formula::rename_sheet(body, &old, None));
            if book.active > i {
                book.active -= 1;
            }
            book.active = book.active.min(book.sheets.len() - 1);
            Ok(Out::Sheet)
        }
        "moveSheet" => {
            let from = num(req, "from")? as usize;
            let to = (num(req, "to")? as usize).min(book.sheets.len().saturating_sub(1));
            if from >= book.sheets.len() || from == to {
                return Ok(Out::Data(json!({})));
            }
            book.snapshot("Move sheet");
            let s = book.sheets.remove(from);
            book.sheets.insert(to, s);
            book.active = to;
            Ok(Out::Sheet)
        }
        "new" => {
            *book = Workbook::new();
            Ok(Out::Sheet)
        }
        "open" => {
            let path = PathBuf::from(req["path"].as_str().ok_or("No file was chosen.")?);
            *book = files::open(&path).map_err(|e| format!("Couldn't open {}: {e}", path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()))?;
            Ok(Out::Sheet)
        }
        "save" => {
            let path = match req["path"].as_str() {
                Some(p) => PathBuf::from(p),
                None => book.path.clone().ok_or("Choose where to save this workbook.")?,
            };
            let path = if files::kind_for(&path).is_none() { path.with_extension("xlsx") } else { path };
            let same = book.path.as_deref() == Some(path.as_path());
            if same && !book.lossy.is_empty() && !req["force"].as_bool().unwrap_or(false) {
                return Ok(Out::Data(json!({ "confirm": book.lossy })));
            }
            let kind = files::kind_for(&path);
            let extra_sheets = book.sheets.len() > 1;
            files::save(book, &path)?;
            let notice = match kind {
                Some(crate::model::FileKind::Xlsx) | None => None,
                _ if extra_sheets => Some("Saved the current sheet only. CSV files can't keep formatting, formulas or other sheets."),
                _ => Some("Saved as plain text. CSV files can't keep formatting or formulas."),
            };
            Ok(Out::Data(json!({ "saved": path.display().to_string(), "notice": notice })))
        }
        _ => Err(format!("Unknown request {op}")),
    }
}

fn check_sheet_name(book: &Workbook, index: usize, name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("A sheet name can't be blank.".into());
    }
    if name.chars().count() > 31 {
        return Err("Sheet names can be at most 31 characters.".into());
    }
    if name.contains(['[', ']', ':', '*', '?', '/', '\\']) {
        return Err("Sheet names can't contain [ ] : * ? / \\".into());
    }
    if name.starts_with('\'') || name.ends_with('\'') {
        return Err("Sheet names can't start or end with an apostrophe.".into());
    }
    if name.eq_ignore_ascii_case("history") {
        return Err("“History” is reserved; choose another name.".into());
    }
    if book.sheets.iter().enumerate().any(|(i, s)| i != index && s.name.eq_ignore_ascii_case(name)) {
        return Err(format!("There's already a sheet named “{name}”."));
    }
    Ok(())
}

// ---------------------------------------------------------------- editing

fn edit(book: &mut Workbook, req: &J) -> Res {
    let si = book.active;
    let items: Vec<(u32, u32, String)> = serde_json::from_value(req["cells"].clone()).map_err(|_| "Nothing to change.".to_string())?;
    let mut made = Vec::with_capacity(items.len());
    for (r, c, text) in &items {
        if *r >= MAX_ROWS || *c >= MAX_COLS {
            return Err("That cell is outside the sheet.".into());
        }
        let style = book.cell_style(si, *r, *c);
        made.push((*r, *c, book.make_cell(text, style)?));
    }
    let mut tx = book.begin(si);
    let mut keys = Vec::new();
    for (r, c, cell) in made {
        book.touch(&mut tx, r, c);
        book.put(si, r, c, Some(cell));
        keys.push((r, c));
    }
    let label = if keys.len() == 1 { "Typing" } else { "Edit cells" };
    book.commit(tx, label);
    Ok(Out::Cells(keys))
}

/// Cells a formatting change applies to: the whole block when it's reasonably sized,
/// otherwise its overlap with the used part of the sheet.
fn format_region(book: &Workbook, r: Rect) -> Option<Rect> {
    if r.area() <= 1_000_000 {
        return Some(r);
    }
    let (er, ec) = book.sheets[book.active].extent();
    if er == 0 || ec == 0 || r.r1 >= er || r.c1 >= ec {
        return None;
    }
    let c = Rect { r2: r.r2.min(er - 1), c2: r.c2.min(ec - 1), ..r };
    (c.area() <= 4_000_000).then_some(c)
}

fn patch_style(s: &Style, patch: &J, value: Option<f64>) -> Style {
    let mut s = s.clone();
    let Some(p) = patch.as_object() else { return s };
    for (k, v) in p {
        match k.as_str() {
            "bold" => s.bold = v.as_bool().unwrap_or(false),
            "italic" => s.italic = v.as_bool().unwrap_or(false),
            "underline" => s.underline = v.as_bool().unwrap_or(false),
            "strike" => s.strike = v.as_bool().unwrap_or(false),
            "wrap" => s.wrap = v.as_bool().unwrap_or(false),
            "size" => s.size = v.as_u64().map(|n| if n == 11 { 0 } else { n.clamp(1, 255) as u8 }).unwrap_or(0),
            "color" => s.color = v.as_u64().map(|n| n as u32 & 0xFFFFFF),
            "fill" => s.fill = v.as_u64().map(|n| n as u32 & 0xFFFFFF),
            "align" => s.align = v.as_str().filter(|a| matches!(*a, "left" | "center" | "right")).unwrap_or("").into(),
            "valign" => s.valign = v.as_str().filter(|a| matches!(*a, "top" | "center")).unwrap_or("").into(),
            "fmt" => s.fmt = v.as_str().map(|f| if f.eq_ignore_ascii_case("general") { "" } else { f }).unwrap_or("").into(),
            "font" => s.font = v.as_str().unwrap_or("").into(),
            "borderBits" => s.border = v.as_u64().unwrap_or(0) as u8 & 15,
            "decimals" => s.fmt = format::adjust_decimals(&s.fmt, v.as_i64().unwrap_or(0) as i32, value.unwrap_or(0.0)),
            _ => {}
        }
    }
    s
}

fn style(book: &mut Workbook, r: Rect, patch: &J) -> Res {
    let si = book.active;
    let Some(region) = format_region(book, r) else { return Ok(Out::Cells(Vec::new())) };
    let border = patch.get("border").and_then(|b| b.as_str()).map(String::from);
    let mut tx = book.begin(si);
    let mut keys = Vec::new();
    let mut cache: BTreeMap<(u32, Option<u64>), u32> = BTreeMap::new();
    let positions: Vec<(u32, u32)> = if region.area() <= 1_000_000 {
        (region.r1..=region.r2).flat_map(|row| (region.c1..=region.c2).map(move |col| (row, col))).collect()
    } else {
        book.sheets[si].cells.range((region.r1, region.c1)..=(region.r2, region.c2)).map(|(k, _)| *k).filter(|k| region.contains(k.0, k.1)).collect()
    };
    for (row, col) in positions {
        let cell = book.sheets[si].cells.get(&(row, col));
        let old = cell.map(|c| c.style).unwrap_or(0);
        let value = cell.and_then(|c| if let Value::Num(n) = c.value { Some(n) } else { None });
        let mut id = *cache.entry((old, value.filter(|_| patch.get("decimals").is_some()).map(f64::to_bits))).or_insert_with(|| {
            let s = patch_style(book.style(old), patch, value);
            book.style_id(s)
        });
        if let Some(b) = &border {
            let mut s = book.style(id).clone();
            let edge = |bit: u8, on: bool| if on { bit } else { 0 };
            s.border = match b.as_str() {
                "none" => 0,
                "all" => 15,
                "outline" => s.border | edge(1, col == r.c1) | edge(2, row == r.r1) | edge(4, col == r.c2) | edge(8, row == r.r2),
                "bottom" => s.border | edge(8, row == r.r2),
                "top" => s.border | edge(2, row == r.r1),
                "left" => s.border | edge(1, col == r.c1),
                "right" => s.border | edge(4, col == r.c2),
                _ => s.border,
            };
            id = book.style_id(s);
        }
        if id != old {
            book.touch(&mut tx, row, col);
            let cell = book.sheets[si].cells.get(&(row, col)).cloned().unwrap_or_default();
            book.put(si, row, col, Some(Cell { style: id, ..cell }));
            keys.push((row, col));
        }
    }
    book.commit(tx, "Format cells");
    Ok(Out::Cells(keys))
}

fn keys_in(sheet: &Sheet, r: Rect) -> Vec<(u32, u32)> {
    if r.height() <= 4096 {
        (r.r1..=r.r2).flat_map(|row| sheet.cells.range((row, r.c1)..=(row, r.c2)).map(|(k, _)| *k)).collect()
    } else {
        sheet.cells.range((r.r1, r.c1)..=(r.r2, r.c2)).map(|(k, _)| *k).filter(|k| r.contains(k.0, k.1)).collect()
    }
}

fn clear(book: &mut Workbook, r: Rect, what: &str) -> Res {
    let si = book.active;
    let keys = keys_in(&book.sheets[si], r);
    let mut tx = book.begin(si);
    for &(row, col) in &keys {
        book.touch(&mut tx, row, col);
        let cell = book.sheets[si].cells[&(row, col)].clone();
        let new = match what {
            "formats" => Some(Cell { style: 0, ..cell }),
            "all" => None,
            _ => Some(Cell { input: String::new(), value: Value::Empty, formula: None, ..cell }),
        };
        book.put(si, row, col, new);
    }
    book.commit(tx, if what == "formats" { "Clear formats" } else { "Clear" });
    Ok(Out::Cells(keys))
}

/// A copy of a cell `dr` rows and `dc` columns away: formulas shift their relative references.
fn moved_copy(book: &mut Workbook, cell: &Cell, dr: i64, dc: i64) -> Cell {
    if cell.is_formula() && (dr != 0 || dc != 0) {
        let body = formula::shift_formula(&cell.input[1..], dr, dc);
        if let Ok(c) = book.make_cell(&format!("={body}"), cell.style) {
            return c;
        }
    }
    cell.clone()
}

fn paste(book: &mut Workbook, src_sheet: usize, src: Rect, dst: Rect, cut: bool, mode: &str) -> Res {
    let si = book.active;
    if src.area() > 4_000_000 {
        return Err("That's too many cells to paste at once.".into());
    }
    let (sh, sw) = (src.height(), src.width());
    let tiles = if !cut && dst.height() % sh == 0 && dst.width() % sw == 0 { (dst.height() / sh, dst.width() / sw) } else { (1, 1) };
    if dst.r1 as u64 + (sh * tiles.0) as u64 > MAX_ROWS as u64 || dst.c1 as u64 + (sw * tiles.1) as u64 > MAX_COLS as u64 {
        return Err("The copied cells don't fit there.".into());
    }
    let src_cells: BTreeMap<(u32, u32), Cell> = keys_in(&book.sheets[src_sheet], src).into_iter().map(|k| (k, book.sheets[src_sheet].cells[&k].clone())).collect();
    let target = Rect::new(dst.r1, dst.c1, dst.r1 + sh * tiles.0 - 1, dst.c1 + sw * tiles.1 - 1);
    if cut {
        if src_sheet == si && src == target {
            return Ok(Out::Cells(Vec::new()));
        }
        book.snapshot("Cut and paste");
        for k in src_cells.keys() {
            book.sheets[src_sheet].cells.remove(k);
        }
        for k in keys_in(&book.sheets[si], target) {
            book.sheets[si].cells.remove(&k);
        }
        let (dr, dc) = (dst.r1 as i64 - src.r1 as i64, dst.c1 as i64 - src.c1 as i64);
        for ((r, c), cell) in src_cells {
            book.sheets[si].cells.insert(((r as i64 + dr) as u32, (c as i64 + dc) as u32), cell);
        }
        let (from, to) = (book.sheets[src_sheet].name.clone(), book.sheets[si].name.clone());
        book.rewrite_formulas(|body, own| formula::move_refs(body, own, &from, src, &to, dr, dc));
        return Ok(Out::Sheet);
    }
    let mut tx = book.begin(si);
    let mut keys = Vec::new();
    for ti in 0..tiles.0 {
        for tj in 0..tiles.1 {
            for r in 0..sh {
                for c in 0..sw {
                    let (sr, sc) = (src.r1 + r, src.c1 + c);
                    let (tr, tc) = (dst.r1 + ti * sh + r, dst.c1 + tj * sw + c);
                    let source = src_cells.get(&(sr, sc));
                    let existing = book.sheets[si].cells.get(&(tr, tc)).cloned();
                    if source.is_none() && existing.is_none() {
                        continue;
                    }
                    let new = match mode {
                        "values" => {
                            let style = existing.as_ref().map(|c| c.style).unwrap_or(0);
                            source.map(|s| Cell { input: value_input(&s.value), value: s.value.clone(), style, formula: None }).or(existing.map(|e| Cell { input: String::new(), value: Value::Empty, formula: None, ..e }))
                        }
                        "formats" => {
                            let style = source.map(|s| s.style).unwrap_or(0);
                            Some(Cell { style, ..existing.unwrap_or_default() })
                        }
                        _ => source.cloned().map(|s| moved_copy(book, &s, tr as i64 - sr as i64, tc as i64 - sc as i64)),
                    };
                    book.touch(&mut tx, tr, tc);
                    book.put(si, tr, tc, new);
                    keys.push((tr, tc));
                }
            }
        }
    }
    book.commit(tx, "Paste");
    Ok(Out::CellsData(keys, json!({ "select": target })))
}

fn paste_text(book: &mut Workbook, dst: Rect, text: &str) -> Res {
    let si = book.active;
    let text = text.strip_suffix("\r\n").or_else(|| text.strip_suffix('\n')).unwrap_or(text);
    let rows = files::split_delimited(text, '\t');
    if rows.is_empty() {
        return Ok(Out::Cells(Vec::new()));
    }
    let total: usize = rows.iter().map(|r| r.len()).sum();
    if total > 2_000_000 {
        return Err("That's too much text to paste at once.".into());
    }
    let mut tx = book.begin(si);
    let mut keys = Vec::new();
    let mut set = |book: &mut Workbook, tx: &mut crate::model::Tx, r: u32, c: u32, t: &str| {
        if r >= MAX_ROWS || c >= MAX_COLS {
            return;
        }
        if book.set_input(tx, r, c, t).is_err() {
            let _ = book.set_input(tx, r, c, &format!("'{t}"));
        }
        keys.push((r, c));
    };
    let single = rows.len() == 1 && rows[0].len() == 1;
    let target = if single && dst.area() > 1 && dst.area() <= 1_000_000 {
        for r in dst.r1..=dst.r2 {
            for c in dst.c1..=dst.c2 {
                set(book, &mut tx, r, c, &rows[0][0]);
            }
        }
        dst
    } else {
        let width = rows.iter().map(|r| r.len()).max().unwrap_or(1) as u32;
        for (i, row) in rows.iter().enumerate() {
            for (j, field) in row.iter().enumerate() {
                set(book, &mut tx, dst.r1 + i as u32, dst.c1 + j as u32, field);
            }
        }
        Rect::new(dst.r1, dst.c1, dst.r1 + rows.len() as u32 - 1, dst.c1 + width - 1)
    };
    book.commit(tx, "Paste");
    Ok(Out::CellsData(keys, json!({ "select": target })))
}

fn list_position(text: &str) -> Option<(usize, usize, bool)> {
    // (list id, index, short form)
    let months = format::month_names();
    let days = format::day_names();
    for (id, list) in [(0usize, &months[..]), (1, &days[..])] {
        for (i, name) in list.iter().enumerate() {
            if name.eq_ignore_ascii_case(text) {
                return Some((id, i, false));
            }
            if name[..3].eq_ignore_ascii_case(text) {
                return Some((id, i, true));
            }
        }
    }
    None
}

fn split_trailing_number(s: &str) -> Option<(&str, i64, usize)> {
    let digits = s.chars().rev().take_while(|c| c.is_ascii_digit()).count();
    if digits == 0 || digits == s.len() || digits > 15 {
        return None;
    }
    let (prefix, n) = s.split_at(s.len() - digits);
    Some((prefix, n.parse().ok()?, digits))
}

fn tidy(n: f64) -> f64 {
    if n.abs() < 1e9 {
        (n * 1e9).round() / 1e9
    } else {
        n
    }
}

/// The value the series continues with, `k` steps past the last source cell.
fn series(book: &Workbook, seq: &[Option<Cell>], k: usize) -> Option<String> {
    let cells: Vec<&Cell> = seq.iter().flatten().collect();
    if cells.len() != seq.len() || cells.iter().any(|c| c.is_formula()) {
        return None;
    }
    let nums: Vec<f64> = cells.iter().filter_map(|c| if let Value::Num(n) = c.value { Some(n) } else { None }).collect();
    if nums.len() == cells.len() {
        let last = *nums.last()?;
        let step = if nums.len() >= 2 {
            (last - nums[0]) / (nums.len() - 1) as f64
        } else if format::is_date_format(&book.style(cells[0].style).fmt) {
            1.0
        } else {
            return None;
        };
        return Some(format!("{}", tidy(last + step * k as f64)));
    }
    let texts: Vec<&str> = cells.iter().filter_map(|c| if let Value::Str(s) = &c.value { Some(s.as_str()) } else { None }).collect();
    if texts.len() != cells.len() {
        return None;
    }
    if let Some(positions) = texts.iter().map(|t| list_position(t)).collect::<Option<Vec<_>>>() {
        let (id, last, short) = *positions.last()?;
        if positions.iter().all(|p| p.0 == id) {
            let len = if id == 0 { 12 } else { 7 };
            let step = if positions.len() >= 2 { (last as i64 - positions[positions.len() - 2].1 as i64).rem_euclid(len) } else { 1 };
            let i = (last as i64 + step * k as i64).rem_euclid(len) as usize;
            let name = if id == 0 { format::month_names()[i] } else { format::day_names()[i] };
            let name = if short { &name[..3] } else { name };
            let sample = texts.last()?;
            return Some(if sample.chars().all(|c| !c.is_lowercase()) { name.to_uppercase() } else { name.to_string() });
        }
    }
    let parts: Vec<(&str, i64, usize)> = texts.iter().map(|t| split_trailing_number(t)).collect::<Option<Vec<_>>>()?;
    let (prefix, last, width) = *parts.last()?;
    if parts.iter().any(|p| p.0 != prefix) {
        return None;
    }
    let step = if parts.len() >= 2 { last - parts[parts.len() - 2].1 } else { 1 };
    let next = last + step * k as i64;
    if next < 0 {
        return None;
    }
    Some(format!("{prefix}{next:0width$}"))
}

fn fill(book: &mut Workbook, src: Rect, dst: Rect) -> Res {
    let si = book.active;
    let vertical = dst.c1 == src.c1 && dst.c2 == src.c2;
    let horizontal = dst.r1 == src.r1 && dst.r2 == src.r2;
    if !(vertical || horizontal) || !(dst.contains(src.r1, src.c1) && dst.contains(src.r2, src.c2)) {
        return Err("Fill needs a range that extends the selection in one direction.".into());
    }
    if dst.area() > 2_000_000 {
        return Err("That's too many cells to fill at once.".into());
    }
    let forward = if vertical { dst.r2 > src.r2 } else { dst.c2 > src.c2 };
    let (lanes, len, new) = if vertical { (src.c1..=src.c2, src.height(), dst.height() - src.height()) } else { (src.r1..=src.r2, src.width(), dst.width() - src.width()) };
    if new == 0 {
        return Ok(Out::Cells(Vec::new()));
    }
    let mut tx = book.begin(si);
    let mut keys = Vec::new();
    for lane in lanes {
        // Source cells in the direction of filling (reversed when filling up or left).
        let pos = |i: u32| -> (u32, u32) {
            let off = if forward { i } else { len - 1 - i };
            if vertical { (src.r1 + off, lane) } else { (lane, src.c1 + off) }
        };
        let seq: Vec<Option<Cell>> = (0..len).map(|i| book.sheets[si].cells.get(&pos(i)).cloned()).collect();
        for k in 1..=new {
            let (tr, tc) = if vertical {
                (if forward { src.r2 + k } else { src.r1 - k }, lane)
            } else {
                (lane, if forward { src.c2 + k } else { src.c1 - k })
            };
            let from = ((k - 1) % len) as usize;
            let source = &seq[from];
            let cell = match series(book, &seq, k as usize) {
                Some(text) => {
                    let style = source.as_ref().map(|c| c.style).unwrap_or(0);
                    book.make_cell(&text, style).ok()
                }
                None => source.clone().map(|c| {
                    let (sr, sc) = pos(from as u32);
                    moved_copy(book, &c, tr as i64 - sr as i64, tc as i64 - sc as i64)
                }),
            };
            book.touch(&mut tx, tr, tc);
            book.put(si, tr, tc, cell);
            keys.push((tr, tc));
        }
    }
    book.commit(tx, "Fill");
    Ok(Out::Cells(keys))
}

fn insert(book: &mut Workbook, ax: Axis, at: u32, count: i64) -> Res {
    let si = book.active;
    let max = if ax == Axis::Rows { MAX_ROWS } else { MAX_COLS };
    if at >= max {
        return Err("That's outside the sheet.".into());
    }
    let n = count.unsigned_abs() as u32;
    if count > 0 {
        let (er, ec) = book.sheets[si].extent();
        let used = if ax == Axis::Rows { er } else { ec };
        if used as u64 + n as u64 > max as u64 && used > at {
            return Err("There isn't room: cells would be pushed off the end of the sheet.".into());
        }
    }
    let what = match (ax, count > 0) {
        (Axis::Rows, true) => "Insert rows",
        (Axis::Rows, false) => "Delete rows",
        (Axis::Cols, true) => "Insert columns",
        (Axis::Cols, false) => "Delete columns",
    };
    book.snapshot(what);
    let shift = |v: u32| -> Option<u32> {
        if count > 0 {
            if v >= at { (v + n < max).then_some(v + n) } else { Some(v) }
        } else if v >= at + n {
            Some(v - n)
        } else if v >= at {
            None
        } else {
            Some(v)
        }
    };
    let sheet = &mut book.sheets[si];
    let old = std::mem::take(&mut sheet.cells);
    for ((r, c), cell) in old {
        let key = if ax == Axis::Rows { shift(r).map(|r| (r, c)) } else { shift(c).map(|c| (r, c)) };
        if let Some(k) = key {
            sheet.cells.insert(k, cell);
        }
    }
    let sizes = if ax == Axis::Rows { &mut sheet.rows } else { &mut sheet.cols };
    *sizes = std::mem::take(sizes).into_iter().filter_map(|(k, v)| shift(k).map(|k| (k, v))).collect();
    sheet.merges = std::mem::take(&mut sheet.merges)
        .into_iter()
        .filter_map(|m| {
            let (a, b) = if ax == Axis::Rows { (m.r1, m.r2) } else { (m.c1, m.c2) };
            if count < 0 && a < at + n && b >= at {
                return None;
            }
            let (a, b) = (shift(a)?, shift(b)?);
            Some(if ax == Axis::Rows { Rect { r1: a, r2: b, ..m } } else { Rect { c1: a, c2: b, ..m } })
        })
        .collect();
    let name = sheet.name.clone();
    book.rewrite_formulas(|body, own| formula::adjust_for(body, own, &name, ax, at, count));
    Ok(Out::Sheet)
}

fn merge(book: &mut Workbook, r: Rect, center: bool) -> Res {
    if r.area() <= 1 {
        return Ok(Out::Data(json!({})));
    }
    if r.area() > 1_000_000 {
        return Err("That's too large to merge.".into());
    }
    let si = book.active;
    book.snapshot(if center { "Merge & Center" } else { "Merge cells" });
    let sheet = &mut book.sheets[si];
    sheet.merges.retain(|m| !m.intersects(&r));
    sheet.merges.push(r);
    // Only the upper-left value is kept, as in Excel.
    for k in keys_in(sheet, r) {
        if k != (r.r1, r.c1) {
            if let Some(c) = sheet.cells.get_mut(&k) {
                c.input.clear();
                c.value = Value::Empty;
                c.formula = None;
            }
        }
    }
    if center {
        let old = book.cell_style(si, r.r1, r.c1);
        let mut s = book.style(old).clone();
        s.align = "center".into();
        let id = book.style_id(s);
        let cell = book.sheets[si].cells.get(&(r.r1, r.c1)).cloned().unwrap_or_default();
        book.put(si, r.r1, r.c1, Some(Cell { style: id, ..cell }));
    }
    Ok(Out::Sheet)
}

fn sort(book: &mut Workbook, r: Rect, col: u32, desc: bool, header: bool) -> Res {
    let si = book.active;
    let (er, ec) = book.sheets[si].extent();
    if er == 0 {
        return Ok(Out::Cells(Vec::new()));
    }
    let r = Rect { r2: r.r2.min(er - 1), c2: r.c2.min(ec.max(1) - 1), ..r };
    let first = if header { r.r1 + 1 } else { r.r1 };
    if first > r.r2 || !(r.c1..=r.c2).contains(&col) {
        return Ok(Out::Cells(Vec::new()));
    }
    if (r.r2 - first + 1) as u64 * r.width() as u64 > 4_000_000 {
        return Err("That's too many cells to sort at once.".into());
    }
    let mut rows: Vec<(u32, Vec<Option<Cell>>)> =
        (first..=r.r2).map(|row| (row, (r.c1..=r.c2).map(|c| book.sheets[si].cells.get(&(row, c)).cloned()).collect())).collect();
    let k = (col - r.c1) as usize;
    rows.sort_by(|a, b| {
        let va = a.1[k].as_ref().map(|c| &c.value).unwrap_or(&Value::Empty);
        let vb = b.1[k].as_ref().map(|c| &c.value).unwrap_or(&Value::Empty);
        let blank = |v: &Value| matches!(v, Value::Empty) || matches!(v, Value::Str(s) if s.is_empty());
        match (blank(va), blank(vb)) {
            (true, true) => std::cmp::Ordering::Equal,
            (true, false) => std::cmp::Ordering::Greater,
            (false, true) => std::cmp::Ordering::Less,
            _ => {
                let rank = |v: &Value| match v {
                    Value::Num(_) => 0,
                    Value::Str(_) => 1,
                    Value::Bool(_) => 2,
                    _ => 3,
                };
                let o = rank(va).cmp(&rank(vb)).then_with(|| eval::compare(va, vb));
                if desc {
                    o.reverse()
                } else {
                    o
                }
            }
        }
    });
    let mut tx = book.begin(si);
    let mut keys = Vec::new();
    for (i, (orig, cells)) in rows.into_iter().enumerate() {
        let target = first + i as u32;
        for (j, cell) in cells.into_iter().enumerate() {
            let c = r.c1 + j as u32;
            let new = cell.map(|cell| moved_copy(book, &cell, target as i64 - orig as i64, 0));
            if new.is_none() && !book.sheets[si].cells.contains_key(&(target, c)) {
                continue;
            }
            book.touch(&mut tx, target, c);
            book.put(si, target, c, new);
            keys.push((target, c));
        }
    }
    book.commit(tx, "Sort");
    Ok(Out::Cells(keys))
}

fn matches_query(text: &str, q: &str, case: bool, whole: bool) -> bool {
    if case {
        if whole { text == q } else { text.contains(q) }
    } else {
        let (t, q) = (text.to_lowercase(), q.to_lowercase());
        if whole { t == q } else { t.contains(&q) }
    }
}

fn find(book: &Workbook, req: &J) -> Vec<(usize, u32, u32)> {
    let q = req["query"].as_str().unwrap_or("");
    if q.is_empty() {
        return Vec::new();
    }
    let case = req["case"].as_bool().unwrap_or(false);
    let whole = req["whole"].as_bool().unwrap_or(false);
    let formulas = req["formulas"].as_bool().unwrap_or(false);
    let sheets: Vec<usize> = if req["workbook"].as_bool().unwrap_or(false) {
        let mut v: Vec<usize> = (book.active..book.sheets.len()).collect();
        v.extend(0..book.active);
        v
    } else {
        vec![book.active]
    };
    let mut out = Vec::new();
    for si in sheets {
        for (&(r, c), cell) in &book.sheets[si].cells {
            let text = if formulas { cell.input.clone() } else { book.display(cell) };
            if !text.is_empty() && matches_query(&text, q, case, whole) {
                out.push((si, r, c));
                if out.len() >= 10_000 {
                    return out;
                }
            }
        }
    }
    out
}

fn replace_text(text: &str, q: &str, with: &str, case: bool) -> String {
    if case {
        return text.replace(q, with);
    }
    let lower = text.to_lowercase();
    let ql = q.to_lowercase();
    if lower.len() != text.len() {
        return text.replace(q, with);
    }
    let mut out = String::new();
    let mut last = 0;
    for (i, _) in lower.match_indices(&ql) {
        if i < last {
            continue;
        }
        out.push_str(&text[last..i]);
        out.push_str(with);
        last = i + q.len();
    }
    out.push_str(&text[last..]);
    out
}

fn replace(book: &mut Workbook, req: &J) -> Res {
    let q = req["query"].as_str().unwrap_or("").to_string();
    if q.is_empty() {
        return Err("Type what to find.".into());
    }
    let with = req["with"].as_str().unwrap_or("").to_string();
    let case = req["case"].as_bool().unwrap_or(false);
    let whole = req["whole"].as_bool().unwrap_or(false);
    let si = book.active;
    let targets: Vec<(u32, u32)> = match req.get("cells") {
        Some(J::Array(list)) => list.iter().filter_map(|x| Some((x[0].as_u64()? as u32, x[1].as_u64()? as u32))).collect(),
        _ => book.sheets[si].cells.keys().copied().collect(),
    };
    let mut tx = book.begin(si);
    let mut keys = Vec::new();
    for (r, c) in targets {
        let Some(cell) = book.sheets[si].cells.get(&(r, c)) else { continue };
        let input = cell.input.clone();
        if input.is_empty() || !matches_query(&input, &q, case, whole) {
            continue;
        }
        let new = if whole { with.clone() } else { replace_text(&input, &q, &with, case) };
        if new != input && book.set_input(&mut tx, r, c, &new).is_ok() {
            keys.push((r, c));
        }
    }
    let count = keys.len();
    book.commit(tx, "Replace");
    Ok(Out::CellsData(keys, json!({ "replaced": count })))
}

fn autosum(book: &mut Workbook, r: Rect, func: &str) -> Res {
    let func = match func {
        "AVERAGE" | "COUNT" | "MAX" | "MIN" => func,
        _ => "SUM",
    };
    let si = book.active;
    let is_num = |book: &Workbook, row: u32, col: u32| book.sheets[si].cells.get(&(row, col)).is_some_and(|c| matches!(c.value, Value::Num(_)));
    if r.area() == 1 {
        let (row, col) = (r.r1, r.c1);
        let mut top = row;
        while top > 0 && is_num(book, top - 1, col) {
            top -= 1;
        }
        let text = if top < row {
            format!("={func}({})", formula::rect_a1(&Rect::new(top, col, row - 1, col)))
        } else {
            let mut left = col;
            while left > 0 && is_num(book, row, left - 1) {
                left -= 1;
            }
            if left < col {
                format!("={func}({})", formula::rect_a1(&Rect::new(row, left, row, col - 1)))
            } else {
                format!("={func}()")
            }
        };
        return Ok(Out::Data(json!({ "edit": text })));
    }
    let mut tx = book.begin(si);
    let mut keys = Vec::new();
    for col in r.c1..=r.c2 {
        let last_empty = !book.sheets[si].cells.get(&(r.r2, col)).is_some_and(|c| !c.input.is_empty());
        let (target, end) = if last_empty && r.height() > 1 { (r.r2, r.r2 - 1) } else { (r.r2 + 1, r.r2) };
        if target >= MAX_ROWS {
            continue;
        }
        let text = format!("={func}({})", formula::rect_a1(&Rect::new(r.r1, col, end, col)));
        book.set_input(&mut tx, target, col, &text)?;
        keys.push((target, col));
    }
    book.commit(tx, "AutoSum");
    Ok(Out::Cells(keys))
}

#[allow(dead_code)]
fn is_error(v: &Value) -> bool {
    matches!(v, Value::Err(e) if *e != ErrKind::Na)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(book: &mut Workbook, req: J) -> J {
        let r = handle(book, &req);
        assert_eq!(r["ok"], json!(true), "{req} → {r}");
        r
    }

    fn val(book: &Workbook, r: u32, c: u32) -> Value {
        book.sheets[book.active].cells.get(&(r, c)).map(|c| c.value.clone()).unwrap_or_default()
    }

    #[test]
    fn edit_recalc_and_undo() {
        let mut b = Workbook::new();
        run(&mut b, json!({"op":"edit","cells":[[0,0,"2"],[1,0,"=A1*10"]]}));
        let r = run(&mut b, json!({"op":"edit","cells":[[0,0,"3"]]}));
        let changes = r["changes"].as_array().unwrap();
        assert!(changes.iter().any(|c| c[0] == 1 && c[2] == "30"));
        assert_eq!(r["state"]["undo"], "Typing");
        run(&mut b, json!({"op":"undo"}));
        assert_eq!(val(&b, 1, 0), Value::Num(20.0));
        run(&mut b, json!({"op":"redo"}));
        assert_eq!(val(&b, 1, 0), Value::Num(30.0));
        let bad = handle(&mut b, &json!({"op":"edit","cells":[[2,0,"=SUM(1"]]}));
        assert_eq!(bad["ok"], json!(false));
    }

    #[test]
    fn paste_fill_and_structure() {
        let mut b = Workbook::new();
        run(&mut b, json!({"op":"edit","cells":[[0,0,"1"],[1,0,"2"],[0,1,"=A1*2"],[0,2,"Mon"],[0,3,"Item 7"]]}));
        run(&mut b, json!({"op":"fill","src":[0,0,1,0],"dst":[0,0,4,0]}));
        assert_eq!(val(&b, 4, 0), Value::Num(5.0));
        run(&mut b, json!({"op":"fill","src":[0,1,0,1],"dst":[0,1,3,1]}));
        assert_eq!(b.sheets[0].cells[&(3, 1)].input, "=A4*2");
        assert_eq!(val(&b, 3, 1), Value::Num(8.0));
        run(&mut b, json!({"op":"fill","src":[0,2,0,3],"dst":[0,2,2,3]}));
        assert_eq!(val(&b, 2, 2), Value::Str("Wed".into()));
        assert_eq!(val(&b, 2, 3), Value::Str("Item 9".into()));
        run(&mut b, json!({"op":"paste","src":{"sheet":0,"rect":[0,1,0,1]},"dst":[5,1,6,1],"cut":false}));
        assert_eq!(b.sheets[0].cells[&(6, 1)].input, "=A7*2");
        run(&mut b, json!({"op":"pasteText","dst":[10,0,10,0],"text":"a\tb\n1\t=A12+1\n"}));
        assert_eq!(val(&b, 11, 1), Value::Num(2.0));
        run(&mut b, json!({"op":"insert","axis":"rows","at":0,"count":2}));
        assert_eq!(b.sheets[0].cells[&(2, 1)].input, "=A3*2");
        assert_eq!(val(&b, 2, 1), Value::Num(2.0));
        run(&mut b, json!({"op":"delete","axis":"cols","at":0,"count":1}));
        assert_eq!(b.sheets[0].cells[&(2, 0)].input, "=#REF!*2");
        run(&mut b, json!({"op":"undo"}));
        assert_eq!(b.sheets[0].cells[&(2, 1)].input, "=A3*2");
    }

    #[test]
    fn cut_moves_references() {
        let mut b = Workbook::new();
        run(&mut b, json!({"op":"edit","cells":[[0,0,"5"],[0,1,"=A1+1"]]}));
        run(&mut b, json!({"op":"paste","src":{"sheet":0,"rect":[0,0,0,0]},"dst":[3,3,3,3],"cut":true}));
        assert_eq!(b.sheets[0].cells[&(0, 1)].input, "=D4+1");
        assert_eq!(val(&b, 0, 1), Value::Num(6.0));
    }

    #[test]
    fn sort_find_replace_and_sheets() {
        let mut b = Workbook::new();
        run(&mut b, json!({"op":"edit","cells":[[0,0,"Name"],[1,0,"pear"],[2,0,"Apple"],[3,0,"fig"],[1,1,"3"],[2,1,"1"],[3,1,"2"]]}));
        run(&mut b, json!({"op":"sort","rect":[0,0,3,1],"col":1,"desc":false,"header":true}));
        assert_eq!(val(&b, 1, 0), Value::Str("Apple".into()));
        assert_eq!(val(&b, 3, 0), Value::Str("pear".into()));
        let f = run(&mut b, json!({"op":"find","query":"P"}));
        assert_eq!(f["matches"].as_array().unwrap().len(), 2);
        let r = run(&mut b, json!({"op":"replace","query":"p","with":"b"}));
        assert_eq!(r["replaced"], json!(2));
        assert_eq!(val(&b, 1, 0), Value::Str("Abble".into()));
        run(&mut b, json!({"op":"addSheet"}));
        run(&mut b, json!({"op":"edit","cells":[[0,0,"=Sheet1!B2*10"]]}));
        assert_eq!(val(&b, 0, 0), Value::Num(10.0));
        run(&mut b, json!({"op":"renameSheet","index":0,"name":"Fruit list"}));
        assert_eq!(b.sheets[1].cells[&(0, 0)].input, "='Fruit list'!B2*10");
        let bad = handle(&mut b, &json!({"op":"renameSheet","index":1,"name":"fruit LIST"}));
        assert_eq!(bad["ok"], json!(false));
        run(&mut b, json!({"op":"deleteSheet","index":0}));
        assert_eq!(b.sheets[0].cells[&(0, 0)].input, "=#REF!*10");
    }

    #[test]
    fn dates_show_as_dates_in_the_formula_bar() {
        let mut b = Workbook::new();
        let id = b.style_id(Style { fmt: "yyyy-mm-dd".into(), ..Default::default() });
        b.put(0, 0, 0, Some(Cell { input: "46316".into(), value: Value::Num(46316.0), style: id, formula: None }));
        assert_eq!(cell_json(&b, 0, 0, 0), json!([0, 0, "2026-10-21", id, "n", 46316.0, "10/21/2026"]));
        let typed = format::parse_number("10/21/2026 6:30:00 PM").unwrap().0;
        assert!((typed - 46316.770833).abs() < 1e-5);
    }

    #[test]
    fn styles_and_autosum() {
        let mut b = Workbook::new();
        run(&mut b, json!({"op":"edit","cells":[[0,0,"1.5"],[1,0,"2"]]}));
        let r = run(&mut b, json!({"op":"style","rect":[0,0,1,0],"patch":{"bold":true,"fmt":"0.00"}}));
        assert!(r["styles"].as_array().unwrap().len() >= 2);
        assert_eq!(r["changes"][0][2], "1.50");
        run(&mut b, json!({"op":"style","rect":[0,0,0,0],"patch":{"decimals":1}}));
        assert_eq!(b.display(&b.sheets[0].cells[&(0, 0)]), "1.500");
        let a = run(&mut b, json!({"op":"autosum","rect":[2,0,2,0]}));
        assert_eq!(a["edit"], "=SUM(A1:A2)");
        run(&mut b, json!({"op":"autosum","rect":[0,0,1,0]}));
        assert_eq!(val(&b, 2, 0), Value::Num(3.5));
        run(&mut b, json!({"op":"style","rect":[0,0,2,1],"patch":{"border":"outline"}}));
        assert_eq!(b.style(b.cell_style(0, 0, 0)).border, 1 | 2);
        assert_eq!(b.style(b.cell_style(0, 2, 1)).border, 4 | 8);
    }
}
