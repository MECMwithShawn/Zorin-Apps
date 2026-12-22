//! Integration tests against the fonts installed on this machine (research/rust-stack.md
//! §3.1). Every test that needs a particular font skips with a message when it is missing.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use aw_text::{FaceId, FontClass, FontSystem, ShapeFeatures, map_symbol_char};

fn fonts() -> &'static FontSystem {
    static FONTS: OnceLock<FontSystem> = OnceLock::new();
    FONTS.get_or_init(FontSystem::new)
}

fn installed(family: &str) -> bool {
    fonts()
        .families()
        .iter()
        .any(|f| f.eq_ignore_ascii_case(family))
}

/// True (and a message) when any of `families` is missing.
fn skip_unless(families: &[&str]) -> bool {
    let missing: Vec<&&str> = families.iter().filter(|f| !installed(f)).collect();
    if missing.is_empty() {
        false
    } else {
        eprintln!("skipping: font(s) not installed: {missing:?}");
        true
    }
}

fn off() -> ShapeFeatures {
    ShapeFeatures::default()
}

fn width(face: FaceId, size: f32, text: &str, features: &ShapeFeatures) -> f32 {
    fonts()
        .shape(face, size, text, features)
        .iter()
        .map(|g| g.x_advance)
        .sum()
}

#[test]
fn font_system_is_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<FontSystem>();
    assert_send_sync::<Arc<FontSystem>>();
}

#[test]
fn resolves_word_fonts_to_substitutes() {
    let cases = [
        ("Calibri", "Carlito"),
        ("Cambria", "Caladea"),
        ("Times New Roman", "Liberation Serif"),
        ("Arial", "Liberation Sans"),
        ("Courier New", "Liberation Mono"),
        ("Aptos", "Intos"),
        ("Aptos Display", "Intos Display"),
        ("Georgia", "Gelasio"),
        ("Verdana", "Fauxdana"),
        ("Segoe UI", "Selawik"),
    ];
    for (requested, expected) in cases {
        if skip_unless(&[expected]) {
            continue;
        }
        let id = fonts().resolve(requested, false, false);
        let info = fonts().face_info(id);
        assert_eq!(info.family, expected, "{requested}");
        assert!(!info.requested.is_empty());
        assert!(
            !info.synthetic_bold && !info.synthetic_italic,
            "{requested}: {info:?}"
        );
        assert!(info.path.is_some());
        assert!(info.units_per_em >= 16);
        assert_eq!(fonts().substitute_name(requested), expected);
        // Case-insensitive and stable.
        assert_eq!(fonts().resolve(&requested.to_uppercase(), false, false), id);
        assert_eq!(fonts().resolve(requested, false, false), id);
    }
}

#[test]
fn unknown_families_use_the_generic_chain() {
    let id = fonts().resolve("No Such Font 12345", false, false);
    let info = fonts().face_info(id);
    assert!(!info.family.is_empty(), "resolve must find some face");
    let chain = ["Noto Sans", "DejaVu Sans", "Liberation Sans"];
    if chain.iter().any(|f| installed(f)) {
        assert!(chain.contains(&info.family.as_str()), "{info:?}");
    }
    // Empty and quoted names never fail either.
    assert!(
        !fonts()
            .face_info(fonts().resolve("", true, true))
            .family
            .is_empty()
    );
    if !skip_unless(&["Carlito"]) {
        assert_eq!(
            fonts()
                .face_info(fonts().resolve("\"Calibri\"", false, false))
                .family,
            "Carlito"
        );
    }
}

#[test]
fn real_bold_and_italic_faces() {
    if skip_unless(&["Carlito"]) {
        return;
    }
    let regular = fonts().resolve("Calibri", false, false);
    let bold = fonts().resolve("Calibri", true, false);
    let italic = fonts().resolve("Calibri", false, true);
    let bold_italic = fonts().resolve("Calibri", true, true);
    let ids = [regular, bold, italic, bold_italic];
    for (i, a) in ids.iter().enumerate() {
        for b in &ids[i + 1..] {
            assert_ne!(a, b);
        }
    }
    for (id, b, it) in [
        (regular, false, false),
        (bold, true, false),
        (italic, false, true),
        (bold_italic, true, true),
    ] {
        let info = fonts().face_info(id);
        assert_eq!(info.family, "Carlito");
        assert_eq!((info.bold, info.italic), (b, it), "{info:?}");
        assert!(!info.synthetic_bold && !info.synthetic_italic, "{info:?}");
    }
    let path = fonts().face_info(bold_italic).path.unwrap_or_default();
    assert!(path.to_string_lossy().contains("BoldItalic"), "{path:?}");
    // Carlito requested directly shares the faces.
    assert_eq!(fonts().resolve("Carlito", true, false), bold);
}

#[test]
fn synthetic_styles_when_the_family_lacks_them() {
    if !skip_unless(&["Carlito26"]) {
        // Calibri Light -> Carlito26 Light; its bold is synthetic (legacy one-weight family).
        let id = fonts().resolve("Calibri Light", true, false);
        let info = fonts().face_info(id);
        assert_eq!(info.family, "Carlito26");
        assert!(
            info.synthetic_bold && info.bold && !info.synthetic_italic,
            "{info:?}"
        );
        let light = fonts().face_info(fonts().resolve("Calibri Light", false, false));
        assert!(!light.bold && !light.synthetic_bold, "{light:?}");
        let light_italic = fonts().face_info(fonts().resolve("Calibri Light", false, true));
        assert!(
            light_italic.italic && !light_italic.synthetic_italic,
            "{light_italic:?}"
        );
    }
    if !skip_unless(&["Noto Sans Symbols2"]) {
        // Only a Regular face exists.
        let info = fonts().face_info(fonts().resolve("Noto Sans Symbols2", true, true));
        assert!(info.synthetic_bold && info.synthetic_italic, "{info:?}");
        assert!(info.bold && info.italic);
    }
}

#[test]
fn weight_named_families() {
    if !skip_unless(&["Intos"]) {
        // Aptos SemiBold -> Intos Semibold face (weight 600), not regular or bold.
        let info = fonts().face_info(fonts().resolve("Aptos SemiBold", false, false));
        assert_eq!(info.family, "Intos");
        let name = info.postscript_name.unwrap_or_default().to_lowercase();
        assert!(name.contains("semibold"), "{name}");
        // Aptos Light: Intos has no Light, nearest weight is Regular.
        let light = fonts().face_info(fonts().resolve("Aptos Light", false, false));
        assert_eq!(light.family, "Intos");
        assert!(!light.bold);
    }
    if !skip_unless(&["Selawik"]) {
        let info = fonts().face_info(fonts().resolve("Segoe UI Semilight", false, false));
        assert_eq!(info.family, "Selawik");
        let path = info.path.unwrap_or_default();
        assert!(path.to_string_lossy().ends_with("selawksl.ttf"), "{path:?}");
    }
}

#[test]
fn single_line_heights_match_word() {
    let cases = [
        // (requested, size, expected single, substitute that must be installed)
        ("Calibri", 11.0, 13.428, "Carlito"),
        ("Carlito", 11.0, 13.428, "Carlito"),
        ("Aptos", 12.0, 14.648, "Intos"),
        ("Intos", 12.0, 14.648, "Intos"),
        ("Aptos Display", 12.0, 14.648, "Intos Display"),
        ("Times New Roman", 12.0, 13.799, "Liberation Serif"),
        ("Liberation Serif", 12.0, 13.799, "Liberation Serif"),
        ("Arial", 11.0, 12.649, "Liberation Sans"),
        ("Courier New", 11.0, 12.461, "Liberation Mono"),
        ("Cambria", 11.0, 14.300, "Caladea"),
        ("Caladea", 11.0, 12.650, "Caladea"),
    ];
    for (requested, size, expected, needed) in cases {
        if skip_unless(&[needed]) {
            continue;
        }
        let id = fonts().resolve(requested, false, false);
        let m = fonts().line_metrics(id, size, requested);
        assert!(
            (m.single - expected).abs() < 0.01,
            "{requested} {size}pt: {} != {expected}",
            m.single
        );
        assert!((m.ascent + m.descent - m.single).abs() < 1e-4);
        assert!(
            m.ascent > m.descent && m.descent > 0.0,
            "{requested}: {m:?}"
        );
    }
}

#[test]
fn carlito_metrics_details() {
    if skip_unless(&["Carlito"]) {
        return;
    }
    let id = fonts().resolve("Calibri", false, false);
    let m = fonts().line_metrics(id, 2048.0, "Calibri");
    // Font units at 2048 pt (rust-stack §4.2).
    assert!((m.ascent - 1950.0).abs() < 0.01, "{m:?}");
    assert!((m.descent - 550.0).abs() < 0.01);
    assert!((m.underline_position - 103.0).abs() < 0.01); // post -103, y down
    assert!((m.underline_thickness - 194.0).abs() < 0.01);
    assert!((m.strikeout_position + 512.0).abs() < 0.01);
    assert!((m.strikeout_thickness - 134.0).abs() < 0.01);
    assert!((m.cap_height - 1314.0).abs() < 0.01);
    assert!((m.x_height - 978.0).abs() < 0.01);
    // Scales linearly.
    let m11 = fonts().line_metrics(id, 11.0, "Calibri");
    assert!((m11.ascent - 1950.0 / 2048.0 * 11.0).abs() < 1e-4);
}

#[test]
fn hello_world_widths() {
    let cases = [
        // (family, features kern?, expected width at 11 pt)
        ("Carlito", false, 51.4658),
        ("Carlito", true, 51.3638),
        ("Liberation Sans", false, 54.4092),
        ("Liberation Serif", false, 52.8516),
        ("Caladea", false, 52.4260),
        ("Caladea", true, 52.2280),
        ("Intos", false, 54.3071),
        ("Liberation Mono", false, 72.6118),
    ];
    for (family, kern, expected) in cases {
        if skip_unless(&[family]) {
            continue;
        }
        let id = fonts().resolve(family, false, false);
        let features = ShapeFeatures { kern, ..off() };
        let w = width(id, 11.0, "Hello world", &features);
        assert!(
            (w - expected).abs() < 0.01,
            "{family} kern={kern}: {w} != {expected}"
        );
    }
}

#[test]
fn aptos_theme_defaults_twin() {
    // GAPS.md §2.2: Aptos docDefaults = kern 2 + standardContextual (liga + clig, no calt).
    if skip_unless(&["Intos"]) {
        return;
    }
    let id = fonts().resolve("Aptos", false, false);
    let features = ShapeFeatures {
        kern: true,
        liga: true,
        clig: true,
        ..off()
    };
    let w = width(id, 11.0, "Hello world", &features);
    assert!((w - 54.1030).abs() < 0.01, "{w}");
    let w12 = width(id, 12.0, "Hello world", &features);
    assert!((w12 - w * 12.0 / 11.0).abs() < 1e-3);
}

#[test]
fn clusters_are_byte_offsets() {
    if skip_unless(&["Carlito"]) {
        return;
    }
    let id = fonts().resolve("Calibri", false, false);
    let text = "aé–b";
    let glyphs = fonts().shape(id, 11.0, text, &off());
    let clusters: Vec<u32> = glyphs.iter().map(|g| g.cluster).collect();
    assert_eq!(clusters, vec![0, 1, 3, 6]);
    assert!(glyphs.iter().all(|g| g.gid != 0));
    assert!(fonts().shape(id, 11.0, "", &off()).is_empty());
    // Garbage sizes do not panic and give zero advances.
    assert!(
        fonts()
            .shape(id, f32::NAN, "x", &off())
            .iter()
            .all(|g| g.x_advance == 0.0)
    );
}

#[test]
fn ligature_toggle_changes_glyph_count() {
    let candidates = [
        "Carlito",
        "Liberation Serif",
        "DejaVu Serif",
        "DejaVu Sans",
        "Caladea",
        "Intos",
    ];
    let mut tested = 0;
    for family in candidates {
        if !installed(family) {
            continue;
        }
        let id = fonts().resolve(family, false, false);
        let plain = fonts().shape(id, 11.0, "ffi", &off());
        let liga = fonts().shape(
            id,
            11.0,
            "ffi",
            &ShapeFeatures {
                liga: true,
                ..off()
            },
        );
        assert_eq!(plain.len(), 3, "{family}: ligatures must be off by default");
        if liga.len() < plain.len() {
            // The ligature glyph's cluster is the first char.
            assert_eq!(liga[0].cluster, 0);
            tested += 1;
        } else {
            // Carlito (like Calibri) has an ffi ligature: the toggle must reach it.
            assert_ne!(family, "Carlito", "Carlito's ffi ligature was not applied");
        }
    }
    if tested == 0 {
        eprintln!("skipping: no installed candidate font has an ffi ligature");
    }
}

#[test]
fn extra_features_apply() {
    if skip_unless(&["Carlito"]) {
        return;
    }
    // Carlito has tabular/proportional figures? Compare onum: just check it does not break.
    let id = fonts().resolve("Calibri", false, false);
    let features = ShapeFeatures {
        extra: vec![(*b"tnum", 1), (*b"onum", 1)],
        ..off()
    };
    let glyphs = fonts().shape(id, 11.0, "0123456789", &features);
    assert_eq!(glyphs.len(), 10);
    let advances: Vec<f32> = glyphs.iter().map(|g| g.x_advance).collect();
    assert!(advances.iter().all(|a| *a > 0.0));
    let first = advances[0];
    assert!(
        advances.iter().all(|a| (a - first).abs() < 1e-4),
        "tnum: {advances:?}"
    );
}

#[test]
fn rtl_runs_come_back_in_visual_order() {
    let hebrew = fonts().resolve("Times New Roman", false, false);
    if !fonts().has_glyph(hebrew, 'ש') {
        eprintln!("skipping: Times New Roman substitute lacks Hebrew");
        return;
    }
    let text = "שלום";
    let rtl = ShapeFeatures { rtl: true, ..off() };
    let glyphs = fonts().shape(hebrew, 12.0, text, &rtl);
    let clusters: Vec<u32> = glyphs.iter().map(|g| g.cluster).collect();
    assert_eq!(clusters, vec![6, 4, 2, 0]);
    assert!(glyphs.iter().all(|g| g.gid != 0));

    if let Some(arabic) = fonts().fallback('ب', fonts().resolve("Calibri", false, false)) {
        let text = "بسم";
        let glyphs = fonts().shape(arabic, 12.0, text, &rtl);
        assert!(!glyphs.is_empty());
        assert!(
            glyphs.windows(2).all(|w| w[0].cluster >= w[1].cluster),
            "{glyphs:?}"
        );
        // Joining forms are applied even with Word's typography defaults off.
        let isolated: Vec<u16> = text
            .chars()
            .map(|c| fonts().glyph_id(arabic, c))
            .rev()
            .collect();
        let shaped: Vec<u16> = glyphs.iter().map(|g| g.gid).collect();
        assert_ne!(shaped, isolated, "Arabic contextual forms were not applied");
    }
}

#[test]
fn fallback_finds_script_fonts() {
    let base = fonts().resolve("Calibri", false, false);
    let cases: [(char, &[&str]); 5] = [
        (
            '中',
            &[
                "Noto Sans CJK SC",
                "Noto Sans CJK JP",
                "Droid Sans Fallback",
                "Noto Serif CJK SC",
            ],
        ),
        ('א', &["Noto Sans Hebrew", "DejaVu Sans", "Liberation Sans"]),
        (
            'ب',
            &["Noto Sans Arabic", "Noto Naskh Arabic", "DejaVu Sans"],
        ),
        ('😀', &["Noto Emoji", "DejaVu Sans", "Symbola"]),
        ('क', &["Noto Sans Devanagari", "Noto Serif Devanagari"]),
    ];
    for (ch, families) in cases {
        if !families.iter().any(|f| installed(f)) {
            eprintln!("skipping fallback for {ch:?}: none of {families:?} installed");
            continue;
        }
        let found = fonts().fallback(ch, base);
        let Some(face) = found else {
            panic!("no fallback for {ch:?}");
        };
        assert!(fonts().has_glyph(face, ch), "{ch:?}");
        let info = fonts().face_info(face);
        assert_ne!(
            info.family, "Noto Color Emoji",
            "colour-only fonts cannot be drawn"
        );
        assert!(
            fonts()
                .rasterize(face, fonts().glyph_id(face, ch), 24.0, 0.0)
                .is_some(),
            "{ch:?} in {info:?}"
        );
        // Cached and stable.
        assert_eq!(fonts().fallback(ch, base), found);
    }
    // A face that has the glyph is its own fallback.
    if installed("Carlito") {
        assert_eq!(fonts().fallback('a', base), Some(base));
    }
    // Nothing covers a control character or an unassigned private-use code.
    assert_eq!(fonts().fallback('\u{1}', base), None);
}

#[test]
fn fallback_keeps_style_and_class() {
    if !skip_unless(&["Carlito", "Noto Sans Hebrew"]) {
        let base = fonts().resolve("Calibri", true, false);
        let face = fonts().fallback('א', base).expect("Hebrew fallback");
        let info = fonts().face_info(face);
        assert_eq!(info.family, "Noto Sans Hebrew");
        assert!(info.bold, "{info:?}");
    }
    if !skip_unless(&["Caladea", "Noto Serif Hebrew"]) {
        let serif = fonts().resolve("Cambria", false, false);
        assert_eq!(fonts().face_class(serif), FontClass::Serif);
        let face = fonts().fallback('א', serif).expect("Hebrew fallback");
        assert_eq!(fonts().face_info(face).family, "Noto Serif Hebrew");
    }
    if !skip_unless(&["Carlito", "Noto Sans CJK SC"]) {
        let base = fonts().resolve("Calibri", false, true);
        let face = fonts().fallback('中', base).expect("CJK fallback");
        let info = fonts().face_info(face);
        assert!(info.family.starts_with("Noto Sans CJK"), "{info:?}");
        assert!(info.synthetic_italic, "CJK has no italic: {info:?}");
    }
}

#[test]
fn rasterizes_a() {
    if skip_unless(&["Carlito"]) {
        return;
    }
    let face = fonts().resolve("Calibri", false, false);
    let gid = fonts().glyph_id(face, 'A');
    assert_ne!(gid, 0);
    let bmp = fonts().rasterize(face, gid, 32.0, 0.0).expect("bitmap");
    assert_eq!(bmp.alpha.len(), (bmp.width * bmp.height) as usize);
    assert!(
        bmp.width >= 15 && bmp.width <= 24,
        "{}x{}",
        bmp.width,
        bmp.height
    );
    // Cap height 1314/2048 em = 20.5 px.
    assert!(bmp.height >= 20 && bmp.height <= 23, "{}", bmp.height);
    assert!(bmp.top >= 20 && bmp.top <= 22, "top {}", bmp.top);
    assert!(bmp.left >= -1 && bmp.left <= 2, "left {}", bmp.left);
    let coverage: u64 = bmp.alpha.iter().map(|&a| u64::from(a)).sum();
    assert!(coverage > 0);
    assert!(bmp.alpha.contains(&255), "solid interior expected");

    // Subpixel shifts move ink; a shift that rounds to a whole pixel moves `left`.
    let shifted = fonts().rasterize(face, gid, 32.0, 0.5).expect("bitmap");
    assert_ne!(shifted.alpha, bmp.alpha);
    let carried = fonts().rasterize(face, gid, 32.0, 0.9).expect("bitmap");
    assert_eq!(carried.left, bmp.left + 1);
    assert_eq!(carried.alpha, bmp.alpha);

    // Cached result identical.
    assert_eq!(fonts().rasterize(face, gid, 32.0, 0.0), Some(bmp.clone()));

    // Space has no ink; bad sizes are rejected.
    assert!(
        fonts()
            .rasterize(face, fonts().glyph_id(face, ' '), 32.0, 0.0)
            .is_none()
    );
    assert!(fonts().rasterize(face, gid, 0.0, 0.0).is_none());
    assert!(fonts().rasterize(face, gid, f32::NAN, 0.0).is_none());
    assert!(fonts().rasterize(face, gid, -5.0, 0.0).is_none());
    assert!(fonts().rasterize(face, gid, 1.0e9, 0.0).is_none());
    assert!(fonts().rasterize(face, u16::MAX, 32.0, 0.0).is_none());
}

#[test]
fn synthetic_bold_and_italic_rasterize_differently() {
    if skip_unless(&["Noto Sans Symbols2"]) {
        return;
    }
    let regular = fonts().resolve("Noto Sans Symbols2", false, false);
    let styled = fonts().resolve("Noto Sans Symbols2", true, true);
    let gid = fonts().glyph_id(regular, '\u{2756}');
    assert_ne!(gid, 0);
    let a = fonts().rasterize(regular, gid, 40.0, 0.0).expect("regular");
    let b = fonts().rasterize(styled, gid, 40.0, 0.0).expect("styled");
    let ink = |bmp: &aw_text::GlyphBitmap| bmp.alpha.iter().map(|&v| u64::from(v)).sum::<u64>();
    assert!(ink(&b) > ink(&a), "emboldened glyph must have more ink");
    assert!(b.width > a.width, "skew and stroke widen the box");
}

#[test]
fn symbol_bullets_render() {
    let cases = [
        ("Symbol", '\u{F0B7}', '\u{2022}'),
        ("Symbol", '\u{00B7}', '\u{2022}'),
        ("Wingdings", '\u{F0A7}', '\u{25AA}'),
        ("Wingdings", '\u{F076}', '\u{2756}'),
        ("Wingdings", '\u{F0D8}', '\u{27A2}'),
        ("Wingdings", '\u{F0FC}', '\u{2714}'),
        ("Wingdings", '\u{F06F}', '\u{25A1}'),
        ("Wingdings", '\u{F0A8}', '\u{25FB}'),
    ];
    for (font, code, expected) in cases {
        let (family, mapped) = map_symbol_char(font, code);
        assert_eq!(mapped, expected, "{font} {code:?}");
        if !installed(&family) {
            eprintln!("skipping coverage of {expected:?}: {family} not installed");
            continue;
        }
        let face = fonts().resolve(&family, false, false);
        assert!(fonts().has_glyph(face, mapped), "{family} lacks {mapped:?}");
        let (sface, sch) = fonts().resolve_symbol(font, code, false, false);
        assert_eq!(sch, expected);
        assert!(fonts().has_glyph(sface, sch));
    }
    assert_eq!(
        map_symbol_char("Courier New", 'o'),
        ("Courier New".to_string(), 'o')
    );
}

#[test]
fn symbol_family_hints_cover_the_tables() {
    if skip_unless(&["DejaVu Sans", "Noto Sans Symbols2"]) {
        return;
    }
    let mut missing = Vec::new();
    for font in ["Symbol", "Wingdings"] {
        for code in 0xF020u32..=0xF0FF {
            let Some(ch) = char::from_u32(code) else {
                continue;
            };
            let (family, mapped) = map_symbol_char(font, ch);
            if mapped == ch {
                continue;
            }
            let face = fonts().resolve(&family, false, false);
            if !fonts().has_glyph(face, mapped) {
                missing.push((font, code, mapped, family));
            }
        }
    }
    // A handful of Unicode 7 pictographs are covered by neither font; fallback handles
    // them. The bullets and arrows must all be covered.
    assert!(
        missing.len() <= 12,
        "uncovered symbol mappings: {missing:#x?}"
    );
}

#[test]
fn shape_cache_hits_return_identical_results() {
    if skip_unless(&["Carlito"]) {
        return;
    }
    let face = fonts().resolve("Calibri", false, false);
    let text = "Cache me if you can, 1234567";
    let features = ShapeFeatures {
        kern: true,
        ..off()
    };
    let first = fonts().shape(face, 11.0, text, &features);
    let before = fonts().cache_stats().shape.hits;
    let second = fonts().shape(face, 11.0, text, &features);
    assert_eq!(first, second);
    assert!(fonts().cache_stats().shape.hits > before);
    // Another size reuses the unit-space entry and scales exactly.
    let big = fonts().shape(face, 22.0, text, &features);
    for (a, b) in first.iter().zip(&big) {
        assert_eq!(a.gid, b.gid);
        assert!((a.x_advance * 2.0 - b.x_advance).abs() < 1e-4);
    }
    // Different features are a different entry.
    let unkerned = fonts().shape(face, 11.0, text, &off());
    assert_eq!(unkerned.len(), first.len());
}

#[test]
fn shaping_throughput_smoke() {
    if skip_unless(&["Carlito"]) {
        return;
    }
    let face = fonts().resolve("Calibri", false, false);
    // 10k distinct words (cache misses), then the same words again (cache hits).
    let syllables = [
        "lo", "rem", "ip", "sum", "do", "lor", "sit", "am", "et", "con", "sec", "tur",
    ];
    let words: Vec<String> = (0..10_000usize)
        .map(|i| {
            let mut w = String::new();
            let mut n = i;
            loop {
                w.push_str(syllables[n % syllables.len()]);
                n /= syllables.len();
                if n == 0 {
                    break;
                }
            }
            w.push_str(&(i % 7).to_string());
            w
        })
        .collect();
    let features = off();
    let t = Instant::now();
    let mut glyphs = 0usize;
    for w in &words {
        glyphs += fonts().shape(face, 11.0, w, &features).len();
    }
    let cold = t.elapsed();
    let t = Instant::now();
    for w in &words {
        glyphs += fonts().shape(face, 11.0, w, &features).len();
    }
    let warm = t.elapsed();
    eprintln!("shaped 10k words: cold {cold:?}, warm {warm:?} ({glyphs} glyphs)");
    assert!(cold.as_secs_f64() < 1.0, "cold shaping too slow: {cold:?}");
    assert!(
        warm.as_secs_f64() < 1.0,
        "cached shaping too slow: {warm:?}"
    );
}

#[test]
fn concurrent_use_is_consistent() {
    if skip_unless(&["Carlito"]) {
        return;
    }
    let shared = Arc::new(FontSystem::new());
    let expected = {
        let face = shared.resolve("Calibri", false, false);
        shared.shape(face, 11.0, "Hello world", &off())
    };
    let handles: Vec<_> = (0..4)
        .map(|t| {
            let fonts = shared.clone();
            let expected = expected.clone();
            std::thread::spawn(move || {
                for i in 0..200 {
                    let face = fonts.resolve("Calibri", i % 2 == 0, t % 2 == 0);
                    let _ = fonts.line_metrics(face, 11.0, "Calibri");
                    let regular = fonts.resolve("Calibri", false, false);
                    assert_eq!(fonts.shape(regular, 11.0, "Hello world", &off()), expected);
                    let _ = fonts.rasterize(
                        face,
                        fonts.glyph_id(face, 'g'),
                        12.0 + (i % 5) as f32,
                        0.25,
                    );
                    let _ = fonts.fallback('→', face);
                }
            })
        })
        .collect();
    for h in handles {
        h.join().expect("worker panicked");
    }
}

#[test]
fn families_list_is_clean() {
    let families = fonts().families();
    assert!(!families.is_empty(), "no fonts installed?");
    for pair in families.windows(2) {
        assert!(
            pair[0].to_lowercase() < pair[1].to_lowercase(),
            "not sorted/deduped: {pair:?}"
        );
    }
    assert!(
        families
            .iter()
            .all(|f| !f.starts_with('.') && !f.trim().is_empty())
    );
    for f in ["Carlito", "Caladea", "Liberation Serif", "DejaVu Sans"] {
        if Path::new("/usr/share/fonts").exists() && installed(f) {
            assert!(families.iter().any(|x| x == f));
        }
    }
}

#[test]
fn face_data_is_the_font_file() {
    if skip_unless(&["Carlito"]) {
        return;
    }
    let face = fonts().resolve("Calibri", false, false);
    let info = fonts().face_info(face);
    let (data, index) = fonts().face_data(face);
    assert_eq!(index, info.index);
    let path = info.path.expect("file font");
    let on_disk = std::fs::metadata(&path).expect("font file").len();
    assert_eq!(data.len() as u64, on_disk);
    // Faces of one file share the bytes.
    let (again, _) = fonts().face_data(fonts().resolve("Carlito", false, false));
    assert!(Arc::ptr_eq(&data, &again));
    assert_eq!(info.postscript_name.as_deref(), Some("Carlito-Regular"));
}

fn crosextra_dir() -> Option<PathBuf> {
    let dir = PathBuf::from("/usr/share/fonts/truetype/crosextra");
    dir.join("Carlito-Regular.ttf").exists().then_some(dir)
}

#[test]
fn with_font_dirs_only_sees_those_fonts() {
    let Some(dir) = crosextra_dir() else {
        eprintln!("skipping: crosextra fonts not installed");
        return;
    };
    let local = FontSystem::with_font_dirs(&[dir]);
    let families = local.families();
    assert_eq!(families, vec!["Caladea".to_string(), "Carlito".to_string()]);
    assert_eq!(
        local
            .face_info(local.resolve("Calibri", true, false))
            .family,
        "Carlito"
    );
    // No generic chain fonts here: still resolves to an installed face that sets Latin.
    let any = local.resolve("Arial", false, false);
    assert!(families.contains(&local.face_info(any).family));
    assert!(local.has_glyph(any, 'a'));
    // Nothing covers CJK in this set.
    assert_eq!(local.fallback('中', any), None);
}

#[test]
fn fonts_can_be_added_at_runtime() {
    let Some(dir) = crosextra_dir() else {
        eprintln!("skipping: crosextra fonts not installed");
        return;
    };
    let local = FontSystem::with_font_dirs(&[]);
    let before = local.resolve("Calibri", false, false);
    assert_eq!(before, FaceId(0));
    let added = local
        .add_font_file(&dir.join("Carlito-Regular.ttf"))
        .expect("readable");
    assert_eq!(added, vec!["Carlito".to_string()]);
    let face = local.resolve("Calibri", false, false);
    assert_eq!(local.face_info(face).family, "Carlito");
    // Bold now synthesised from the regular face.
    assert!(
        local
            .face_info(local.resolve("Calibri", true, false))
            .synthetic_bold
    );

    let bytes = std::fs::read(dir.join("Caladea-Regular.ttf")).expect("readable");
    assert_eq!(local.add_font_data(bytes), vec!["Caladea".to_string()]);
    let cambria = local.resolve("Cambria", false, false);
    let info = local.face_info(cambria);
    assert_eq!(info.family, "Caladea");
    assert!(info.path.is_none());
    assert_eq!(local.shape(cambria, 11.0, "Hi", &off()).len(), 2);
    assert!(local.add_font_dir(&dir) > 0);
    assert!(
        !local
            .face_info(local.resolve("Calibri", true, false))
            .synthetic_bold
    );
}

#[test]
fn startup_cost_is_reasonable() {
    let t = Instant::now();
    let fresh = FontSystem::new();
    let built = t.elapsed();
    let t = Instant::now();
    let face = fresh.resolve("Calibri", false, false);
    let _ = fresh.shape(face, 11.0, "Hello", &off());
    let first = t.elapsed();
    eprintln!(
        "FontSystem::new {built:?} ({} families); first resolve+shape {first:?}",
        fresh.families().len()
    );
    assert!(built.as_secs_f64() < 5.0);
}

#[test]
fn bitmap_only_fonts_are_never_resolved() {
    // Noto Color Emoji has CBDT bitmaps and no outlines: neither the screen renderer nor
    // the PDF exporter can draw it, so a document naming it gets a drawable face.
    if skip_unless(&["Noto Color Emoji"]) {
        return;
    }
    let id = fonts().resolve("Noto Color Emoji", false, false);
    let info = fonts().face_info(id);
    assert_ne!(info.family, "Noto Color Emoji", "{info:?}");
    assert!(!info.family.is_empty());
    let gid = fonts().glyph_id(id, 'A');
    assert!(fonts().rasterize(id, gid, 24.0, 0.0).is_some(), "{info:?}");
    // Emoji in such a run still reach a monochrome outline font through fallback.
    if let Some(face) = fonts().fallback('😀', id) {
        assert_ne!(fonts().face_info(face).family, "Noto Color Emoji");
        let gid = fonts().glyph_id(face, '😀');
        assert!(fonts().rasterize(face, gid, 24.0, 0.0).is_some());
    }
}

#[test]
fn localised_east_asian_names_resolve() {
    let cases = [
        ("ＭＳ 明朝", "Noto Serif CJK JP"),
        ("ＭＳ ゴシック", "Noto Sans CJK JP"),
        ("游ゴシック", "Noto Sans CJK JP"),
        ("微软雅黑", "Noto Sans CJK SC"),
        ("新細明體", "Noto Serif CJK TC"),
        ("맑은 고딕", "Noto Sans CJK KR"),
    ];
    for (requested, expected) in cases {
        if skip_unless(&[expected]) {
            continue;
        }
        let info = fonts().face_info(fonts().resolve(requested, false, false));
        assert_eq!(info.family, expected, "{requested}");
    }
}

#[test]
fn unknown_serif_families_stay_serif() {
    if skip_unless(&["Noto Serif"]) {
        return;
    }
    let id = fonts().resolve("No Such Serif 12345", false, false);
    assert_eq!(fonts().face_info(id).family, "Noto Serif");
    assert_eq!(fonts().face_class(id), FontClass::Serif);
    if !skip_unless(&["DejaVu Sans Mono"]) {
        let mono = fonts().resolve("No Such Mono 12345", false, false);
        assert_eq!(fonts().face_class(mono), FontClass::Mono);
    }
}

#[test]
fn giant_runs_are_shaped_but_not_cached() {
    let Some(dir) = crosextra_dir() else {
        eprintln!("skipping: crosextra fonts not installed");
        return;
    };
    let local = FontSystem::with_font_dirs(&[dir]);
    let face = local.resolve("Calibri", false, false);
    let text = "word ".repeat(20_000);
    let glyphs = local.shape(face, 11.0, &text, &off());
    assert_eq!(glyphs.len(), text.len());
    assert_eq!(
        glyphs.last().map(|g| g.cluster),
        Some(text.len() as u32 - 1)
    );
    let stats = local.cache_stats().shape;
    assert_eq!(
        stats.entries, 0,
        "a 100 kB run must not flush the word cache"
    );
    // Ordinary runs are cached.
    let _ = local.shape(face, 11.0, "word", &off());
    assert_eq!(local.cache_stats().shape.entries, 1);
}

#[test]
fn exhaustive_scan_finds_rare_scripts() {
    // U+10A80 OLD NORTH ARABIAN LETTER HEH is in no fallback chain: only the full scan of
    // installed families finds it.
    if skip_unless(&["Noto Sans Old North Arabian"]) {
        return;
    }
    let base = fonts().resolve("Calibri", false, false);
    let t = Instant::now();
    let face = fonts()
        .fallback('\u{10A80}', base)
        .expect("scan should find the font");
    let cold = t.elapsed();
    assert_eq!(
        fonts().face_info(face).family,
        "Noto Sans Old North Arabian"
    );
    let t = Instant::now();
    assert_eq!(fonts().fallback('\u{10A80}', base), Some(face));
    let cached = t.elapsed();
    // Later uncovered characters reuse the coverage index built by the first scan.
    let t = Instant::now();
    assert_eq!(fonts().fallback('\u{10A81}', base), Some(face));
    for c in 0xE000u32..0xE100 {
        let _ = fonts().fallback(char::from_u32(c).expect("PUA char"), base);
    }
    let warm = t.elapsed();
    eprintln!(
        "fallback scan: first {cold:?} (builds the index), cached {cached:?}, 257 more {warm:?}"
    );
    assert!(cold.as_secs_f64() < 2.0);
    assert!(warm.as_secs_f64() < 0.5, "{warm:?}");
}

#[test]
fn symbol_bullet_draws_with_the_calibri_substitute() {
    // Word's list bullet (Symbol 0xB7) is a round dot the size of Calibri's, lower and
    // larger than DejaVu's.
    if skip_unless(&["Carlito"]) {
        return;
    }
    for code in ['\u{F0B7}', '\u{00B7}'] {
        let (face, ch) = fonts().resolve_symbol("Symbol", code, false, false);
        assert_eq!(ch, '\u{2022}');
        assert_eq!(fonts().face_info(face).family, "Carlito");
        let bold = fonts().resolve_symbol("Symbol", code, true, false).0;
        assert!(fonts().has_glyph(bold, '\u{2022}'));
    }
}
