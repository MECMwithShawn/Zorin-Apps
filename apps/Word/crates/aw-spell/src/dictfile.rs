//! Reading Hunspell `.aff`/`.dic` pairs into a spellbook [`Dictionary`].
//!
//! spellbook expects UTF-8 text and ignores the `.aff` `SET` line, so this module decodes the
//! files itself. UTF-8 (with or without a BOM), ISO-8859-1, ISO-8859-15 and Windows-1252 are
//! supported, which covers every dictionary Debian and Ubuntu ship for Latin-script languages.
//! Hunspell's own default when `SET` is missing is ISO-8859-1; files without `SET` that are
//! valid UTF-8 are read as UTF-8.

use std::fs;
use std::io::{self, Read};
use std::path::Path;

use spellbook::Dictionary;

/// Largest `.aff` or `.dic` file this crate reads. The biggest Hunspell dictionaries are a few
/// tens of megabytes; anything larger is not a dictionary.
const MAX_DICTIONARY_FILE_BYTES: u64 = 128 * 1024 * 1024;

/// Character encodings a dictionary may declare with `SET`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Encoding {
    Utf8,
    Latin1,
    Latin9,
    Windows1252,
}

/// Loads and parses a dictionary pair.
///
/// Errors carry the offending path. A parse failure is reported as
/// [`io::ErrorKind::InvalidData`].
pub(crate) fn load_dictionary(aff: &Path, dic: &Path) -> io::Result<Dictionary> {
    let aff_bytes = read_limited(aff)?;
    let declared = declared_encoding(&aff_bytes);
    let aff_text = decode(&aff_bytes, &declared).map_err(|e| with_path(aff, e))?;
    let dic_bytes = read_limited(dic)?;
    let dic_text = decode(&dic_bytes, &declared).map_err(|e| with_path(dic, e))?;
    // Per-user dictionaries can be anything; a parser panic must not take the app down.
    match std::panic::catch_unwind(|| Dictionary::new(&aff_text, &dic_text)) {
        Ok(Ok(dict)) => Ok(dict),
        Ok(Err(e)) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{}: not a usable Hunspell dictionary: {e}", aff.display()),
        )),
        Err(_) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "{}: not a usable Hunspell dictionary (the parser failed)",
                aff.display()
            ),
        )),
    }
}

fn with_path(path: &Path, e: io::Error) -> io::Error {
    io::Error::new(e.kind(), format!("{}: {e}", path.display()))
}

/// Reads a whole file, refusing anything larger than [`MAX_DICTIONARY_FILE_BYTES`].
fn read_limited(path: &Path) -> io::Result<Vec<u8>> {
    let file = fs::File::open(path).map_err(|e| with_path(path, e))?;
    let mut bytes = Vec::new();
    file.take(MAX_DICTIONARY_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| with_path(path, e))?;
    if bytes.len() as u64 > MAX_DICTIONARY_FILE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{}: file is too large for a dictionary", path.display()),
        ));
    }
    Ok(bytes)
}

/// The encoding named by the first `SET` line of an `.aff` file, if any.
///
/// `Ok(None)` means "no SET line"; `Err(name)` means an encoding this crate cannot decode.
fn declared_encoding(aff: &[u8]) -> Result<Option<Encoding>, String> {
    let aff = aff.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(aff);
    for line in aff.split(|&b| b == b'\n') {
        let line = line.trim_ascii();
        let Some(rest) = line.strip_prefix(b"SET") else {
            continue;
        };
        if !rest.first().is_some_and(u8::is_ascii_whitespace) {
            continue;
        }
        let name = String::from_utf8_lossy(rest.trim_ascii()).to_ascii_uppercase();
        let name = name.replace('_', "-");
        return match name.as_str() {
            "UTF-8" | "UTF8" => Ok(Some(Encoding::Utf8)),
            "ISO8859-1" | "ISO-8859-1" | "LATIN1" => Ok(Some(Encoding::Latin1)),
            "ISO8859-15" | "ISO-8859-15" | "LATIN9" => Ok(Some(Encoding::Latin9)),
            "MICROSOFT-CP1252" | "CP1252" | "WINDOWS-1252" => Ok(Some(Encoding::Windows1252)),
            _ => Err(name),
        };
    }
    Ok(None)
}

/// Decodes dictionary bytes according to the declared encoding.
fn decode(bytes: &[u8], declared: &Result<Option<Encoding>, String>) -> io::Result<String> {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let utf8 = std::str::from_utf8(bytes).ok();
    let encoding = match declared {
        Ok(Some(encoding)) => *encoding,
        // No SET line: Hunspell assumes ISO-8859-1, but a valid UTF-8 file is far more likely
        // to be UTF-8 than Latin-1 mojibake.
        Ok(None) if utf8.is_some() => Encoding::Utf8,
        Ok(None) => Encoding::Latin1,
        // Unknown 8-bit encodings: some dictionaries are mislabelled and are really UTF-8.
        Err(name) => {
            return utf8.map(str::to_owned).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::Unsupported,
                    format!("dictionary encoding {name} is not supported"),
                )
            });
        }
    };
    match encoding {
        Encoding::Utf8 => utf8.map(str::to_owned).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "dictionary declares UTF-8 but is not valid UTF-8",
            )
        }),
        Encoding::Latin1 => Ok(bytes.iter().map(|&b| char::from(b)).collect()),
        Encoding::Latin9 => Ok(bytes.iter().map(|&b| latin9(b)).collect()),
        Encoding::Windows1252 => Ok(bytes.iter().map(|&b| windows1252(b)).collect()),
    }
}

/// ISO-8859-15 differs from ISO-8859-1 in eight positions.
fn latin9(b: u8) -> char {
    match b {
        0xA4 => '\u{20AC}',
        0xA6 => '\u{0160}',
        0xA8 => '\u{0161}',
        0xB4 => '\u{017D}',
        0xB8 => '\u{017E}',
        0xBC => '\u{0152}',
        0xBD => '\u{0153}',
        0xBE => '\u{0178}',
        _ => char::from(b),
    }
}

/// Windows-1252 differs from ISO-8859-1 in the 0x80–0x9F block.
fn windows1252(b: u8) -> char {
    const HIGH: [char; 32] = [
        '\u{20AC}', '\u{0081}', '\u{201A}', '\u{0192}', '\u{201E}', '\u{2026}', '\u{2020}',
        '\u{2021}', '\u{02C6}', '\u{2030}', '\u{0160}', '\u{2039}', '\u{0152}', '\u{008D}',
        '\u{017D}', '\u{008F}', '\u{0090}', '\u{2018}', '\u{2019}', '\u{201C}', '\u{201D}',
        '\u{2022}', '\u{2013}', '\u{2014}', '\u{02DC}', '\u{2122}', '\u{0161}', '\u{203A}',
        '\u{0153}', '\u{009D}', '\u{017E}', '\u{0178}',
    ];
    match b {
        0x80..=0x9F => HIGH[usize::from(b - 0x80)],
        _ => char::from(b),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_line_detection() {
        assert_eq!(
            declared_encoding(b"SET UTF-8\nTRY abc\n"),
            Ok(Some(Encoding::Utf8))
        );
        assert_eq!(
            declared_encoding(b"# comment\nSET ISO8859-1\n"),
            Ok(Some(Encoding::Latin1))
        );
        assert_eq!(
            declared_encoding(b"\xEF\xBB\xBFSET  iso8859-15 \r\n"),
            Ok(Some(Encoding::Latin9))
        );
        assert_eq!(
            declared_encoding(b"SET microsoft-cp1252\n"),
            Ok(Some(Encoding::Windows1252))
        );
        assert_eq!(declared_encoding(b"TRY abc\nSETTINGS x\n"), Ok(None));
        assert_eq!(declared_encoding(b"SET KOI8-R\n"), Err("KOI8-R".to_owned()));
    }

    #[test]
    fn decoding() {
        assert_eq!(
            decode(b"caf\xE9", &Ok(Some(Encoding::Latin1))).unwrap(),
            "café"
        );
        assert_eq!(decode(b"\xA4", &Ok(Some(Encoding::Latin9))).unwrap(), "€");
        assert_eq!(
            decode(b"\x93q\x94", &Ok(Some(Encoding::Windows1252))).unwrap(),
            "\u{201C}q\u{201D}"
        );
        assert_eq!(decode("café".as_bytes(), &Ok(None)).unwrap(), "café");
        assert_eq!(decode(b"caf\xE9", &Ok(None)).unwrap(), "café");
        assert_eq!(
            decode(b"\xEF\xBB\xBFword", &Ok(Some(Encoding::Utf8))).unwrap(),
            "word"
        );
        assert_eq!(
            decode(b"caf\xE9", &Ok(Some(Encoding::Utf8)))
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(
            decode(b"\xE9", &Err("KOI8-R".into())).unwrap_err().kind(),
            io::ErrorKind::Unsupported
        );
        assert_eq!(decode(b"plain", &Err("KOI8-R".into())).unwrap(), "plain");
    }
}
