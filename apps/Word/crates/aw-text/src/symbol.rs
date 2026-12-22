//! Recoding of characters set in Word's symbol fonts (Symbol, Wingdings, Wingdings 2) to
//! Unicode, so they can be drawn with fonts that exist on Linux.
//!
//! Word stores symbol-font text either in the private-use area (`w:sym w:char="F0B7"`, i.e.
//! U+F0B7) or as plain 8-bit codes (U+00B7 in a run whose font is Symbol). Both forms are
//! accepted. Tables: the Adobe Symbol encoding (Unicode's SYMBOL.TXT) and the Wingdings
//! mapping added to Unicode 7.0, with a few entries swapped for widely available
//! equivalents (noted inline) so the common list bullets render with DejaVu Sans; the
//! Symbol bullet itself is drawn with the Calibri substitute (see `map_symbol_char`).

/// A recognised symbol font.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SymbolFont {
    Symbol,
    Wingdings,
    Wingdings2,
}

fn symbol_font(name: &str) -> Option<SymbolFont> {
    let name = name.trim();
    if name.eq_ignore_ascii_case("Symbol") || name.eq_ignore_ascii_case("Symbol MT") {
        Some(SymbolFont::Symbol)
    } else if name.eq_ignore_ascii_case("Wingdings") {
        Some(SymbolFont::Wingdings)
    } else if name.eq_ignore_ascii_case("Wingdings 2") {
        Some(SymbolFont::Wingdings2)
    } else {
        None
    }
}

/// Adobe Symbol encoding, codes 0x20..=0xFF (0 = undefined).
#[rustfmt::skip]
const SYMBOL: [u32; 224] = [
    // 0x20
    0x0020, 0x0021, 0x2200, 0x0023, 0x2203, 0x0025, 0x0026, 0x220B,
    0x0028, 0x0029, 0x2217, 0x002B, 0x002C, 0x2212, 0x002E, 0x002F,
    // 0x30
    0x0030, 0x0031, 0x0032, 0x0033, 0x0034, 0x0035, 0x0036, 0x0037,
    0x0038, 0x0039, 0x003A, 0x003B, 0x003C, 0x003D, 0x003E, 0x003F,
    // 0x40
    0x2245, 0x0391, 0x0392, 0x03A7, 0x0394, 0x0395, 0x03A6, 0x0393,
    0x0397, 0x0399, 0x03D1, 0x039A, 0x039B, 0x039C, 0x039D, 0x039F,
    // 0x50
    0x03A0, 0x0398, 0x03A1, 0x03A3, 0x03A4, 0x03A5, 0x03C2, 0x03A9,
    0x039E, 0x03A8, 0x0396, 0x005B, 0x2234, 0x005D, 0x22A5, 0x005F,
    // 0x60 (0x60 is the radical extender; U+203E OVERLINE is its closest Unicode form)
    0x203E, 0x03B1, 0x03B2, 0x03C7, 0x03B4, 0x03B5, 0x03C6, 0x03B3,
    0x03B7, 0x03B9, 0x03D5, 0x03BA, 0x03BB, 0x03BC, 0x03BD, 0x03BF,
    // 0x70
    0x03C0, 0x03B8, 0x03C1, 0x03C3, 0x03C4, 0x03C5, 0x03D6, 0x03C9,
    0x03BE, 0x03C8, 0x03B6, 0x007B, 0x007C, 0x007D, 0x223C, 0x0000,
    // 0x80..0x9F: undefined
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    // 0xA0 (Windows Symbol has the euro at 0xA0)
    0x20AC, 0x03D2, 0x2032, 0x2264, 0x2044, 0x221E, 0x0192, 0x2663,
    0x2666, 0x2665, 0x2660, 0x2194, 0x2190, 0x2191, 0x2192, 0x2193,
    // 0xB0
    0x00B0, 0x00B1, 0x2033, 0x2265, 0x00D7, 0x221D, 0x2202, 0x2022,
    0x00F7, 0x2260, 0x2261, 0x2248, 0x2026, 0x23D0, 0x23AF, 0x21B5,
    // 0xC0
    0x2135, 0x2111, 0x211C, 0x2118, 0x2297, 0x2295, 0x2205, 0x2229,
    0x222A, 0x2283, 0x2287, 0x2284, 0x2282, 0x2286, 0x2208, 0x2209,
    // 0xD0
    0x2220, 0x2207, 0x00AE, 0x00A9, 0x2122, 0x220F, 0x221A, 0x22C5,
    0x00AC, 0x2227, 0x2228, 0x21D4, 0x21D0, 0x21D1, 0x21D2, 0x21D3,
    // 0xE0
    0x25CA, 0x27E8, 0x00AE, 0x00A9, 0x2122, 0x2211, 0x239B, 0x239C,
    0x239D, 0x23A1, 0x23A2, 0x23A3, 0x23A7, 0x23A8, 0x23A9, 0x23AA,
    // 0xF0 (0xF0 is undefined; it holds the Apple logo on the Mac)
    0x0000, 0x27E9, 0x222B, 0x2320, 0x23AE, 0x2321, 0x239E, 0x239F,
    0x23A0, 0x23A4, 0x23A5, 0x23A6, 0x23AB, 0x23AC, 0x23AD, 0x0000,
];

/// Wingdings, codes 0x20..=0xFF (0 = no Unicode equivalent).
#[rustfmt::skip]
const WINGDINGS: [u32; 224] = [
    // 0x20 (0x30-0x32 use the U+1F5C0 folder/document forms, which outline fonts cover)
    0x0020, 0x1F589, 0x2702, 0x2701, 0x1F453, 0x1F56D, 0x1F56E, 0x1F56F,
    0x1F57F, 0x2706, 0x1F582, 0x1F583, 0x1F4EA, 0x1F4EB, 0x1F4EC, 0x1F4ED,
    // 0x30
    0x1F5C0, 0x1F5C1, 0x1F5CB, 0x1F5CF, 0x1F5D0, 0x1F5C4, 0x231B, 0x1F5AE,
    0x1F5B0, 0x1F5B2, 0x1F5B3, 0x1F5B4, 0x1F5AB, 0x1F5AC, 0x2707, 0x270D,
    // 0x40
    0x1F58E, 0x270C, 0x1F44C, 0x1F44D, 0x1F44E, 0x261C, 0x261E, 0x261D,
    0x261F, 0x1F590, 0x263A, 0x1F610, 0x2639, 0x1F4A3, 0x2620, 0x1F3F3,
    // 0x50 (0x53 droplet: U+1F322 instead of the emoji U+1F4A7)
    0x1F3F1, 0x2708, 0x263C, 0x1F322, 0x2744, 0x1F546, 0x271E, 0x1F548,
    0x2720, 0x2721, 0x262A, 0x262F, 0x0950, 0x2638, 0x2648, 0x2649,
    // 0x60
    0x264A, 0x264B, 0x264C, 0x264D, 0x264E, 0x264F, 0x2650, 0x2651,
    0x2652, 0x2653, 0x1F670, 0x1F675, 0x25CF, 0x1F53E, 0x25A0, 0x25A1,
    // 0x70
    0x1F790, 0x2751, 0x2752, 0x2B27, 0x29EB, 0x25C6, 0x2756, 0x2B25,
    0x2327, 0x2BB9, 0x2318, 0x1F3F5, 0x1F3F6, 0x1F676, 0x1F677, 0x0000,
    // 0x80
    0x24EA, 0x2460, 0x2461, 0x2462, 0x2463, 0x2464, 0x2465, 0x2466,
    0x2467, 0x2468, 0x2469, 0x24FF, 0x2776, 0x2777, 0x2778, 0x2779,
    // 0x90
    0x277A, 0x277B, 0x277C, 0x277D, 0x277E, 0x277F, 0x1F662, 0x1F660,
    0x1F661, 0x1F663, 0x1F65E, 0x1F65C, 0x1F65D, 0x1F65F, 0x00B7, 0x2022,
    // 0xA0
    0x25AA, 0x26AA, 0x1F786, 0x1F788, 0x25C9, 0x25CE, 0x1F53F, 0x25AA,
    0x25FB, 0x1F7C2, 0x2726, 0x2605, 0x2736, 0x2734, 0x2739, 0x2735,
    // 0xB0
    0x2BD0, 0x2316, 0x27E1, 0x2311, 0x2BD1, 0x272A, 0x2730, 0x1F550,
    0x1F551, 0x1F552, 0x1F553, 0x1F554, 0x1F555, 0x1F556, 0x1F557, 0x1F558,
    // 0xC0
    0x1F559, 0x1F55A, 0x1F55B, 0x2BB0, 0x2BB1, 0x2BB2, 0x2BB3, 0x2BB4,
    0x2BB5, 0x2BB6, 0x2BB7, 0x1F66A, 0x1F66B, 0x1F655, 0x1F654, 0x1F657,
    // 0xD0 (0xD8 arrowhead bullet: U+27A2, as in Word's bullet library rendering)
    0x1F656, 0x1F650, 0x1F651, 0x1F652, 0x1F653, 0x232B, 0x2326, 0x2B98,
    0x27A2, 0x2B99, 0x2B9B, 0x2B88, 0x2B8A, 0x2B89, 0x2B8B, 0x1F868,
    // 0xE0
    0x1F86A, 0x1F869, 0x1F86B, 0x1F86C, 0x1F86D, 0x1F86F, 0x1F86E, 0x1F878,
    0x1F87A, 0x1F879, 0x1F87B, 0x1F87C, 0x1F87D, 0x1F87F, 0x1F87E, 0x21E6,
    // 0xF0 (0xFB-0xFE: U+2718/U+2714/U+2612/U+2611, the classic check-box forms)
    0x21E8, 0x21E7, 0x21E9, 0x2B04, 0x21F3, 0x2B00, 0x2B01, 0x2B03,
    0x2B02, 0x1F8AC, 0x1F8AD, 0x2718, 0x2714, 0x2612, 0x2611, 0x0000,
];

/// The few Wingdings 2 codes documents commonly use (check marks and boxes).
const WINGDINGS2: &[(u8, u32)] = &[
    (b'O', 0x2717), // ballot X
    (b'P', 0x2713), // check mark
    (b'R', 0x2611), // ballot box with check
    (b'T', 0x2612), // ballot box with X
    (0xA3, 0x2610), // ballot box
];

/// Family used to draw a recoded character: DejaVu Sans covers Latin, Greek, the arrows,
/// maths, geometric shapes and dingbats used by bullets; Noto Sans Symbols2 covers the
/// Unicode 7 pictographs, ornaments and extended arrows.
fn display_family(u: u32) -> &'static str {
    let dejavu = matches!(
        u,
        0x0000..=0x1FFF
            | 0x2000..=0x2311
            | 0x2318..=0x2328
            | 0x232B..=0x232C
            | 0x239B..=0x23AE
            | 0x23D0
            | 0x2460..=0x2469
            | 0x2500..=0x26B8
            | 0x2701..=0x2704
            | 0x2706..=0x2709
            | 0x270C..=0x2727
            | 0x2729..=0x274B
            | 0x274D
            | 0x274F..=0x2752
            | 0x2756
            | 0x2758..=0x275E
            | 0x2761..=0x2794
            | 0x2798..=0x27AF
            | 0x27B1..=0x27BE
            | 0x27E0
            | 0x27E6..=0x27EB
            | 0x2B00..=0x2B1A
            | 0x2B1F..=0x2B24
            | 0x1F600..=0x1F623
    );
    if dejavu {
        "DejaVu Sans"
    } else {
        "Noto Sans Symbols2"
    }
}

/// Recode a character from a symbol font for display: returns (family to draw with,
/// replacement char). Characters of other fonts, and codes a symbol font leaves undefined,
/// are returned unchanged with the font as given.
pub(crate) fn map_symbol_char(font: &str, ch: char) -> (String, char) {
    let unchanged = || (font.to_string(), ch);
    let Some(kind) = symbol_font(font) else {
        return unchanged();
    };
    let c = ch as u32;
    // PUA form (U+F020..U+F0FF) or 8-bit form (U+0020..U+00FF).
    let code = match c {
        0xF020..=0xF0FF => c - 0xF000,
        0x0020..=0x00FF => c,
        _ => return unchanged(),
    };
    let mapped = match kind {
        SymbolFont::Symbol => SYMBOL[(code - 0x20) as usize],
        SymbolFont::Wingdings => WINGDINGS[(code - 0x20) as usize],
        SymbolFont::Wingdings2 => WINGDINGS2
            .iter()
            .find(|(k, _)| u32::from(*k) == code)
            .map(|(_, u)| *u)
            .unwrap_or(0),
    };
    match char::from_u32(mapped) {
        // Word's default list bullet (Symbol 0xB7). Symbol's bullet is a large round dot
        // (about 0.36 em wide, centred 0.3 em above the baseline); Calibri's (Carlito's)
        // is the same size and is what Word for the web draws, while DejaVu's is a third
        // smaller and sits higher. `resolve_symbol` falls back by coverage when no
        // Calibri substitute is installed.
        Some(out) if kind == SymbolFont::Symbol && mapped == 0x2022 => {
            (SYMBOL_BULLET_FAMILY.to_string(), out)
        }
        Some(out) if mapped != 0 => (display_family(mapped).to_string(), out),
        _ => unchanged(),
    }
}

/// Family that draws the Symbol font's bullet (see [`map_symbol_char`]).
const SYMBOL_BULLET_FAMILY: &str = "Calibri";

/// Every (font, code, replacement) the tables define, for tests and coverage checks.
#[cfg(test)]
pub(crate) fn all_mappings() -> Vec<(&'static str, u32, char)> {
    let mut out = Vec::new();
    for (i, &u) in SYMBOL.iter().enumerate() {
        if let Some(c) = char::from_u32(u).filter(|_| u != 0) {
            out.push(("Symbol", 0x20 + i as u32, c));
        }
    }
    for (i, &u) in WINGDINGS.iter().enumerate() {
        if let Some(c) = char::from_u32(u).filter(|_| u != 0) {
            out.push(("Wingdings", 0x20 + i as u32, c));
        }
    }
    for &(k, u) in WINGDINGS2 {
        if let Some(c) = char::from_u32(u) {
            out.push(("Wingdings 2", u32::from(k), c));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(font: &str, c: u32) -> (String, char) {
        map_symbol_char(font, char::from_u32(c).expect("valid char"))
    }

    #[test]
    fn word_bullets() {
        assert_eq!(map("Symbol", 0xF0B7), ("Calibri".into(), '\u{2022}'));
        assert_eq!(map("Symbol", 0x00B7), ("Calibri".into(), '\u{2022}'));
        assert_eq!(map("Wingdings", 0xF0A7), ("DejaVu Sans".into(), '\u{25AA}'));
        assert_eq!(map("Wingdings", 0xF076), ("DejaVu Sans".into(), '\u{2756}'));
        assert_eq!(map("Wingdings", 0x0076), ("DejaVu Sans".into(), '\u{2756}'));
        assert_eq!(map("Wingdings", 0xF0D8), ("DejaVu Sans".into(), '\u{27A2}'));
        assert_eq!(map("Wingdings", 0xF0FC), ("DejaVu Sans".into(), '\u{2714}'));
        assert_eq!(map("Wingdings", 0xF06F).1, '\u{25A1}');
        assert_eq!(map("Wingdings", 0xF0A8).1, '\u{25FB}');
        assert_eq!(map("Wingdings", 0xF06E).1, '\u{25A0}');
        assert_eq!(map("Wingdings", 0xF06C).1, '\u{25CF}');
        assert_eq!(map("Wingdings", 0xF071).1, '\u{2751}');
        assert_eq!(map("wingdings", 0xF0FE).1, '\u{2611}');
        assert_eq!(map("Wingdings 2", 0x0050).1, '\u{2713}');
    }

    #[test]
    fn symbol_greek_and_maths() {
        assert_eq!(map("Symbol", 'a' as u32).1, 'α');
        assert_eq!(map("Symbol", 'W' as u32).1, 'Ω');
        assert_eq!(map("Symbol", 0xF0A5).1, '∞');
        assert_eq!(map("Symbol", 0xF0A7).1, '♣');
        assert_eq!(map("Symbol", 0xF0D6).1, '√');
        assert_eq!(map("Symbol", '1' as u32).1, '1');
    }

    #[test]
    fn non_symbol_fonts_unchanged() {
        assert_eq!(map("Courier New", 'o' as u32), ("Courier New".into(), 'o'));
        assert_eq!(map("Calibri", 0xF0B7), ("Calibri".into(), '\u{F0B7}'));
        assert_eq!(map("Arial", 0x00B7), ("Arial".into(), '\u{B7}'));
    }

    #[test]
    fn undefined_codes_unchanged() {
        // Outside the 8-bit / PUA ranges.
        assert_eq!(map("Symbol", 0x2022), ("Symbol".into(), '\u{2022}'));
        // Undefined slots.
        assert_eq!(map("Symbol", 0xF080), ("Symbol".into(), '\u{F080}'));
        assert_eq!(map("Wingdings", 0xF0FF), ("Wingdings".into(), '\u{F0FF}'));
        assert_eq!(
            map("Wingdings 2", 0xF041),
            ("Wingdings 2".into(), '\u{F041}')
        );
        // Control characters are not recoded.
        assert_eq!(map("Symbol", 0x0009), ("Symbol".into(), '\t'));
    }

    #[test]
    fn every_entry_is_printable() {
        for (font, code, c) in all_mappings() {
            assert!(!c.is_control(), "{font} {code:#x} maps to a control char");
        }
    }
}
