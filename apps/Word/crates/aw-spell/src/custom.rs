//! The custom dictionary ("Add to Dictionary"), Word's CUSTOM.DIC.
//!
//! The file holds one UTF-8 word per line. Every change is a read-merge-write: the file is
//! read again, the change is applied, and the result replaces the file atomically (temporary
//! file in the same folder, `fsync`, `rename`). Other Axentra Word windows run as separate
//! processes, so merging keeps their additions instead of overwriting them. Lines this crate
//! cannot use (invalid UTF-8, phrases with spaces) are kept byte for byte.
//!
//! A file copied from Word (CUSTOM.DIC: UTF-16 with a byte order mark and `\r\n` line ends)
//! is read as such and rewritten in the same encoding and line ends; a UTF-8 file keeps its
//! BOM and line ends too. Files that cannot be a word list (NUL bytes, broken UTF-16) are
//! treated like unreadable files: their words are not used and they are never rewritten.
//!
//! Matching follows Hunspell: a lower-case entry also accepts its Title-case and ALL-CAPS
//! forms, a Title-case entry accepts ALL-CAPS, and other entries match exactly. Typographic
//! and ASCII apostrophes are equivalent.

use std::collections::HashSet;
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::text::{self, Casing};

/// Largest custom dictionary file read (Word's own limit is far smaller).
const MAX_CUSTOM_FILE_BYTES: u64 = 16 * 1024 * 1024;
/// Longest word accepted by "Add to Dictionary", in bytes.
pub(crate) const MAX_CUSTOM_WORD_BYTES: usize = 256;

/// Character encoding of a custom dictionary file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Encoding {
    /// UTF-8, the format this crate creates.
    #[default]
    Utf8,
    /// UTF-16 little-endian with a BOM, as Word writes CUSTOM.DIC.
    Utf16Le,
    /// UTF-16 big-endian with a BOM.
    Utf16Be,
}

/// How a file was stored, so a rewrite keeps the user's (or Word's) format.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Format {
    encoding: Encoding,
    /// The file started with a byte order mark (always true for UTF-16).
    bom: bool,
    /// Lines end with `\r\n` (Windows, Word) rather than `\n`.
    crlf: bool,
}

/// The lines of a custom dictionary file, as stored (without line terminators). For UTF-16
/// files the lines hold the decoded text as UTF-8.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Lines {
    lines: Vec<Vec<u8>>,
    format: Format,
}

impl Lines {
    /// Splits file contents into lines, dropping the BOM, `\r` terminators, surrounding
    /// ASCII whitespace and blank lines. UTF-16 files (recognised by their BOM) are decoded.
    ///
    /// Fails for files that cannot be a word list (undecodable UTF-16, NUL bytes), so they
    /// are never rewritten.
    fn parse(bytes: &[u8]) -> Result<Lines, &'static str> {
        let (encoding, bom, text): (Encoding, bool, std::borrow::Cow<'_, [u8]>) =
            if let Some(rest) = bytes.strip_prefix(b"\xFF\xFE") {
                (
                    Encoding::Utf16Le,
                    true,
                    decode_utf16(rest, u16::from_le_bytes)?.into(),
                )
            } else if let Some(rest) = bytes.strip_prefix(b"\xFE\xFF") {
                (
                    Encoding::Utf16Be,
                    true,
                    decode_utf16(rest, u16::from_be_bytes)?.into(),
                )
            } else if let Some(rest) = bytes.strip_prefix(b"\xEF\xBB\xBF") {
                (Encoding::Utf8, true, rest.into())
            } else {
                (Encoding::Utf8, false, bytes.into())
            };
        if text.contains(&0) {
            return Err("not a text file (it contains NUL bytes)");
        }
        let crlf = text
            .iter()
            .position(|&b| b == b'\n')
            .is_some_and(|i| i > 0 && text[i - 1] == b'\r');
        let lines = text
            .split(|&b| b == b'\n')
            .map(<[u8]>::trim_ascii)
            .filter(|line| !line.is_empty())
            .map(<[u8]>::to_vec)
            .collect();
        Ok(Lines {
            lines,
            format: Format {
                encoding,
                bom,
                crlf,
            },
        })
    }

    /// The usable words: valid UTF-8 lines without inner whitespace or control characters.
    fn words(&self) -> impl Iterator<Item = &str> {
        self.lines
            .iter()
            .filter_map(|line| std::str::from_utf8(line).ok())
            .filter(|word| is_valid_word(word))
    }

    /// True when a line holds `word` (apostrophes normalised, case-sensitive).
    fn contains(&self, word: &str) -> bool {
        let key = text::normalize_apostrophes(word);
        self.words().any(|w| text::normalize_apostrophes(w) == key)
    }

    fn push(&mut self, word: &str) {
        self.lines.push(word.as_bytes().to_vec());
    }

    /// Removes every line holding `word`; true when something was removed.
    fn remove(&mut self, word: &str) -> bool {
        let key = text::normalize_apostrophes(word).into_owned();
        let before = self.lines.len();
        self.lines.retain(|line| {
            std::str::from_utf8(line)
                .map(|w| text::normalize_apostrophes(w) != key.as_str())
                .unwrap_or(true)
        });
        self.lines.len() != before
    }

    /// The file contents in the format the file was read in (UTF-8 with `\n` for new files).
    fn serialize(&self) -> Vec<u8> {
        let eol: &[u8] = if self.format.crlf { b"\r\n" } else { b"\n" };
        let mut text = Vec::with_capacity(
            3 + self
                .lines
                .iter()
                .map(|l| l.len() + eol.len())
                .sum::<usize>(),
        );
        if self.format.encoding == Encoding::Utf8 && self.format.bom {
            text.extend_from_slice(b"\xEF\xBB\xBF");
        }
        for line in &self.lines {
            text.extend_from_slice(line);
            text.extend_from_slice(eol);
        }
        let to_bytes: fn(u16) -> [u8; 2] = match self.format.encoding {
            Encoding::Utf8 => return text,
            Encoding::Utf16Le => u16::to_le_bytes,
            Encoding::Utf16Be => u16::to_be_bytes,
        };
        // Every line of a UTF-16 file was decoded from UTF-16 or added as a `&str`, so the
        // text is valid UTF-8 and nothing is lost here.
        let mut out = Vec::with_capacity(text.len() * 2 + 2);
        out.extend_from_slice(&to_bytes(0xFEFF));
        for unit in String::from_utf8_lossy(&text).encode_utf16() {
            out.extend_from_slice(&to_bytes(unit));
        }
        out
    }
}

/// Decodes UTF-16 code units (after the BOM) to UTF-8 bytes.
fn decode_utf16(bytes: &[u8], unit: fn([u8; 2]) -> u16) -> Result<Vec<u8>, &'static str> {
    let (pairs, rest) = bytes.as_chunks::<2>();
    if !rest.is_empty() {
        return Err("UTF-16 file with an odd number of bytes");
    }
    char::decode_utf16(pairs.iter().map(|&pair| unit(pair)))
        .collect::<Result<String, _>>()
        .map(String::into_bytes)
        .map_err(|_| "UTF-16 file with an unpaired surrogate")
}

/// True for strings that can be stored as one custom-dictionary word.
pub(crate) fn is_valid_word(word: &str) -> bool {
    !word.is_empty()
        && word.len() <= MAX_CUSTOM_WORD_BYTES
        && !word.chars().any(|c| c.is_whitespace() || c.is_control())
}

/// In-memory view of the custom dictionary plus the file it is persisted to.
#[derive(Debug, Default)]
pub(crate) struct CustomDictionary {
    path: Option<PathBuf>,
    /// The file as last read or written.
    lines: Lines,
    /// Words added this session whose save failed; retried with the next save.
    pending: Vec<String>,
    /// Entries (apostrophes normalised), for exact matches.
    exact: HashSet<String>,
    /// Entries that are entirely lower case; they also accept Title case.
    lower: HashSet<String>,
    /// Upper-cased form of every entry; ALL-CAPS input matches any of them.
    upper: HashSet<String>,
}

impl CustomDictionary {
    /// Loads the dictionary at `path`. A missing file is an empty dictionary. A file that
    /// cannot be read gives an empty in-memory dictionary plus the error; later saves re-read
    /// the file and fail rather than overwrite it.
    pub(crate) fn load(path: Option<PathBuf>) -> (CustomDictionary, Option<io::Error>) {
        let mut dict = CustomDictionary {
            path,
            ..CustomDictionary::default()
        };
        let error = match dict.path.as_deref().map(read_lines) {
            Some(Ok(lines)) => {
                dict.lines = lines;
                None
            }
            Some(Err(e)) => Some(e),
            None => None,
        };
        dict.rebuild();
        (dict, error)
    }

    pub(crate) fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// The usable words, in file order, followed by unsaved additions.
    pub(crate) fn words(&self) -> impl Iterator<Item = &str> {
        self.lines
            .words()
            .chain(self.pending.iter().map(String::as_str))
    }

    /// True when `word` is accepted by an entry (see the module docs for the case rules).
    pub(crate) fn accepts(&self, word: &str) -> bool {
        if self.exact.is_empty() {
            return false;
        }
        let word = text::normalize_apostrophes(word);
        if self.exact.contains(word.as_ref()) {
            return true;
        }
        match text::casing(&word) {
            Casing::Title => self.lower.contains(&word.to_lowercase()),
            Casing::Upper => self.upper.contains(word.as_ref()),
            Casing::Lower | Casing::Mixed => false,
        }
    }

    /// Adds `word` (already validated) and saves. The word is accepted in memory even when
    /// saving fails; the error is returned and the save is retried with the next change.
    pub(crate) fn add(&mut self, word: &str) -> io::Result<()> {
        let already_known = self
            .exact
            .contains(text::normalize_apostrophes(word).as_ref());
        if !already_known {
            self.pending.push(word.to_owned());
            self.rebuild();
        }
        self.save(|lines| {
            if lines.contains(word) {
                false
            } else {
                lines.push(word);
                true
            }
        })
    }

    /// Removes `word` and saves. Returns whether it was present.
    pub(crate) fn remove(&mut self, word: &str) -> io::Result<bool> {
        let key = text::normalize_apostrophes(word).into_owned();
        let pending_before = self.pending.len();
        self.pending
            .retain(|w| text::normalize_apostrophes(w) != key.as_str());
        let mut removed = self.pending.len() != pending_before;
        removed |= self.lines.remove(word);
        self.rebuild();
        let mut on_disk = false;
        self.save(|lines| {
            on_disk = lines.remove(word);
            on_disk
        })?;
        Ok(removed || on_disk)
    }

    /// Re-reads the file, picking up words other windows added. Unsaved additions are kept.
    pub(crate) fn reload(&mut self) -> io::Result<()> {
        if let Some(path) = &self.path {
            self.lines = read_lines(path)?;
            let lines = &self.lines;
            self.pending.retain(|w| !lines.contains(w));
            self.rebuild();
        }
        Ok(())
    }

    /// Read-merge-write. `change` edits the freshly read lines and reports whether it changed
    /// anything; pending additions are merged in before writing.
    fn save(&mut self, change: impl FnOnce(&mut Lines) -> bool) -> io::Result<()> {
        let Some(path) = self.path.clone() else {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "no folder for the custom dictionary (HOME is not set)",
            ));
        };
        let mut lines = read_lines(&path)?;
        let mut changed = false;
        for word in &self.pending {
            if !lines.contains(word) {
                lines.push(word);
                changed = true;
            }
        }
        changed |= change(&mut lines);
        if changed {
            write_atomic(&path, &lines.serialize())?;
        }
        self.lines = lines;
        self.pending.clear();
        self.rebuild();
        Ok(())
    }

    fn rebuild(&mut self) {
        self.exact.clear();
        self.lower.clear();
        self.upper.clear();
        let words: Vec<String> = self
            .words()
            .map(|w| text::normalize_apostrophes(w).into_owned())
            .collect();
        for word in words {
            if text::casing(&word) == Casing::Lower {
                self.lower.insert(word.clone());
            }
            self.upper.insert(word.to_uppercase());
            self.exact.insert(word);
        }
    }
}

/// Reads and parses a custom dictionary; a missing file is empty.
fn read_lines(path: &Path) -> io::Result<Lines> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Lines::default()),
        Err(e) => return Err(annotate(path, e)),
    };
    let mut bytes = Vec::new();
    file.take(MAX_CUSTOM_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| annotate(path, e))?;
    if bytes.len() as u64 > MAX_CUSTOM_FILE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "{}: custom dictionary is larger than 16 MiB",
                path.display()
            ),
        ));
    }
    Lines::parse(&bytes).map_err(|reason| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{}: {reason}", path.display()),
        )
    })
}

fn annotate(path: &Path, e: io::Error) -> io::Error {
    io::Error::new(e.kind(), format!("{}: {e}", path.display()))
}

/// Replaces `path` with `contents` atomically: write a temporary file in the same folder,
/// flush it to disk, then rename it over the target. A symlinked target is written through
/// (the link is kept). Missing parent folders are created private (0700).
pub(crate) fn write_atomic(path: &Path, contents: &[u8]) -> io::Result<()> {
    let target = match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
        }
        _ => path.to_path_buf(),
    };
    let dir = match target.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir.to_path_buf(),
        _ => PathBuf::from("."),
    };
    create_private_dir_all(&dir).map_err(|e| annotate(&dir, e))?;
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "custom.dic".to_owned());

    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let tmp = dir.join(format!(
        ".{name}.{}.{nanos:x}.{unique}.tmp",
        std::process::id()
    ));

    let result = (|| {
        let mut file = open_private_new(&tmp)?;
        file.write_all(contents)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, &target)
    })();
    if let Err(e) = result {
        let _ = fs::remove_file(&tmp);
        return Err(annotate(&target, e));
    }
    // Make the rename itself durable; failure here does not undo a completed save.
    if let Ok(dir) = fs::File::open(&dir) {
        let _ = dir.sync_all();
    }
    Ok(())
}

#[cfg(unix)]
fn create_private_dir_all(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

#[cfg(not(unix))]
fn create_private_dir_all(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)
}

#[cfg(unix)]
fn open_private_new(path: &Path) -> io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
}

#[cfg(not(unix))]
fn open_private_new(path: &Path) -> io::Result<fs::File> {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    #[test]
    fn parsing_keeps_unusable_lines() {
        let lines = Lines::parse(b"Axentra\n\n  zorbix  \r\nNew York\n\xFF\xFE\n").unwrap();
        assert_eq!(lines.lines.len(), 4);
        assert_eq!(lines.format, Format::default());
        assert_eq!(lines.words().collect::<Vec<_>>(), vec!["Axentra", "zorbix"]);
        assert_eq!(
            lines.serialize(),
            b"Axentra\nzorbix\nNew York\n\xFF\xFE\n".to_vec()
        );
        assert!(lines.contains("zorbix"));
        assert!(!lines.contains("Zorbix"));
    }

    #[test]
    fn bom_and_line_ends_are_kept() {
        let lines = Lines::parse(b"\xEF\xBB\xBFAxentra\r\nzorbix\r\n").unwrap();
        assert_eq!(
            lines.format,
            Format {
                encoding: Encoding::Utf8,
                bom: true,
                crlf: true
            }
        );
        assert_eq!(lines.words().collect::<Vec<_>>(), vec!["Axentra", "zorbix"]);
        assert_eq!(
            lines.serialize(),
            b"\xEF\xBB\xBFAxentra\r\nzorbix\r\n".to_vec()
        );
        assert_eq!(Lines::default().serialize(), Vec::<u8>::new());
    }

    fn utf16(text: &str, le: bool) -> Vec<u8> {
        let mut out = if le {
            vec![0xFF, 0xFE]
        } else {
            vec![0xFE, 0xFF]
        };
        for unit in text.encode_utf16() {
            out.extend_from_slice(&if le {
                unit.to_le_bytes()
            } else {
                unit.to_be_bytes()
            });
        }
        out
    }

    #[test]
    fn word_custom_dic_in_utf16_is_read_and_rewritten_as_utf16() {
        let dir = TempDir::new("custom-utf16");
        let path = dir.path().join("custom.dic");
        // Word's CUSTOM.DIC: UTF-16 LE with a BOM and Windows line ends.
        fs::write(&path, utf16("Axentra\r\ncafé\r\nO’Brien\r\n", true)).unwrap();
        let (mut dict, err) = CustomDictionary::load(Some(path.clone()));
        assert!(err.is_none(), "{err:?}");
        assert!(dict.accepts("Axentra"));
        assert!(dict.accepts("café"));
        assert!(dict.accepts("O'Brien"));
        dict.add("zorbix").unwrap();
        assert_eq!(
            fs::read(&path).unwrap(),
            utf16("Axentra\r\ncafé\r\nO’Brien\r\nzorbix\r\n", true)
        );
        assert!(dict.remove("café").unwrap());
        assert_eq!(
            fs::read(&path).unwrap(),
            utf16("Axentra\r\nO’Brien\r\nzorbix\r\n", true)
        );

        // Big-endian with Unix line ends, including a character outside the BMP.
        fs::write(&path, utf16("𝔄xentra\nword\n", false)).unwrap();
        dict.reload().unwrap();
        assert!(dict.accepts("𝔄xentra"));
        dict.add("more").unwrap();
        assert_eq!(
            fs::read(&path).unwrap(),
            utf16("𝔄xentra\nword\nmore\n", false)
        );
    }

    #[test]
    fn files_that_are_not_word_lists_are_never_rewritten() {
        let dir = TempDir::new("custom-binary");
        let path = dir.path().join("custom.dic");
        let cases: [&[u8]; 4] = [
            // UTF-16 without a BOM looks like text with NUL bytes.
            b"A\0x\0e\0\n\0",
            // Odd length after a UTF-16 BOM.
            b"\xFF\xFEA\0x",
            // Unpaired surrogate.
            b"\xFF\xFE\x00\xD8A\0",
            b"\x00\x01\x02binary",
        ];
        for bytes in cases {
            fs::write(&path, bytes).unwrap();
            let (mut dict, err) = CustomDictionary::load(Some(path.clone()));
            assert_eq!(
                err.map(|e| e.kind()),
                Some(io::ErrorKind::InvalidData),
                "{bytes:?}"
            );
            assert!(dict.add("Axentra").is_err());
            assert!(dict.accepts("Axentra"));
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }
    }

    #[test]
    fn case_rules() {
        let dir = TempDir::new("custom-case");
        let path = dir.path().join("custom.dic");
        fs::write(&path, "axentra\nZorin\niPhone\ndon’t-panic\n").unwrap();
        let (dict, err) = CustomDictionary::load(Some(path));
        assert!(err.is_none());
        assert!(dict.accepts("axentra"));
        assert!(dict.accepts("Axentra"));
        assert!(dict.accepts("AXENTRA"));
        assert!(!dict.accepts("aXentra"));
        assert!(dict.accepts("Zorin"));
        assert!(dict.accepts("ZORIN"));
        assert!(!dict.accepts("zorin"));
        assert!(dict.accepts("iPhone"));
        assert!(dict.accepts("IPHONE"));
        assert!(!dict.accepts("Iphone"));
        assert!(dict.accepts("don't-panic"));
        assert!(dict.accepts("don\u{2019}t-panic"));
        assert!(!dict.accepts("other"));
    }

    #[test]
    fn add_remove_and_merge_with_other_processes() {
        let dir = TempDir::new("custom-merge");
        let path = dir.path().join("nested/config/custom.dic");
        let (mut dict, err) = CustomDictionary::load(Some(path.clone()));
        assert!(err.is_none());
        assert_eq!(dict.words().count(), 0);

        dict.add("Axentra").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "Axentra\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
            let dir_mode = fs::metadata(path.parent().unwrap())
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(dir_mode, 0o700);
        }

        // Another window adds a word behind our back; our next save keeps it.
        fs::write(&path, "Axentra\nfrobnicate\n").unwrap();
        dict.add("zorbix").unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "Axentra\nfrobnicate\nzorbix\n"
        );
        assert!(dict.accepts("frobnicate"));

        // Adding a known word does not duplicate it.
        dict.add("zorbix").unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap().matches("zorbix").count(),
            1
        );

        assert!(dict.remove("frobnicate").unwrap());
        assert!(!dict.accepts("frobnicate"));
        assert_eq!(fs::read_to_string(&path).unwrap(), "Axentra\nzorbix\n");
        assert!(!dict.remove("frobnicate").unwrap());

        // No temporary files are left behind.
        let leftovers: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty());

        // Reload picks up external changes.
        fs::write(&path, "Axentra\nzorbix\nquuxify\n").unwrap();
        dict.reload().unwrap();
        assert!(dict.accepts("quuxify"));
        assert_eq!(
            dict.words().collect::<Vec<_>>(),
            vec!["Axentra", "zorbix", "quuxify"]
        );
    }

    #[test]
    fn unreadable_file_is_never_overwritten() {
        let dir = TempDir::new("custom-unreadable");
        // A directory where the file should be: reading fails with something other than
        // NotFound, so saving must fail too and leave the directory alone.
        let path = dir.path().join("custom.dic");
        fs::create_dir(&path).unwrap();
        fs::write(path.join("keep"), "x").unwrap();
        let (mut dict, err) = CustomDictionary::load(Some(path.clone()));
        assert!(err.is_some());
        assert!(dict.add("Axentra").is_err());
        // Still accepted for this session.
        assert!(dict.accepts("Axentra"));
        assert!(path.join("keep").is_file());
    }

    #[test]
    fn failed_saves_are_retried() {
        let dir = TempDir::new("custom-retry");
        let blocker = dir.path().join("blocker");
        fs::write(&blocker, "not a folder").unwrap();
        // The parent "folder" is a file, so the first save fails.
        let path = blocker.join("custom.dic");
        let (mut dict, _) = CustomDictionary::load(Some(path.clone()));
        assert!(dict.add("Axentra").is_err());
        assert!(dict.accepts("Axentra"));
        // Fix the problem; the next change saves both words.
        fs::remove_file(&blocker).unwrap();
        dict.add("zorbix").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "Axentra\nzorbix\n");
    }

    #[test]
    fn no_path_keeps_words_in_memory() {
        let (mut dict, err) = CustomDictionary::load(None);
        assert!(err.is_none());
        let e = dict.add("Axentra").unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::NotFound);
        assert!(dict.accepts("Axentra"));
        assert_eq!(dict.path(), None);
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_file_is_written_through() {
        let dir = TempDir::new("custom-symlink");
        let real = dir.path().join("dotfiles/custom.dic");
        fs::create_dir_all(real.parent().unwrap()).unwrap();
        fs::write(&real, "one\n").unwrap();
        let link = dir.path().join("custom.dic");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let (mut dict, _) = CustomDictionary::load(Some(link.clone()));
        dict.add("two").unwrap();
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read_to_string(&real).unwrap(), "one\ntwo\n");
    }

    #[test]
    fn non_utf8_lines_survive_a_rewrite() {
        let dir = TempDir::new("custom-bytes");
        let path = dir.path().join("custom.dic");
        fs::write(&path, b"caf\xE9\nword\n").unwrap();
        let (mut dict, _) = CustomDictionary::load(Some(path.clone()));
        dict.add("another").unwrap();
        assert_eq!(
            fs::read(&path).unwrap(),
            b"caf\xE9\nword\nanother\n".to_vec()
        );
    }

    #[test]
    fn word_validation() {
        assert!(is_valid_word("Axentra"));
        assert!(is_valid_word("O'Brien"));
        assert!(!is_valid_word(""));
        assert!(!is_valid_word("two words"));
        assert!(!is_valid_word("line\nbreak"));
        assert!(!is_valid_word("tab\there"));
        assert!(!is_valid_word(&"x".repeat(MAX_CUSTOM_WORD_BYTES + 1)));
    }
}
