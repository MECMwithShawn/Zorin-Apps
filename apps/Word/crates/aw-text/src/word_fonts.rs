//! What Axentra Word knows about Word's fonts: the substitution (alias) table, Word's
//! "single" line-height overrides, legacy weight-suffixed family names and the per-script
//! fallback chains used when a face lacks a character.
//!
//! Sources: research/rust-stack.md §3.1-§3.3 and research/GAPS.md §2.1 and §2.5. Families
//! marked "metric-compatible" there come first; look-alikes follow so a document still
//! renders sensibly when the metric clone is not installed.

/// Coarse design class of a face, used to keep fallback text stylistically close.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FontClass {
    /// Sans serif (also the default when nothing better is known).
    Sans,
    /// Serif.
    Serif,
    /// Monospaced.
    Mono,
}

/// Word family name -> ordered substitute families (matched case-insensitively).
///
/// A candidate may itself carry a weight suffix ("Carlito26 Light"); the resolver maps it to
/// the typographic family plus weight when no family has that exact name.
pub const ALIASES: &[(&str, &[&str])] = &[
    // Microsoft 365 defaults (Aptos family, 2023+). Intos is Zorin's open replacement.
    ("Aptos", &["Intos", "Inter"]),
    (
        "Aptos Display",
        &["Intos Display", "Intos", "Inter Display", "Inter"],
    ),
    (
        "Aptos Narrow",
        &[
            "Intos Narrow",
            "Liberation Sans Narrow",
            "Nimbus Sans Narrow",
        ],
    ),
    ("Aptos Serif", &["Intos Serif", "Liberation Serif", "Tinos"]),
    (
        "Aptos Mono",
        &["Liberation Mono", "Cousine", "DejaVu Sans Mono"],
    ),
    ("Bierstadt", &["Intos", "Inter"]),
    // Office 2007-2019 defaults (metric-compatible clones).
    ("Calibri", &["Carlito"]),
    ("Calibri Light", &["Carlito26 Light", "Carlito"]),
    ("Cambria", &["Caladea"]),
    (
        "Cambria Math",
        &[
            "Noto Sans Math",
            "STIX Two Math",
            "Latin Modern Math",
            "DejaVu Serif",
        ],
    ),
    // Core fonts.
    ("Arial", &["Liberation Sans", "Arimo", "Nimbus Sans"]),
    ("Helvetica", &["Liberation Sans", "Arimo", "Nimbus Sans"]),
    (
        "Arial Narrow",
        &["Liberation Sans Narrow", "Nimbus Sans Narrow"],
    ),
    ("Arial Unicode MS", &["Noto Sans", "DejaVu Sans"]),
    (
        "Times New Roman",
        &["Liberation Serif", "Tinos", "Nimbus Roman", "DejaVu Serif"],
    ),
    (
        "Times",
        &["Liberation Serif", "Tinos", "Nimbus Roman", "DejaVu Serif"],
    ),
    (
        "Courier New",
        &[
            "Liberation Mono",
            "Cousine",
            "Nimbus Mono PS",
            "DejaVu Sans Mono",
        ],
    ),
    (
        "Courier",
        &[
            "Liberation Mono",
            "Cousine",
            "Nimbus Mono PS",
            "DejaVu Sans Mono",
        ],
    ),
    ("Georgia", &["Gelasio", "DejaVu Serif"]),
    ("Verdana", &["Fauxdana", "DejaVu Sans"]),
    ("Tahoma", &["DejaVu Sans", "Liberation Sans"]),
    ("Microsoft Sans Serif", &["Liberation Sans", "Arimo"]),
    ("MS Sans Serif", &["Liberation Sans", "Arimo"]),
    ("MS Serif", &["Liberation Serif", "Tinos"]),
    ("Lucida Sans Unicode", &["DejaVu Sans"]),
    ("Lucida Console", &["DejaVu Sans Mono", "Liberation Mono"]),
    (
        "Consolas",
        &["Inconsolata", "DejaVu Sans Mono", "Liberation Mono"],
    ),
    ("Cascadia Code", &["Cascadia Mono", "DejaVu Sans Mono"]),
    ("Segoe UI", &["Selawik", "Hindoe UI", "Noto Sans"]),
    (
        "Segoe UI Symbol",
        &["Noto Sans Symbols2", "DejaVu Sans", "Noto Sans Symbols"],
    ),
    (
        "Segoe UI Emoji",
        &["Noto Emoji", "DejaVu Sans", "Noto Sans Symbols2"],
    ),
    ("Comic Sans MS", &["Comic Relief", "Comic Neue"]),
    (
        "Century Gothic",
        &["Outfit Gothic", "URW Gothic", "TeX Gyre Adventor"],
    ),
    ("Century Schoolbook", &["C059", "TeX Gyre Schola"]),
    ("Book Antiqua", &["P052", "TeX Gyre Pagella"]),
    ("Palatino Linotype", &["P052", "TeX Gyre Pagella"]),
    ("Palatino", &["P052", "TeX Gyre Pagella"]),
    ("Bookman Old Style", &["URW Bookman", "TeX Gyre Bonum"]),
    (
        "Garamond",
        &["EB Garamond", "Cormorant Garamond", "Liberation Serif"],
    ),
    // Symbol fonts: text is recoded by `map_symbol_char`, then drawn with these.
    (
        "Symbol",
        &["DejaVu Sans", "Noto Sans Symbols2", "Noto Sans Symbols"],
    ),
    ("Wingdings", &["DejaVu Sans", "Noto Sans Symbols2"]),
    ("Wingdings 2", &["DejaVu Sans", "Noto Sans Symbols2"]),
    ("Wingdings 3", &["DejaVu Sans", "Noto Sans Symbols2"]),
    ("Webdings", &["DejaVu Sans", "Noto Sans Symbols2"]),
    // East Asian.
    ("MS Gothic", &["Noto Sans CJK JP", "Droid Sans Fallback"]),
    ("MS PGothic", &["Noto Sans CJK JP", "Droid Sans Fallback"]),
    (
        "MS Mincho",
        &[
            "Noto Serif CJK JP",
            "Noto Sans CJK JP",
            "Droid Sans Fallback",
        ],
    ),
    (
        "MS PMincho",
        &[
            "Noto Serif CJK JP",
            "Noto Sans CJK JP",
            "Droid Sans Fallback",
        ],
    ),
    ("Yu Gothic", &["Noto Sans CJK JP", "Droid Sans Fallback"]),
    (
        "Yu Mincho",
        &[
            "Noto Serif CJK JP",
            "Noto Sans CJK JP",
            "Droid Sans Fallback",
        ],
    ),
    ("Meiryo", &["Noto Sans CJK JP", "Droid Sans Fallback"]),
    (
        "SimSun",
        &[
            "Noto Serif CJK SC",
            "Noto Sans CJK SC",
            "Droid Sans Fallback",
        ],
    ),
    (
        "NSimSun",
        &[
            "Noto Serif CJK SC",
            "Noto Sans CJK SC",
            "Droid Sans Fallback",
        ],
    ),
    ("SimHei", &["Noto Sans CJK SC", "Droid Sans Fallback"]),
    (
        "Microsoft YaHei",
        &["Noto Sans CJK SC", "Droid Sans Fallback"],
    ),
    ("DengXian", &["Noto Sans CJK SC", "Droid Sans Fallback"]),
    ("等线", &["Noto Sans CJK SC", "Droid Sans Fallback"]),
    (
        "宋体",
        &[
            "Noto Serif CJK SC",
            "Noto Sans CJK SC",
            "Droid Sans Fallback",
        ],
    ),
    (
        "PMingLiU",
        &[
            "Noto Serif CJK TC",
            "Noto Sans CJK TC",
            "Droid Sans Fallback",
        ],
    ),
    (
        "MingLiU",
        &[
            "Noto Serif CJK TC",
            "Noto Sans CJK TC",
            "Droid Sans Fallback",
        ],
    ),
    (
        "Microsoft JhengHei",
        &["Noto Sans CJK TC", "Droid Sans Fallback"],
    ),
    (
        "Malgun Gothic",
        &["Noto Sans CJK KR", "Droid Sans Fallback"],
    ),
    ("Gulim", &["Noto Sans CJK KR", "Droid Sans Fallback"]),
    ("Dotum", &["Noto Sans CJK KR", "Droid Sans Fallback"]),
    (
        "Batang",
        &[
            "Noto Serif CJK KR",
            "Noto Sans CJK KR",
            "Droid Sans Fallback",
        ],
    ),
    ("MS UI Gothic", &["Noto Sans CJK JP", "Droid Sans Fallback"]),
    ("Yu Gothic UI", &["Noto Sans CJK JP", "Droid Sans Fallback"]),
    (
        "FangSong",
        &[
            "Noto Serif CJK SC",
            "Noto Sans CJK SC",
            "Droid Sans Fallback",
        ],
    ),
    (
        "KaiTi",
        &[
            "Noto Serif CJK SC",
            "Noto Sans CJK SC",
            "Droid Sans Fallback",
        ],
    ),
    (
        "DFKai-SB",
        &[
            "Noto Serif CJK TC",
            "Noto Sans CJK TC",
            "Droid Sans Fallback",
        ],
    ),
    (
        "BatangChe",
        &[
            "Noto Serif CJK KR",
            "Noto Sans CJK KR",
            "Droid Sans Fallback",
        ],
    ),
    ("GulimChe", &["Noto Sans CJK KR", "Droid Sans Fallback"]),
    ("DotumChe", &["Noto Sans CJK KR", "Droid Sans Fallback"]),
    (
        "Gungsuh",
        &[
            "Noto Serif CJK KR",
            "Noto Sans CJK KR",
            "Droid Sans Fallback",
        ],
    ),
    // Localised names Word writes in `w:eastAsia` for East Asian documents.
    (
        "ＭＳ 明朝",
        &[
            "Noto Serif CJK JP",
            "Noto Sans CJK JP",
            "Droid Sans Fallback",
        ],
    ),
    (
        "ＭＳ Ｐ明朝",
        &[
            "Noto Serif CJK JP",
            "Noto Sans CJK JP",
            "Droid Sans Fallback",
        ],
    ),
    (
        "ＭＳ ゴシック",
        &["Noto Sans CJK JP", "Droid Sans Fallback"],
    ),
    (
        "ＭＳ Ｐゴシック",
        &["Noto Sans CJK JP", "Droid Sans Fallback"],
    ),
    (
        "游明朝",
        &[
            "Noto Serif CJK JP",
            "Noto Sans CJK JP",
            "Droid Sans Fallback",
        ],
    ),
    ("游ゴシック", &["Noto Sans CJK JP", "Droid Sans Fallback"]),
    ("メイリオ", &["Noto Sans CJK JP", "Droid Sans Fallback"]),
    (
        "新宋体",
        &[
            "Noto Serif CJK SC",
            "Noto Sans CJK SC",
            "Droid Sans Fallback",
        ],
    ),
    ("黑体", &["Noto Sans CJK SC", "Droid Sans Fallback"]),
    ("微软雅黑", &["Noto Sans CJK SC", "Droid Sans Fallback"]),
    (
        "仿宋",
        &[
            "Noto Serif CJK SC",
            "Noto Sans CJK SC",
            "Droid Sans Fallback",
        ],
    ),
    (
        "楷体",
        &[
            "Noto Serif CJK SC",
            "Noto Sans CJK SC",
            "Droid Sans Fallback",
        ],
    ),
    (
        "新細明體",
        &[
            "Noto Serif CJK TC",
            "Noto Sans CJK TC",
            "Droid Sans Fallback",
        ],
    ),
    (
        "細明體",
        &[
            "Noto Serif CJK TC",
            "Noto Sans CJK TC",
            "Droid Sans Fallback",
        ],
    ),
    ("微軟正黑體", &["Noto Sans CJK TC", "Droid Sans Fallback"]),
    (
        "標楷體",
        &[
            "Noto Serif CJK TC",
            "Noto Sans CJK TC",
            "Droid Sans Fallback",
        ],
    ),
    ("맑은 고딕", &["Noto Sans CJK KR", "Droid Sans Fallback"]),
    (
        "바탕",
        &[
            "Noto Serif CJK KR",
            "Noto Sans CJK KR",
            "Droid Sans Fallback",
        ],
    ),
    (
        "바탕체",
        &[
            "Noto Serif CJK KR",
            "Noto Sans CJK KR",
            "Droid Sans Fallback",
        ],
    ),
    ("굴림", &["Noto Sans CJK KR", "Droid Sans Fallback"]),
    ("굴림체", &["Noto Sans CJK KR", "Droid Sans Fallback"]),
    ("돋움", &["Noto Sans CJK KR", "Droid Sans Fallback"]),
    ("돋움체", &["Noto Sans CJK KR", "Droid Sans Fallback"]),
    (
        "궁서",
        &[
            "Noto Serif CJK KR",
            "Noto Sans CJK KR",
            "Droid Sans Fallback",
        ],
    ),
    // Complex scripts.
    (
        "Simplified Arabic",
        &["Noto Naskh Arabic", "Noto Sans Arabic"],
    ),
    (
        "Traditional Arabic",
        &["Noto Naskh Arabic", "Noto Sans Arabic"],
    ),
    (
        "Arabic Typesetting",
        &["Noto Naskh Arabic", "Noto Sans Arabic"],
    ),
    ("Sakkal Majalla", &["Noto Naskh Arabic", "Noto Sans Arabic"]),
    ("David", &["Noto Serif Hebrew", "Noto Sans Hebrew"]),
    ("Miriam", &["Noto Sans Hebrew", "Noto Serif Hebrew"]),
    ("FrankRuehl", &["Noto Serif Hebrew", "Noto Sans Hebrew"]),
    ("Narkisim", &["Noto Sans Hebrew", "Noto Serif Hebrew"]),
    ("Mangal", &["Noto Sans Devanagari", "Noto Serif Devanagari"]),
    ("Nirmala UI", &["Noto Sans Devanagari", "Noto Sans"]),
    (
        "Aparajita",
        &["Noto Serif Devanagari", "Noto Sans Devanagari"],
    ),
    ("Kokila", &["Noto Serif Devanagari", "Noto Sans Devanagari"]),
    ("Utsaah", &["Noto Sans Devanagari", "Noto Serif Devanagari"]),
    ("Leelawadee UI", &["Noto Sans Thai", "Noto Sans"]),
    ("Leelawadee", &["Noto Sans Thai", "Noto Sans"]),
    ("Cordia New", &["Noto Sans Thai", "Noto Serif Thai"]),
    ("Angsana New", &["Noto Serif Thai", "Noto Sans Thai"]),
    ("Browallia New", &["Noto Sans Thai", "Noto Serif Thai"]),
    // CSS / fontconfig generic names.
    (
        "sans-serif",
        &["Noto Sans", "DejaVu Sans", "Liberation Sans"],
    ),
    ("sans", &["Noto Sans", "DejaVu Sans", "Liberation Sans"]),
    ("serif", &["Noto Serif", "DejaVu Serif", "Liberation Serif"]),
    (
        "monospace",
        &["DejaVu Sans Mono", "Liberation Mono", "Noto Sans Mono"],
    ),
];

/// Generic chain tried after the requested family and its aliases (then any installed face).
pub const GENERIC_CHAIN: &[&str] = &["Noto Sans", "DejaVu Sans", "Liberation Sans"];

/// Tried before [`GENERIC_CHAIN`] when an unknown family's name says it is a serif face
/// ("Foo Serif", "Bar Roman", "… Mincho").
pub const GENERIC_SERIF_CHAIN: &[&str] = &["Noto Serif", "DejaVu Serif", "Liberation Serif"];

/// Tried before [`GENERIC_CHAIN`] when an unknown family's name says it is monospaced
/// ("Foo Mono", "… Code", "Courier …").
pub const GENERIC_MONO_CHAIN: &[&str] = &["DejaVu Sans Mono", "Liberation Mono", "Noto Sans Mono"];

/// The generic substitutes for a design class, best first.
pub fn generic_chain(class: FontClass) -> &'static [&'static str] {
    match class {
        FontClass::Sans => GENERIC_CHAIN,
        FontClass::Serif => GENERIC_SERIF_CHAIN,
        FontClass::Mono => GENERIC_MONO_CHAIN,
    }
}

/// Word's real "single" line height in em, keyed by the document's family name
/// (GAPS.md §2.1). Substitutes inherit Word's metric through this table.
pub const WORD_LINE_EM: &[(&str, f32)] = &[
    ("Aptos", 2500.0 / 2048.0),
    ("Aptos Display", 2500.0 / 2048.0),
    ("Calibri", 2500.0 / 2048.0),
    ("Calibri Light", 2500.0 / 2048.0),
    ("Times New Roman", 2355.0 / 2048.0),
    ("Arial", 2355.0 / 2048.0),
    ("Courier New", 2320.0 / 2048.0),
    // Unmeasured in Word (GAPS.md §3.3): Caladea's GDI value until it is measured.
    ("Cambria", 1300.0 / 1000.0),
];

/// Substitutes for a Word family (empty when the table has no entry).
pub fn aliases(family: &str) -> &'static [&'static str] {
    let family = family.trim();
    ALIASES
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(family) || *name == family)
        .map(|(_, list)| *list)
        .unwrap_or(&[])
}

/// Word's single line height in em for a requested family, if Word's value is known.
pub fn word_line_em(requested_family: &str) -> Option<f32> {
    let family = requested_family.trim();
    WORD_LINE_EM
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(family))
        .map(|(_, em)| *em)
}

/// Legacy (GDI) family suffixes and the weight they select, longest first so "SemiBold"
/// wins over "Bold" and "ExtraLight" over "Light".
const WEIGHT_SUFFIXES: &[(&str, u16)] = &[
    ("extra light", 200),
    ("ultra light", 200),
    ("extra bold", 800),
    ("ultra bold", 800),
    ("extralight", 200),
    ("ultralight", 200),
    ("semi light", 350),
    ("demi light", 350),
    ("extrabold", 800),
    ("ultrabold", 800),
    ("semilight", 350),
    ("demilight", 350),
    ("semi bold", 600),
    ("demi bold", 600),
    ("hairline", 100),
    ("semibold", 600),
    ("demibold", 600),
    ("regular", 400),
    ("medium", 500),
    ("normal", 400),
    ("light", 300),
    ("black", 900),
    ("heavy", 900),
    ("thin", 100),
    ("bold", 700),
    ("demi", 600),
];

/// A legacy family name split into typographic family and weight suffix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WeightSuffix<'a> {
    /// Typographic family ("Carlito26").
    pub base: &'a str,
    /// The suffix as written ("Light", "Semi Bold").
    pub suffix: &'a str,
    /// The weight it selects (300, 600).
    pub weight: u16,
}

impl WeightSuffix<'_> {
    /// The suffix lower-cased without spaces or hyphens ("semibold"), as it appears in the
    /// style part of PostScript names ("Intos-Semibold").
    pub fn compact(&self) -> String {
        self.suffix
            .chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    }
}

/// Split a weight suffix off a legacy family name (see [`split_weight_suffix`]).
pub fn weight_suffix(name: &str) -> Option<WeightSuffix<'_>> {
    let name = name.trim();
    for (suffix, weight) in WEIGHT_SUFFIXES {
        let n = suffix.len();
        if name.len() <= n + 1 || !name.is_char_boundary(name.len() - n) {
            continue;
        }
        let (head, tail) = name.split_at(name.len() - n);
        // Case-insensitive; a hyphen matches the space in two-word suffixes ("Semi-Bold").
        let matches = tail
            .bytes()
            .zip(suffix.bytes())
            .all(|(a, b)| a.to_ascii_lowercase() == b || (a == b'-' && b == b' '));
        if !matches {
            continue;
        }
        let Some(base) = head.strip_suffix([' ', '-']) else {
            continue;
        };
        let base = base.trim_end();
        if !base.is_empty() {
            return Some(WeightSuffix {
                base,
                suffix: tail,
                weight: *weight,
            });
        }
    }
    None
}

/// Split a weight suffix off a legacy family name: `"Carlito26 Light"` ->
/// `("Carlito26", 300)`, `"Aptos SemiBold"` -> `("Aptos", 600)`. `None` when the name has no
/// recognised suffix or nothing would be left of the family.
pub fn split_weight_suffix(name: &str) -> Option<(&str, u16)> {
    weight_suffix(name).map(|w| (w.base, w.weight))
}

/// Writing-system groups that need dedicated fallback fonts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScriptGroup {
    /// Latin, Greek, Cyrillic, IPA, general punctuation: the generic text chain.
    Text,
    Armenian,
    Hebrew,
    Arabic,
    Syriac,
    Thaana,
    Nko,
    Devanagari,
    Bengali,
    Gurmukhi,
    Gujarati,
    Oriya,
    Tamil,
    Telugu,
    Kannada,
    Malayalam,
    Sinhala,
    Thai,
    Lao,
    Tibetan,
    Myanmar,
    Georgian,
    Ethiopic,
    Cherokee,
    CanadianSyllabics,
    Khmer,
    Mongolian,
    /// Han ideographs, CJK punctuation, full-width forms.
    Han,
    /// Hiragana and Katakana.
    Kana,
    Hangul,
    Bopomofo,
    Yi,
    /// Pictographic emoji.
    Emoji,
    /// Arrows, maths, technical, geometric shapes, dingbats, box drawing...
    Symbol,
}

/// The [`ScriptGroup`] of a character (by Unicode block).
pub fn script_group(ch: char) -> ScriptGroup {
    use ScriptGroup::*;
    let c = ch as u32;
    match c {
        0x0530..=0x058F | 0xFB13..=0xFB17 => Armenian,
        0x0590..=0x05FF | 0xFB1D..=0xFB4F => Hebrew,
        0x0600..=0x06FF
        | 0x0750..=0x077F
        | 0x0870..=0x08FF
        | 0xFB50..=0xFDFF
        | 0xFE70..=0xFEFF
        | 0x10EC0..=0x10EFF
        | 0x1EE00..=0x1EEFF => Arabic,
        0x0700..=0x074F | 0x0860..=0x086F => Syriac,
        0x0780..=0x07BF => Thaana,
        0x07C0..=0x07FF => Nko,
        0x0900..=0x097F | 0xA8E0..=0xA8FF | 0x11B00..=0x11B5F => Devanagari,
        0x0980..=0x09FF => Bengali,
        0x0A00..=0x0A7F => Gurmukhi,
        0x0A80..=0x0AFF => Gujarati,
        0x0B00..=0x0B7F => Oriya,
        0x0B80..=0x0BFF | 0x11FC0..=0x11FFF => Tamil,
        0x0C00..=0x0C7F => Telugu,
        0x0C80..=0x0CFF => Kannada,
        0x0D00..=0x0D7F => Malayalam,
        0x0D80..=0x0DFF | 0x111E0..=0x111FF => Sinhala,
        0x0E00..=0x0E7F => Thai,
        0x0E80..=0x0EFF => Lao,
        0x0F00..=0x0FFF => Tibetan,
        0x1000..=0x109F | 0xA9E0..=0xA9FF | 0xAA60..=0xAA7F => Myanmar,
        0x10A0..=0x10FF | 0x1C90..=0x1CBF | 0x2D00..=0x2D2F => Georgian,
        0x1100..=0x11FF | 0x3130..=0x318F | 0xA960..=0xA97F | 0xAC00..=0xD7FF => Hangul,
        0x1200..=0x139F | 0x2D80..=0x2DDF | 0xAB00..=0xAB2F | 0x1E7E0..=0x1E7FF => Ethiopic,
        0x13A0..=0x13FF | 0xAB70..=0xABBF => Cherokee,
        0x1400..=0x167F | 0x18B0..=0x18FF => CanadianSyllabics,
        0x1780..=0x17FF | 0x19E0..=0x19FF => Khmer,
        0x1800..=0x18AF => Mongolian,
        0x2190..=0x21FF // arrows
        | 0x2200..=0x23FF // maths operators, misc technical
        | 0x2400..=0x24FF // control pictures, OCR, enclosed alphanumerics
        | 0x2500..=0x25FF // box drawing, blocks, geometric shapes
        | 0x2600..=0x27BF // misc symbols, dingbats
        | 0x27C0..=0x2BFF // maths, supplemental arrows, braille, misc symbols and arrows
        | 0x1D400..=0x1D7FF // mathematical alphanumerics
        | 0x1F000..=0x1F0FF // mahjong, dominoes, playing cards
        | 0x1F650..=0x1F67F // ornamental dingbats
        | 0x1F780..=0x1F8FF // geometric shapes extended, supplemental arrows-C
        | 0x1FB00..=0x1FBFF => Symbol, // legacy computing
        0x2E80..=0x2FDF // radicals, Kangxi
        | 0x2FF0..=0x303F // ideographic description, CJK symbols and punctuation
        | 0x31C0..=0x31EF // strokes
        | 0x3200..=0x33FF // enclosed CJK, compatibility
        | 0x3400..=0x4DBF // extension A
        | 0x4E00..=0x9FFF // unified ideographs
        | 0xF900..=0xFAFF // compatibility ideographs
        | 0xFE30..=0xFE4F // compatibility forms
        | 0xFF00..=0xFFEF // half-width and full-width forms
        | 0x20000..=0x3FFFF => Han,
        0x3040..=0x30FF | 0x31F0..=0x31FF | 0x1B000..=0x1B16F => Kana,
        0x3100..=0x312F | 0x31A0..=0x31BF => Bopomofo,
        0xA000..=0xA4CF => Yi,
        0x1F1E6..=0x1F1FF // regional indicators
        | 0x1F300..=0x1F64F // pictographs, emoticons
        | 0x1F680..=0x1F6FF // transport
        | 0x1F900..=0x1FAFF => Emoji, // supplemental pictographs, symbols and pictographs ext-A
        _ => Text,
    }
}

/// Fallback chain for a character, best first, for a base face of class `class`.
///
/// The list deliberately names only text-capable (outline) fonts; colour-bitmap emoji fonts
/// are excluded because the renderer and PDF export draw outlines only.
pub fn fallback_families(ch: char, class: FontClass) -> Vec<&'static str> {
    let mut out: Vec<&'static str> = Vec::with_capacity(16);
    let serif = class == FontClass::Serif;
    let (sans_list, serif_list): (&[&str], &[&str]) = match script_group(ch) {
        ScriptGroup::Text | ScriptGroup::Symbol | ScriptGroup::Emoji => (&[], &[]),
        ScriptGroup::Armenian => (
            &["Noto Sans Armenian", "DejaVu Sans"],
            &["Noto Serif Armenian"],
        ),
        ScriptGroup::Hebrew => (
            &[
                "Noto Sans Hebrew",
                "DejaVu Sans",
                "Liberation Sans",
                "Arimo",
                "FreeSans",
            ],
            &[
                "Noto Serif Hebrew",
                "Liberation Serif",
                "Tinos",
                "FreeSerif",
            ],
        ),
        ScriptGroup::Arabic => (
            &[
                "Noto Sans Arabic",
                "Noto Naskh Arabic",
                "Noto Kufi Arabic",
                "DejaVu Sans",
                "FreeSans",
            ],
            &["Noto Naskh Arabic", "Noto Serif Arabic", "FreeSerif"],
        ),
        ScriptGroup::Syriac => (&["Noto Sans Syriac", "Noto Sans Syriac Eastern"], &[]),
        ScriptGroup::Thaana => (&["Noto Sans Thaana"], &[]),
        ScriptGroup::Nko => (&["Noto Sans NKo"], &[]),
        ScriptGroup::Devanagari => (
            &["Noto Sans Devanagari", "Lohit Devanagari", "FreeSans"],
            &["Noto Serif Devanagari", "FreeSerif"],
        ),
        ScriptGroup::Bengali => (
            &["Noto Sans Bengali", "Lohit Bengali"],
            &["Noto Serif Bengali"],
        ),
        ScriptGroup::Gurmukhi => (
            &["Noto Sans Gurmukhi", "Lohit Gurmukhi"],
            &["Noto Serif Gurmukhi"],
        ),
        ScriptGroup::Gujarati => (
            &["Noto Sans Gujarati", "Lohit Gujarati"],
            &["Noto Serif Gujarati"],
        ),
        ScriptGroup::Oriya => (&["Noto Sans Oriya", "Lohit Odia"], &["Noto Serif Oriya"]),
        ScriptGroup::Tamil => (&["Noto Sans Tamil", "Lohit Tamil"], &["Noto Serif Tamil"]),
        ScriptGroup::Telugu => (
            &["Noto Sans Telugu", "Lohit Telugu"],
            &["Noto Serif Telugu"],
        ),
        ScriptGroup::Kannada => (
            &["Noto Sans Kannada", "Lohit Kannada"],
            &["Noto Serif Kannada"],
        ),
        ScriptGroup::Malayalam => (
            &["Noto Sans Malayalam", "Lohit Malayalam"],
            &["Noto Serif Malayalam"],
        ),
        ScriptGroup::Sinhala => (&["Noto Sans Sinhala", "LKLUG"], &["Noto Serif Sinhala"]),
        ScriptGroup::Thai => (
            &["Noto Sans Thai", "Noto Sans Thai Looped", "Loma", "Garuda"],
            &["Noto Serif Thai", "Norasi"],
        ),
        ScriptGroup::Lao => (
            &["Noto Sans Lao", "Noto Sans Lao Looped", "Phetsarath OT"],
            &["Noto Serif Lao"],
        ),
        ScriptGroup::Tibetan => (&["Noto Serif Tibetan", "Jomolhari"], &[]),
        ScriptGroup::Myanmar => (&["Noto Sans Myanmar", "Padauk"], &["Noto Serif Myanmar"]),
        ScriptGroup::Georgian => (
            &["Noto Sans Georgian", "DejaVu Sans"],
            &["Noto Serif Georgian"],
        ),
        ScriptGroup::Ethiopic => (
            &["Noto Sans Ethiopic", "Abyssinica SIL"],
            &["Noto Serif Ethiopic"],
        ),
        ScriptGroup::Cherokee => (&["Noto Sans Cherokee"], &[]),
        ScriptGroup::CanadianSyllabics => (&["Noto Sans Canadian Aboriginal"], &[]),
        ScriptGroup::Khmer => (
            &["Noto Sans Khmer", "Khmer OS", "Khmer Busra"],
            &["Noto Serif Khmer"],
        ),
        ScriptGroup::Mongolian => (&["Noto Sans Mongolian"], &[]),
        ScriptGroup::Han => (
            &[
                "Noto Sans CJK SC",
                "Noto Sans CJK JP",
                "Noto Sans CJK TC",
                "Noto Sans CJK KR",
                "Noto Sans CJK HK",
                "Source Han Sans SC",
                "WenQuanYi Micro Hei",
                "WenQuanYi Zen Hei",
                "Droid Sans Fallback",
            ],
            &[
                "Noto Serif CJK SC",
                "Noto Serif CJK JP",
                "Noto Serif CJK TC",
                "Noto Serif CJK KR",
                "AR PL UMing CN",
            ],
        ),
        ScriptGroup::Kana => (
            &[
                "Noto Sans CJK JP",
                "Source Han Sans JP",
                "Noto Sans CJK SC",
                "Droid Sans Fallback",
            ],
            &["Noto Serif CJK JP", "IPAMincho"],
        ),
        ScriptGroup::Hangul => (
            &[
                "Noto Sans CJK KR",
                "Source Han Sans KR",
                "NanumGothic",
                "UnDotum",
                "Droid Sans Fallback",
            ],
            &["Noto Serif CJK KR", "NanumMyeongjo", "UnBatang"],
        ),
        ScriptGroup::Bopomofo => (
            &[
                "Noto Sans CJK TC",
                "Noto Sans CJK SC",
                "Droid Sans Fallback",
            ],
            &[],
        ),
        ScriptGroup::Yi => (&["Noto Sans Yi"], &[]),
    };
    if serif {
        out.extend_from_slice(serif_list);
        out.extend_from_slice(sans_list);
    } else {
        out.extend_from_slice(sans_list);
        out.extend_from_slice(serif_list);
    }
    match script_group(ch) {
        ScriptGroup::Emoji => out.extend_from_slice(&[
            "Noto Emoji",
            "Symbola",
            "DejaVu Sans",
            "Noto Sans Symbols2",
            "Noto Sans Symbols",
            "OpenSymbol",
        ]),
        ScriptGroup::Symbol => {
            if serif {
                out.push("DejaVu Serif");
            } else if class == FontClass::Mono {
                out.push("DejaVu Sans Mono");
            }
            out.extend_from_slice(&[
                "DejaVu Sans",
                "Noto Sans Symbols2",
                "Noto Sans Symbols",
                "Noto Sans Math",
                "OpenSymbol",
                "Symbola",
                "FreeSerif",
                "Noto Emoji",
            ]);
        }
        _ => {}
    }
    // Generic text chain in the base's class, then the other classes.
    let sans: &[&str] = &["Noto Sans", "DejaVu Sans", "Liberation Sans", "FreeSans"];
    let serif_chain: &[&str] = &[
        "Noto Serif",
        "DejaVu Serif",
        "Liberation Serif",
        "FreeSerif",
    ];
    let mono: &[&str] = &[
        "DejaVu Sans Mono",
        "Noto Sans Mono",
        "Liberation Mono",
        "FreeMono",
    ];
    match class {
        FontClass::Sans => {
            out.extend_from_slice(sans);
            out.extend_from_slice(serif_chain);
        }
        FontClass::Serif => {
            out.extend_from_slice(serif_chain);
            out.extend_from_slice(sans);
        }
        FontClass::Mono => {
            out.extend_from_slice(mono);
            out.extend_from_slice(sans);
        }
    }
    // Symbol and emoji fonts last for text characters (e.g. rare punctuation).
    if !matches!(script_group(ch), ScriptGroup::Symbol | ScriptGroup::Emoji) {
        out.extend_from_slice(&[
            "Noto Sans Symbols2",
            "Noto Sans Symbols",
            "Noto Sans Math",
            "Symbola",
        ]);
    }
    let mut seen: Vec<&'static str> = Vec::with_capacity(out.len());
    out.retain(|f| {
        if seen.contains(f) {
            false
        } else {
            seen.push(f);
            true
        }
    });
    out
}

/// Best-effort design class from a family name, `None` when the name says nothing.
pub fn class_from_name(family: &str) -> Option<FontClass> {
    let lower = family.to_ascii_lowercase();
    let has_word = |w: &str| {
        lower
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|t| t == w)
    };
    if has_word("mono")
        || has_word("monospace")
        || has_word("code")
        || has_word("courier")
        || has_word("console")
    {
        Some(FontClass::Mono)
    } else if has_word("sans") {
        Some(FontClass::Sans)
    } else if has_word("serif")
        || has_word("roman")
        || has_word("mincho")
        || has_word("ming")
        || has_word("song")
    {
        Some(FontClass::Serif)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aliases_are_case_insensitive() {
        assert_eq!(aliases("calibri"), &["Carlito"]);
        assert_eq!(aliases("  CAMBRIA "), &["Caladea"]);
        assert_eq!(aliases("Aptos Display")[0], "Intos Display");
        assert_eq!(aliases("Times New Roman")[0], "Liberation Serif");
        assert!(aliases("No Such Font").is_empty());
        assert_eq!(aliases("宋体")[0], "Noto Serif CJK SC");
        // Localised East Asian names from `w:eastAsia`.
        assert_eq!(aliases("ＭＳ 明朝")[0], "Noto Serif CJK JP");
        assert_eq!(aliases("游ゴシック")[0], "Noto Sans CJK JP");
        assert_eq!(aliases("微软雅黑")[0], "Noto Sans CJK SC");
        assert_eq!(aliases("新細明體")[0], "Noto Serif CJK TC");
        assert_eq!(aliases("맑은 고딕")[0], "Noto Sans CJK KR");
        // Every candidate list is non-empty.
        assert!(ALIASES.iter().all(|(_, list)| !list.is_empty()));
    }

    #[test]
    fn generic_chains_by_class() {
        assert_eq!(generic_chain(FontClass::Sans), GENERIC_CHAIN);
        assert_eq!(generic_chain(FontClass::Serif)[0], "Noto Serif");
        assert_eq!(generic_chain(FontClass::Mono)[0], "DejaVu Sans Mono");
    }

    #[test]
    fn alias_table_has_no_duplicates() {
        for (i, (a, _)) in ALIASES.iter().enumerate() {
            for (b, _) in &ALIASES[i + 1..] {
                assert!(!a.eq_ignore_ascii_case(b), "duplicate alias {a}");
            }
        }
    }

    #[test]
    fn line_em_table() {
        assert_eq!(word_line_em("aptos"), Some(2500.0 / 2048.0));
        assert_eq!(word_line_em("Calibri Light"), Some(2500.0 / 2048.0));
        assert_eq!(word_line_em("TIMES NEW ROMAN"), Some(2355.0 / 2048.0));
        assert_eq!(word_line_em("Courier New"), Some(2320.0 / 2048.0));
        assert_eq!(word_line_em("Carlito"), None);
    }

    #[test]
    fn weight_suffixes() {
        assert_eq!(
            split_weight_suffix("Carlito26 Light"),
            Some(("Carlito26", 300))
        );
        assert_eq!(split_weight_suffix("Aptos SemiBold"), Some(("Aptos", 600)));
        assert_eq!(
            split_weight_suffix("Segoe UI Semilight"),
            Some(("Segoe UI", 350))
        );
        assert_eq!(split_weight_suffix("Inter ExtraBold"), Some(("Inter", 800)));
        assert_eq!(
            split_weight_suffix("Inter Extra Light"),
            Some(("Inter", 200))
        );
        assert_eq!(split_weight_suffix("Arial Black"), Some(("Arial", 900)));
        assert_eq!(split_weight_suffix("Foo-Medium"), Some(("Foo", 500)));
        assert_eq!(split_weight_suffix("Light"), None);
        assert_eq!(split_weight_suffix("Calibri"), None);
        assert_eq!(split_weight_suffix("Lightning"), None);
        assert_eq!(split_weight_suffix("Highlight"), None);
        assert_eq!(split_weight_suffix("宋体 Bold"), Some(("宋体", 700)));
        assert_eq!(split_weight_suffix("体Bold"), None);
        let ws = weight_suffix("Segoe UI Semi-Light ").expect("suffix");
        assert_eq!(
            (ws.base, ws.suffix, ws.weight),
            ("Segoe UI", "Semi-Light", 350)
        );
        assert_eq!(ws.compact(), "semilight");
    }

    #[test]
    fn scripts() {
        assert_eq!(script_group('a'), ScriptGroup::Text);
        assert_eq!(script_group('Ω'), ScriptGroup::Text);
        assert_eq!(script_group('中'), ScriptGroup::Han);
        assert_eq!(script_group('あ'), ScriptGroup::Kana);
        assert_eq!(script_group('한'), ScriptGroup::Hangul);
        assert_eq!(script_group('א'), ScriptGroup::Hebrew);
        assert_eq!(script_group('ب'), ScriptGroup::Arabic);
        assert_eq!(script_group('क'), ScriptGroup::Devanagari);
        assert_eq!(script_group('😀'), ScriptGroup::Emoji);
        assert_eq!(script_group('→'), ScriptGroup::Symbol);
        assert_eq!(script_group('❖'), ScriptGroup::Symbol);
    }

    #[test]
    fn fallback_chain_order() {
        let serif = fallback_families('א', FontClass::Serif);
        assert_eq!(serif[0], "Noto Serif Hebrew");
        let sans = fallback_families('א', FontClass::Sans);
        assert_eq!(sans[0], "Noto Sans Hebrew");
        let emoji = fallback_families('😀', FontClass::Sans);
        assert_eq!(emoji[0], "Noto Emoji");
        assert!(!emoji.contains(&"Noto Color Emoji"));
        let han = fallback_families('中', FontClass::Serif);
        assert_eq!(han[0], "Noto Serif CJK SC");
        // No duplicates.
        for list in [serif, sans, emoji, han] {
            for (i, f) in list.iter().enumerate() {
                assert!(!list[i + 1..].contains(f), "duplicate {f}");
            }
        }
    }

    #[test]
    fn classes_from_names() {
        assert_eq!(class_from_name("Noto Sans Hebrew"), Some(FontClass::Sans));
        assert_eq!(class_from_name("Liberation Serif"), Some(FontClass::Serif));
        assert_eq!(class_from_name("DejaVu Sans Mono"), Some(FontClass::Mono));
        assert_eq!(class_from_name("Times New Roman"), Some(FontClass::Serif));
        assert_eq!(class_from_name("Carlito"), None);
    }
}
