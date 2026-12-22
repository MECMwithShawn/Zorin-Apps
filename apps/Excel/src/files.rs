//! Opening and saving files: CSV/TSV, atomic writes and the recent-files list.
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::format;
use crate::model::{FileKind, Sheet, Value, Workbook};

pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share"));
    base.join("axentra/excel")
}

/// Writes next to the target and renames over it, so a failed save never leaves half a file.
pub fn atomic_write(path: &Path, write: impl FnOnce(&mut File) -> Result<(), String>) -> Result<(), String> {
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let name = path.file_name().ok_or("That isn't a file name.")?.to_string_lossy();
    let tmp = dir.join(format!(".{name}.axentra-{}", std::process::id()));
    let result = (|| {
        let mut f = File::create(&tmp).map_err(|e| format!("Couldn't write to {}: {e}", dir.display()))?;
        write(&mut f)?;
        f.flush().map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
        if let Ok(meta) = std::fs::metadata(path) {
            let _ = std::fs::set_permissions(&tmp, meta.permissions());
        }
        std::fs::rename(&tmp, path).map_err(|e| e.to_string())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

pub fn kind_for(path: &Path) -> Option<FileKind> {
    match path.extension()?.to_string_lossy().to_ascii_lowercase().as_str() {
        "xlsx" | "xlsm" => Some(FileKind::Xlsx),
        "csv" => Some(FileKind::Csv),
        "tsv" | "tab" | "txt" => Some(FileKind::Tsv),
        _ => None,
    }
}

pub fn open(path: &Path) -> Result<Workbook, String> {
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if ext == "xls" {
        return Err("Older .xls workbooks aren't supported yet. Save it as .xlsx in another app first.".into());
    }
    if ext == "ods" {
        return Err("OpenDocument spreadsheets aren't supported yet. Save it as .xlsx first.".into());
    }
    let mut book = match kind_for(path) {
        Some(FileKind::Csv) => read_delimited(path, None)?,
        Some(FileKind::Tsv) => read_delimited(path, Some('\t'))?,
        _ => crate::xlsx::read(path)?,
    };
    if ext == "xlsm" && !book.lossy.iter().any(|x| x == "macros") {
        book.lossy.push("macros".into());
    }
    book.path = Some(path.to_path_buf());
    book.dirty = false;
    remember(path);
    Ok(book)
}

/// Splits delimited text into rows of fields, honouring quotes and embedded newlines.
pub fn split_delimited(text: &str, delim: char) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut chars = text.chars().peekable();
    let mut quoted = false;
    let mut at_start = true;
    while let Some(c) = chars.next() {
        if quoted {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    field.push('"');
                    chars.next();
                } else {
                    quoted = false;
                }
            } else {
                field.push(c);
            }
            continue;
        }
        match c {
            '"' if at_start => {
                quoted = true;
                at_start = false;
            }
            c if c == delim => {
                row.push(std::mem::take(&mut field));
                at_start = true;
            }
            '\r' if chars.peek() == Some(&'\n') => {}
            '\n' | '\r' => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
                at_start = true;
            }
            c => {
                field.push(c);
                at_start = false;
            }
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows
}

fn sheet_name_from(path: &Path) -> String {
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Sheet1".into());
    let clean: String = stem.chars().filter(|c| !"[]:*?/\\".contains(*c)).take(31).collect();
    let clean = clean.trim_matches('\'').to_string();
    if clean.is_empty() {
        "Sheet1".into()
    } else {
        clean
    }
}

fn read_delimited(path: &Path, delim: Option<char>) -> Result<Workbook, String> {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    if bytes.len() > 512 * 1024 * 1024 {
        return Err("This file is too large to open.".into());
    }
    let text = String::from_utf8_lossy(&bytes);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let delim = delim.unwrap_or_else(|| {
        let first = text.lines().next().unwrap_or("");
        if first.matches(';').count() > first.matches(',').count() {
            ';'
        } else {
            ','
        }
    });
    let mut book = Workbook::empty();
    book.sheets.push(Sheet::new(&sheet_name_from(path)));
    let mut tx = book.begin(0);
    // What did not fit on the sheet; said in `lossy` so saving over the original asks first.
    let (mut cut_rows, mut cut_cols) = (false, false);
    for (r, row) in split_delimited(text, delim).iter().enumerate() {
        if r as u32 >= crate::model::MAX_ROWS {
            cut_rows = true;
            break;
        }
        cut_cols |= row.len() > crate::model::MAX_COLS as usize;
        for (c, field) in row.iter().enumerate().take(crate::model::MAX_COLS as usize) {
            if field.is_empty() {
                continue;
            }
            // A formula that doesn't parse stays as the text it was.
            if book.set_input(&mut tx, r as u32, c as u32, field).is_err() {
                let quoted = format!("'{field}");
                let _ = book.set_input(&mut tx, r as u32, c as u32, &quoted);
            }
        }
    }
    drop(tx);
    if cut_rows {
        book.lossy.push("rows past the sheet's limit".into());
    }
    if cut_cols {
        book.lossy.push("columns past the sheet's limit".into());
    }
    book.kind = if delim == '\t' { FileKind::Tsv } else { FileKind::Csv };
    crate::eval::recalc(&mut book);
    Ok(book)
}

fn csv_field(s: &str, delim: char) -> String {
    if s.contains([delim, '"', '\n', '\r']) || s.starts_with(' ') || s.ends_with(' ') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// The active sheet as delimited text, using what cells show (like Excel does).
pub fn delimited_text(book: &Workbook, sheet: usize, delim: char) -> String {
    let s = &book.sheets[sheet];
    let (rows, _) = s.extent();
    let mut out = String::new();
    for r in 0..rows {
        let cells: Vec<(u32, String)> = s
            .cells
            .range((r, 0)..=(r, u32::MAX))
            .map(|(k, cell)| {
                let fmt = &book.style(cell.style).fmt;
                let text = match &cell.value {
                    Value::Num(n) if fmt.is_empty() => format::num_text(*n),
                    _ => book.display(cell),
                };
                (k.1, text)
            })
            .collect();
        let mut line = String::new();
        let mut col = 0;
        for (c, text) in cells {
            while col < c {
                line.push(delim);
                col += 1;
            }
            line.push_str(&csv_field(&text, delim));
        }
        out.push_str(line.trim_end_matches(delim));
        out.push_str("\r\n");
    }
    out
}

pub fn save(book: &mut Workbook, path: &Path) -> Result<(), String> {
    let kind = kind_for(path).unwrap_or(FileKind::Xlsx);
    match kind {
        FileKind::Xlsx => {
            if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("xlsm")) {
                return Err("Workbooks with macros can't be saved yet. Use Save As to keep a .xlsx copy.".into());
            }
            crate::xlsx::write(book, path)?
        }
        FileKind::Csv | FileKind::Tsv => {
            let text = delimited_text(book, book.active, if kind == FileKind::Tsv { '\t' } else { ',' });
            atomic_write(path, |f| f.write_all(text.as_bytes()).map_err(|e| e.to_string()))?
        }
    }
    let same_file = book.path.as_deref() == Some(path);
    book.path = Some(path.to_path_buf());
    book.kind = kind;
    book.dirty = false;
    if kind == FileKind::Xlsx || !same_file {
        book.lossy.clear();
    }
    remember(path);
    Ok(())
}

// ---------------------------------------------------------------- recent files

fn recent_path() -> PathBuf {
    data_dir().join("recent.json")
}

pub fn recent() -> Vec<String> {
    std::fs::read(recent_path())
        .ok()
        .and_then(|b| serde_json::from_slice::<Vec<String>>(&b).ok())
        .unwrap_or_default()
        .into_iter()
        .filter(|p| Path::new(p).is_file())
        .collect()
}

pub fn remember(path: &Path) {
    let Ok(path) = std::fs::canonicalize(path) else { return };
    let p = path.display().to_string();
    let mut list = recent();
    list.retain(|x| *x != p);
    list.insert(0, p);
    list.truncate(12);
    let file = recent_path();
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(json) = serde_json::to_vec_pretty(&list) {
        let _ = atomic_write(&file, |f| f.write_all(&json).map_err(|e| e.to_string()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delimited_text_round_trips_quotes_and_newlines() {
        let rows = split_delimited("a,\"b,c\",\"say \"\"hi\"\"\"\r\n1,\"two\nlines\",3\n", ',');
        assert_eq!(rows, vec![vec!["a", "b,c", "say \"hi\""], vec!["1", "two\nlines", "3"]]);
        assert_eq!(split_delimited("x\ty", '\t'), vec![vec!["x", "y"]]);
    }

    /// A CSV wider or longer than a sheet opens cut short. That has to be said, so saving over the original asks first.
    #[test]
    fn csv_past_the_sheet_limits_is_marked_lossy() {
        let dir = std::env::temp_dir().join(format!("axx-csv-wide-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let wide = dir.join("wide.csv");
        let row = vec!["1"; crate::model::MAX_COLS as usize + 3].join(",");
        std::fs::write(&wide, format!("{row}\n")).unwrap();
        let book = open(&wide).unwrap();
        assert!(book.lossy.iter().any(|x| x.contains("columns")), "{:?}", book.lossy);
        let fits = dir.join("fits.csv");
        std::fs::write(&fits, "a,b\n1,2\n").unwrap();
        assert!(open(&fits).unwrap().lossy.is_empty());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn csv_opens_and_saves() {
        let dir = std::env::temp_dir().join(format!("axx-csv-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_var("XDG_DATA_HOME", &dir);
        let path = dir.join("people.csv");
        std::fs::write(&path, "\u{feff}Name,Score,When\nAda,95,2026-10-21\n\"Lovelace, A\",=B2*2,\n").unwrap();
        let mut book = open(&path).unwrap();
        assert_eq!(book.sheets[0].name, "people");
        assert_eq!(book.sheets[0].cells[&(2, 1)].value, Value::Num(190.0));
        assert_eq!(book.display(&book.sheets[0].cells[&(1, 2)]), "2026-10-21");
        save(&mut book, &path).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text, "Name,Score,When\r\nAda,95,2026-10-21\r\n\"Lovelace, A\",190\r\n");
        std::fs::remove_dir_all(dir).ok();
    }
}
