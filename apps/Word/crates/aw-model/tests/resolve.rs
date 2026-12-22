//! Property resolution: layering, MS-OI29500 toggles, fonts, theme colours, tabs, indents.

use std::sync::Arc;

use aw_model::template::{Paper, add_numbered_list, new_blank_document};
use aw_model::*;

fn letter() -> Document {
    new_blank_document(Paper::Letter)
}

fn add_style(doc: &mut Document, style: Style) {
    Arc::make_mut(&mut doc.styles).styles.push(style);
}

fn char_style(id: &str, based_on: Option<&str>, run: RunProps) -> Style {
    let mut s = Style::new(id, id, StyleKind::Character);
    s.based_on = based_on.map(str::to_owned);
    s.run = run;
    s
}

fn para_style(id: &str, based_on: Option<&str>, para: ParaProps, run: RunProps) -> Style {
    let mut s = Style::new(id, id, StyleKind::Paragraph);
    s.based_on = based_on.map(str::to_owned);
    s.para = para;
    s.run = run;
    s
}

fn rstyle(id: &str) -> RunProps {
    RunProps {
        style: Some(id.to_owned()),
        ..RunProps::default()
    }
}

fn italic(v: bool) -> RunProps {
    RunProps {
        italic: Some(v),
        ..RunProps::default()
    }
}

fn bold(v: bool) -> RunProps {
    RunProps {
        bold: Some(v),
        ..RunProps::default()
    }
}

fn pstyle(id: &str) -> ParaProps {
    ParaProps {
        style: Some(id.to_owned()),
        ..ParaProps::default()
    }
}

// --- toggles ----------------------------------------------------------------------------------

#[test]
fn emphasis_inside_italic_quote_is_upright() {
    let mut doc = letter();
    let quote = doc.ensure_builtin_style("Quote");
    let em = doc.ensure_builtin_style("Emphasis");
    assert!(
        doc.resolve_run(Some(&quote), &RunProps::default(), None)
            .italic
    );
    assert!(
        !doc.resolve_run(Some(&quote), &rstyle(&em), None).italic,
        "char style XORs"
    );
    assert!(doc.resolve_run(None, &rstyle(&em), None).italic);
}

#[test]
fn direct_formatting_is_absolute() {
    let mut doc = letter();
    let quote = doc.ensure_builtin_style("Quote");
    let em = doc.ensure_builtin_style("Emphasis");
    assert!(!doc.resolve_run(Some(&quote), &italic(false), None).italic);
    assert!(doc.resolve_run(Some(&quote), &italic(true), None).italic);
    let both = RunProps {
        italic: Some(true),
        ..rstyle(&em)
    };
    assert!(
        doc.resolve_run(Some(&quote), &both, None).italic,
        "direct true beats the toggle"
    );
    let off = RunProps {
        italic: Some(false),
        ..rstyle(&em)
    };
    assert!(
        !doc.resolve_run(None, &off, None).italic,
        "direct false beats the toggle"
    );
}

#[test]
fn false_in_a_character_style_leaves_the_value() {
    let mut doc = letter();
    let quote = doc.ensure_builtin_style("Quote");
    add_style(&mut doc, char_style("NotItalic", None, italic(false)));
    assert!(
        doc.resolve_run(Some(&quote), &rstyle("NotItalic"), None)
            .italic
    );
    assert!(!doc.resolve_run(None, &rstyle("NotItalic"), None).italic);
}

#[test]
fn every_character_style_layer_toggles() {
    let mut doc = letter();
    let quote = doc.ensure_builtin_style("Quote");
    let em = doc.ensure_builtin_style("Emphasis");
    add_style(&mut doc, char_style("MoreEm", Some(&em), italic(true)));
    // Normal: Emphasis flips on, MoreEm flips off. Quote (italic): off, then on again.
    assert!(!doc.resolve_run(None, &rstyle("MoreEm"), None).italic);
    assert!(
        doc.resolve_run(Some(&quote), &rstyle("MoreEm"), None)
            .italic
    );
}

#[test]
fn paragraph_style_layers_are_absolute() {
    let mut doc = letter();
    let quote = doc.ensure_builtin_style("Quote");
    add_style(
        &mut doc,
        para_style(
            "QuoteUpright",
            Some(&quote),
            ParaProps::default(),
            italic(false),
        ),
    );
    add_style(
        &mut doc,
        para_style(
            "QuoteAgain",
            Some(&quote),
            ParaProps::default(),
            italic(true),
        ),
    );
    assert!(
        !doc.resolve_run(Some("QuoteUpright"), &RunProps::default(), None)
            .italic
    );
    assert!(
        doc.resolve_run(Some("QuoteAgain"), &RunProps::default(), None)
            .italic,
        "not XORed"
    );
}

#[test]
fn bold_toggles_with_strong_and_book_title() {
    let mut doc = letter();
    let strong = doc.ensure_builtin_style("Strong");
    let book = doc.ensure_builtin_style("Book Title");
    let quote = doc.ensure_builtin_style("Quote");
    add_style(
        &mut doc,
        para_style("BoldPara", None, ParaProps::default(), bold(true)),
    );
    assert!(doc.resolve_run(None, &rstyle(&strong), None).bold);
    assert!(
        !doc.resolve_run(Some("BoldPara"), &rstyle(&strong), None)
            .bold
    );
    let r = doc.resolve_run(Some(&quote), &rstyle(&book), None);
    assert!(r.bold && !r.italic);
}

#[test]
fn doc_defaults_and_table_styles_are_absolute_layers() {
    let mut doc = letter();
    let strong = doc.ensure_builtin_style("Strong");
    let mut ts = Style::new("BoldTable", "Bold Table", StyleKind::Table);
    ts.run = bold(true);
    ts.based_on = Some("TableNormal".into());
    add_style(&mut doc, ts);
    assert!(
        doc.resolve_run(None, &RunProps::default(), Some("BoldTable"))
            .bold
    );
    assert!(
        !doc.resolve_run(None, &rstyle(&strong), Some("BoldTable"))
            .bold
    );
    Arc::make_mut(&mut doc.styles).default_run.bold = Some(true);
    assert!(doc.resolve_run(None, &RunProps::default(), None).bold);
    assert!(!doc.resolve_run(None, &rstyle(&strong), None).bold);
}

#[test]
fn other_toggles() {
    let mut doc = letter();
    add_style(
        &mut doc,
        para_style(
            "Loud",
            None,
            ParaProps::default(),
            RunProps {
                caps: Some(true),
                small_caps: Some(true),
                strike: Some(true),
                dstrike: Some(true),
                hidden: Some(true),
                ..RunProps::default()
            },
        ),
    );
    add_style(
        &mut doc,
        char_style(
            "Flip",
            None,
            RunProps {
                caps: Some(true),
                small_caps: Some(true),
                strike: Some(true),
                dstrike: Some(true),
                hidden: Some(true),
                ..RunProps::default()
            },
        ),
    );
    let on = doc.resolve_run(Some("Loud"), &RunProps::default(), None);
    assert!(on.caps && on.small_caps && on.strike && on.dstrike && on.hidden);
    let off = doc.resolve_run(Some("Loud"), &rstyle("Flip"), None);
    assert!(!off.caps && !off.small_caps && !off.strike && !off.dstrike && !off.hidden);
    let flipped = doc.resolve_run(None, &rstyle("Flip"), None);
    assert!(
        flipped.caps && flipped.small_caps && flipped.strike && flipped.dstrike && flipped.hidden
    );
}

#[test]
fn rstyle_naming_a_paragraph_style_uses_its_link() {
    let doc = letter();
    let r = doc.resolve_run(None, &rstyle("Heading1"), None);
    assert_eq!(r.char_style.as_deref(), Some("Heading1Char"));
    assert_eq!((r.size, r.color), (40, Some(0x0F4761)));
    let r = doc.resolve_run(None, &rstyle("ListParagraph"), None);
    assert_eq!(r.char_style, None, "no linked character style: ignored");
    let r = doc.resolve_run(None, &rstyle("Missing"), None);
    assert_eq!(r.char_style, None);
    let r = doc.resolve_run(None, &rstyle("TableGrid"), None);
    assert_eq!(r.char_style, None);
}

// --- fonts and other run properties -----------------------------------------------------------

#[test]
fn explicit_font_name_clears_inherited_theme_slot() {
    let doc = letter();
    let run = RunProps {
        fonts: Some(FontSpec {
            ascii: Some("Arial".into()),
            ..FontSpec::default()
        }),
        ..RunProps::default()
    };
    let r = doc.resolve_run(None, &run, None);
    assert_eq!(r.font_ascii, "Arial");
    assert_eq!(r.font_h_ansi, "Aptos", "other slots keep the theme font");
    let all = RunProps {
        fonts: Some(FontSpec::family("Courier New")),
        ..RunProps::default()
    };
    let r = doc.resolve_run(Some("Heading1"), &all, None);
    assert_eq!(
        [
            r.font_ascii.as_str(),
            r.font_h_ansi.as_str(),
            r.font_east_asia.as_str(),
            r.font_cs.as_str()
        ],
        ["Courier New"; 4]
    );
}

#[test]
fn theme_attribute_beats_name_in_one_element() {
    let doc = letter();
    let run = RunProps {
        fonts: Some(FontSpec {
            ascii: Some("Arial".into()),
            ascii_theme: Some(ThemeFont::MajorAscii),
            ..FontSpec::default()
        }),
        ..RunProps::default()
    };
    assert_eq!(
        doc.resolve_run(None, &run, None).font_ascii,
        "Aptos Display"
    );
}

#[test]
fn theme_fonts_follow_the_theme() {
    let mut doc = letter();
    {
        let t = Arc::make_mut(&mut doc.theme);
        t.minor_latin = "Calibri".into();
        t.major_latin = "Calibri Light".into();
        t.minor_east_asia = "MS Mincho".into();
    }
    let r = doc.resolve_run(None, &RunProps::default(), None);
    // docDefaults put eastAsia on minorHAnsi, as Word 365 does.
    assert_eq!(
        (r.font_ascii.as_str(), r.font_east_asia.as_str()),
        ("Calibri", "Calibri")
    );
    let ea = RunProps {
        fonts: Some(FontSpec {
            east_asia_theme: Some(ThemeFont::MinorEastAsia),
            ..FontSpec::default()
        }),
        ..RunProps::default()
    };
    assert_eq!(doc.resolve_run(None, &ea, None).font_east_asia, "MS Mincho");
    assert_eq!(
        doc.resolve_run(Some("Heading1"), &RunProps::default(), None)
            .font_ascii,
        "Calibri Light"
    );
    // Empty East Asian / complex-script theme slots fall back to the Latin font.
    assert_eq!(doc.theme_font(ThemeFont::MajorEastAsia), "Calibri Light");
    assert_eq!(doc.theme_font(ThemeFont::MinorBidi), "Calibri");
}

#[test]
fn font_for_picks_the_slot() {
    let doc = letter();
    let run = RunProps {
        fonts: Some(FontSpec {
            ascii: Some("A".into()),
            h_ansi: Some("H".into()),
            east_asia: Some("E".into()),
            cs: Some("C".into()),
            ..FontSpec::default()
        }),
        ..RunProps::default()
    };
    let r = doc.resolve_run(None, &run, None);
    assert_eq!(r.font_for('a'), "A");
    assert_eq!(r.font_for('é'), "H");
    assert_eq!(r.font_for('中'), "E");
    assert_eq!(r.font_for('あ'), "E");
    assert_eq!(r.font_for('א'), "C");
    assert_eq!(r.font_for('ب'), "C");
    let rtl = doc.resolve_run(
        None,
        &RunProps {
            rtl: Some(true),
            ..run
        },
        None,
    );
    assert_eq!(rtl.font_for('1'), "C");
}

#[test]
fn defaults_without_doc_defaults() {
    let mut doc = letter();
    {
        let s = Arc::make_mut(&mut doc.styles);
        s.default_run = RunProps::default();
        s.default_para = ParaProps::default();
    }
    let r = doc.resolve_run(None, &RunProps::default(), None);
    assert_eq!(
        (r.font_ascii.as_str(), r.size, r.kern),
        ("Times New Roman", 20, None)
    );
    assert_eq!(r.ligatures, (false, false, false, false));
    let p = doc.resolve_para(&ParaProps::default(), None);
    assert_eq!(
        (p.space_after, p.line, p.line_rule),
        (0, 240, LineRule::Auto)
    );
}

#[test]
fn scalar_run_properties() {
    let doc = letter();
    let run = RunProps {
        size: Some(31),
        char_spacing: Some(-4),
        scale: Some(150),
        kern: Some(0),
        position: Some(-6),
        highlight: Some(Highlight::Yellow),
        vert_align: Some(VertAlign::Subscript),
        rtl: Some(true),
        no_proof: Some(true),
        lang: Some("fr-FR".into()),
        ligatures: Some(Ligatures::All),
        contextual_alternates: Some(true),
        underline: Some(Underline {
            style: UnderlineStyle::Double,
            color: Some(ColorRef::rgb(0xFF0000)),
        }),
        shading: Some(Shading::fill(0x00FF00)),
        ..RunProps::default()
    };
    let r = doc.resolve_run(None, &run, None);
    assert_eq!(
        (r.size, r.char_spacing, r.scale, r.kern, r.position),
        (31, -4, 150, None, -6)
    );
    assert_eq!(r.highlight, Some(Highlight::Yellow));
    assert_eq!(r.vert_align, VertAlign::Subscript);
    assert!(r.rtl && r.no_proof && r.contextual_alternates);
    assert_eq!(r.lang.as_deref(), Some("fr-FR"));
    assert_eq!(r.ligatures, (true, true, true, true));
    assert_eq!(
        (r.underline, r.underline_color),
        (UnderlineStyle::Double, Some(0xFF0000))
    );
    assert_eq!(r.shading_fill, Some(0x00FF00));
    let none = doc.resolve_run(
        None,
        &RunProps {
            highlight: Some(Highlight::None),
            ..RunProps::default()
        },
        None,
    );
    assert_eq!(none.highlight, None);
    let zero = doc.resolve_run(
        None,
        &RunProps {
            size: Some(0),
            scale: Some(0),
            ..RunProps::default()
        },
        None,
    );
    assert_eq!(
        (zero.size, zero.scale),
        (24, 100),
        "invalid zero values fall back"
    );
}

#[test]
fn mark_and_list_label_formatting() {
    let mut doc = letter();
    let num_id = template::add_bullet_list(Arc::make_mut(&mut doc.numbering));
    let mut p = Paragraph::new(ParaProps {
        numbering: Some(NumRef { num_id, ilvl: 0 }),
        ..pstyle("ListParagraph")
    });
    p.mark = Arc::new(RunProps {
        bold: Some(true),
        size: Some(28),
        ..RunProps::default()
    });
    let mark = doc.resolve_mark(&p, None);
    assert!(mark.bold);
    assert_eq!(mark.size, 28);
    let label = ListCounters::new()
        .next_label(&doc.numbering, num_id, 0)
        .unwrap();
    let r = doc.resolve_list_label(&p, &label, None);
    assert_eq!(
        (r.font_ascii.as_str(), r.font_h_ansi.as_str()),
        ("Symbol", "Symbol")
    );
    assert_eq!(
        r.font_east_asia, "Aptos",
        "slots the level does not set come from the mark"
    );
    assert!(r.bold);
    assert_eq!(r.size, 28);
}

#[test]
fn overlay_run_merges_font_slots() {
    let base = RunProps {
        fonts: Some(FontSpec {
            ascii: Some("A".into()),
            cs: Some("C".into()),
            ..FontSpec::default()
        }),
        bold: Some(true),
        ..RunProps::default()
    };
    let top = RunProps {
        fonts: Some(FontSpec {
            ascii_theme: Some(ThemeFont::MinorAscii),
            ..FontSpec::default()
        }),
        bold: Some(false),
        italic: Some(true),
        ..RunProps::default()
    };
    let m = overlay_run(&base, &top);
    let f = m.fonts.unwrap();
    assert_eq!(
        (f.ascii, f.ascii_theme, f.cs),
        (None, Some(ThemeFont::MinorAscii), Some("C".into()))
    );
    assert_eq!((m.bold, m.italic), (Some(false), Some(true)));
}

// --- colours ----------------------------------------------------------------------------------

/// Every tint/shade vector published in research/word-features.md §3.3 and
/// research/docx-format.md §5.3: (base, tint, shade, expected).
const VECTORS: &[(Rgb, Option<u8>, Option<u8>, Rgb)] = &[
    (0x156082, None, Some(0xBF), 0x0F4761),
    (0x000000, Some(0xA6), None, 0x595959),
    (0x000000, Some(0xD8), None, 0x272727),
    (0x000000, Some(0xBF), None, 0x404040),
    (0x000000, Some(0xA5), None, 0x5A5A5A),
    (0x4472C4, None, Some(0xBF), 0x2F5496),
    (0x4472C4, Some(0x99), None, 0x8EAADB),
    (0x4472C4, Some(0x66), None, 0xB4C6E7),
    (0x4472C4, Some(0x33), None, 0xD9E2F3),
    // Word writes 2E74B5 here; the published algorithm gives 2E75B5 (one LSB off).
    (0x5B9BD5, None, Some(0xBF), 0x2E75B5),
    // Font Colour picker grid, Background 1 column.
    (0xFFFFFF, None, Some(0xF2), 0xF2F2F2),
    (0xFFFFFF, None, Some(0xD9), 0xD9D9D9),
    (0xFFFFFF, None, Some(0xBF), 0xBFBFBF),
    (0xFFFFFF, None, Some(0xA6), 0xA6A6A6),
    (0xFFFFFF, None, Some(0x80), 0x808080),
    // Text 1.
    (0x000000, Some(0x80), None, 0x7F7F7F),
    (0x000000, Some(0xD9), None, 0x262626),
    (0x000000, Some(0xF2), None, 0x0D0D0D),
    // Background 2.
    (0xE8E8E8, None, Some(0xE6), 0xD1D1D1),
    (0xE8E8E8, None, Some(0xBF), 0xADADAD),
    (0xE8E8E8, None, Some(0x80), 0x747474),
    (0xE8E8E8, None, Some(0x40), 0x3A3A3A),
    (0xE8E8E8, None, Some(0x1A), 0x171717),
    // Text 2.
    (0x0E2841, Some(0x1A), None, 0xDAE9F7),
    (0x0E2841, Some(0x40), None, 0xA5C9EB),
    (0x0E2841, Some(0x80), None, 0x4C94D8),
    (0x0E2841, Some(0xBF), None, 0x215E9A),
    (0x0E2841, Some(0xE6), None, 0x153D63),
    // Accent 1.
    (0x156082, Some(0x33), None, 0xC1E4F5),
    (0x156082, Some(0x66), None, 0x83CAEB),
    (0x156082, Some(0x99), None, 0x45B0E1),
    (0x156082, None, Some(0x80), 0x0A3041),
    // Accents 2-6: Lighter 80/60/40 %, Darker 25/50 %.
    (0xE97132, Some(0x33), None, 0xFAE2D6),
    (0xE97132, Some(0x66), None, 0xF6C6AD),
    (0xE97132, Some(0x99), None, 0xF1A984),
    (0xE97132, None, Some(0xBF), 0xBF4F14),
    (0xE97132, None, Some(0x80), 0x80350D),
    (0x196B24, Some(0x33), None, 0xC1F0C8),
    (0x196B24, Some(0x66), None, 0x84E291),
    (0x196B24, Some(0x99), None, 0x47D45A),
    (0x196B24, None, Some(0xBF), 0x12501A),
    (0x196B24, None, Some(0x80), 0x0C3512),
    (0x0F9ED5, Some(0x33), None, 0xCAEDFB),
    (0x0F9ED5, Some(0x66), None, 0x95DCF7),
    (0x0F9ED5, Some(0x99), None, 0x60CBF3),
    (0x0F9ED5, None, Some(0xBF), 0x0B769F),
    (0x0F9ED5, None, Some(0x80), 0x074F6A),
    (0xA02B93, Some(0x33), None, 0xF1CEEE),
    (0xA02B93, Some(0x66), None, 0xE49EDD),
    (0xA02B93, Some(0x99), None, 0xD76DCC),
    (0xA02B93, None, Some(0xBF), 0x77206E),
    (0xA02B93, None, Some(0x80), 0x501549),
    (0x4EA72E, Some(0x33), None, 0xD9F2D0),
    (0x4EA72E, Some(0x66), None, 0xB3E5A1),
    (0x4EA72E, Some(0x99), None, 0x8ED873),
    (0x4EA72E, None, Some(0xBF), 0x3A7D22),
    (0x4EA72E, None, Some(0x80), 0x275317),
];

#[test]
fn tint_and_shade_vectors() {
    for &(base, tint, shade, expected) in VECTORS {
        let got = apply_tint_shade(base, tint, shade);
        assert_eq!(
            got, expected,
            "{base:06X} tint {tint:02X?} shade {shade:02X?}: got {got:06X}, want {expected:06X}"
        );
    }
}

#[test]
fn tint_and_shade_combinations() {
    // Word for the web writes themeTint="FF" next to themeShade="BF" on Heading 1.
    assert_eq!(apply_tint_shade(0x156082, Some(0xFF), Some(0xBF)), 0x0F4761);
    // A real tint wins over a shade.
    assert_eq!(apply_tint_shade(0x156082, Some(0x33), Some(0xBF)), 0xC1E4F5);
    assert_eq!(apply_tint_shade(0x156082, Some(0xFF), None), 0x156082);
    assert_eq!(apply_tint_shade(0x156082, None, Some(0xFF)), 0x156082);
    assert_eq!(apply_tint_shade(0x156082, None, Some(0x00)), 0x000000);
    assert_eq!(apply_tint_shade(0x156082, Some(0x00), None), 0xFFFFFF);
}

#[test]
fn theme_colours_and_scheme_mapping() {
    let doc = letter();
    let theme = |color, tint, shade| ColorRef {
        val: ColorVal::Auto,
        theme: Some(ThemeColorRef { color, tint, shade }),
    };
    let rgb = |c| doc.color_rgb(&theme(c, None, None));
    assert_eq!(rgb(ThemeColor::Text1), Some(0x000000));
    assert_eq!(rgb(ThemeColor::Dark1), Some(0x000000));
    assert_eq!(rgb(ThemeColor::Background1), Some(0xFFFFFF));
    assert_eq!(rgb(ThemeColor::Light1), Some(0xFFFFFF));
    assert_eq!(rgb(ThemeColor::Text2), Some(0x0E2841));
    assert_eq!(rgb(ThemeColor::Dark2), Some(0x0E2841));
    assert_eq!(rgb(ThemeColor::Background2), Some(0xE8E8E8));
    assert_eq!(rgb(ThemeColor::Light2), Some(0xE8E8E8));
    let accents = [
        (ThemeColor::Accent1, 0x156082),
        (ThemeColor::Accent2, 0xE97132),
        (ThemeColor::Accent3, 0x196B24),
        (ThemeColor::Accent4, 0x0F9ED5),
        (ThemeColor::Accent5, 0xA02B93),
        (ThemeColor::Accent6, 0x4EA72E),
        (ThemeColor::Hyperlink, 0x467886),
        (ThemeColor::FollowedHyperlink, 0x96607D),
    ];
    for (c, v) in accents {
        assert_eq!(rgb(c), Some(v), "{c:?}");
        assert_eq!(doc.theme.color(c), v);
    }
    assert_eq!(
        doc.color_rgb(&theme(ThemeColor::Text1, Some(0xA6), None)),
        Some(0x595959)
    );
    assert_eq!(
        doc.color_rgb(&theme(ThemeColor::Background1, None, Some(0xF2))),
        Some(0xF2F2F2)
    );
    assert_eq!(doc.color_rgb(&ColorRef::AUTO), None);
    assert_eq!(doc.color_rgb(&ColorRef::rgb(0x123456)), Some(0x123456));
}

#[test]
fn theme_wins_over_cached_value() {
    let mut doc = letter();
    // An older (2013-2022) theme: Heading 1's accent1 shade BF becomes 2F5496 even though
    // the cached value still says 0F4761.
    Arc::make_mut(&mut doc.theme).colors[4] = 0x4472C4;
    let r = doc.resolve_run(Some("Heading1"), &RunProps::default(), None);
    assert_eq!(r.color, Some(0x2F5496));
}

// --- paragraphs ---------------------------------------------------------------------------------

fn tab(pos: Twips, kind: TabKind) -> TabStop {
    TabStop {
        pos,
        kind,
        leader: TabLeader::None,
    }
}

#[test]
fn tabs_merge_by_position() {
    let mut doc = letter();
    add_style(
        &mut doc,
        para_style(
            "Tabbed",
            Some("Normal"),
            ParaProps {
                tabs: Some(vec![tab(2880, TabKind::Center), tab(1440, TabKind::Left)]),
                ..ParaProps::default()
            },
            RunProps::default(),
        ),
    );
    let direct = ParaProps {
        tabs: Some(vec![
            tab(1440, TabKind::Clear),
            tab(5000, TabKind::Right),
            tab(2880, TabKind::Decimal),
            tab(7000, TabKind::Clear),
        ]),
        ..pstyle("Tabbed")
    };
    let p = doc.resolve_para(&direct, None);
    assert_eq!(
        p.tabs,
        vec![tab(2880, TabKind::Decimal), tab(5000, TabKind::Right)]
    );
    let p = doc.resolve_para(&pstyle("Tabbed"), None);
    assert_eq!(
        p.tabs,
        vec![tab(1440, TabKind::Left), tab(2880, TabKind::Center)],
        "sorted"
    );
}

#[test]
fn first_line_and_hanging_replace_each_other() {
    let mut doc = letter();
    add_style(
        &mut doc,
        para_style(
            "FirstLine",
            None,
            ParaProps {
                ind_first_line: Some(360),
                ..ParaProps::default()
            },
            RunProps::default(),
        ),
    );
    add_style(
        &mut doc,
        para_style(
            "Hanging",
            None,
            ParaProps {
                ind_hanging: Some(360),
                ind_left: Some(720),
                ..ParaProps::default()
            },
            RunProps::default(),
        ),
    );
    assert_eq!(doc.resolve_para(&pstyle("FirstLine"), None).ind_first, 360);
    let direct = ParaProps {
        ind_hanging: Some(200),
        ..pstyle("FirstLine")
    };
    assert_eq!(doc.resolve_para(&direct, None).ind_first, -200);
    let direct = ParaProps {
        ind_first_line: Some(0),
        ..pstyle("Hanging")
    };
    let p = doc.resolve_para(&direct, None);
    assert_eq!((p.ind_left, p.ind_first), (720, 0));
    let both = ParaProps {
        ind_first_line: Some(100),
        ind_hanging: Some(300),
        ..ParaProps::default()
    };
    assert_eq!(
        doc.resolve_para(&both, None).ind_first,
        -300,
        "hanging wins within a layer"
    );
}

#[test]
fn list_level_indent_beats_paragraph_style_indent() {
    let mut doc = letter();
    let num_id = add_numbered_list(Arc::make_mut(&mut doc.numbering));
    let item = |ilvl| ParaProps {
        numbering: Some(NumRef { num_id, ilvl }),
        ..pstyle("ListParagraph")
    };
    let p = doc.resolve_para(&item(0), None);
    assert_eq!((p.ind_left, p.ind_first), (720, -360));
    assert_eq!(p.numbering, Some(NumRef { num_id, ilvl: 0 }));
    assert!(p.contextual_spacing);
    let p = doc.resolve_para(&item(1), None);
    assert_eq!((p.ind_left, p.ind_first), (1440, -360));
    let p = doc.resolve_para(&item(2), None);
    assert_eq!((p.ind_left, p.ind_first), (2160, -180));
    let direct = ParaProps {
        ind_left: Some(100),
        ..item(0)
    };
    let p = doc.resolve_para(&direct, None);
    assert_eq!(
        (p.ind_left, p.ind_first),
        (100, -360),
        "direct beats the level"
    );
}

#[test]
fn numbering_from_style_and_num_id_zero() {
    let mut doc = letter();
    let num_id = add_numbered_list(Arc::make_mut(&mut doc.numbering));
    add_style(
        &mut doc,
        para_style(
            "NumberedStyle",
            Some("Normal"),
            ParaProps {
                numbering: Some(NumRef { num_id, ilvl: 1 }),
                ..ParaProps::default()
            },
            RunProps::default(),
        ),
    );
    let p = doc.resolve_para(&pstyle("NumberedStyle"), None);
    assert_eq!(p.numbering, Some(NumRef { num_id, ilvl: 1 }));
    assert_eq!(p.ind_left, 1440);
    let cancelled = ParaProps {
        numbering: Some(NumRef { num_id: 0, ilvl: 0 }),
        ..pstyle("NumberedStyle")
    };
    let p = doc.resolve_para(&cancelled, None);
    assert_eq!((p.numbering, p.ind_left), (None, 0));
    let dangling = ParaProps {
        numbering: Some(NumRef {
            num_id: 99,
            ilvl: 0,
        }),
        ..ParaProps::default()
    };
    assert_eq!(doc.resolve_para(&dangling, None).numbering, None);
}

#[test]
fn widow_control_outline_and_flags() {
    let doc = letter();
    assert!(doc.resolve_para(&ParaProps::default(), None).widow_control);
    let p = ParaProps {
        widow_control: Some(false),
        page_break_before: Some(true),
        keep_next: Some(true),
        bidi: Some(true),
        suppress_auto_hyphens: Some(true),
        space_before_auto: Some(true),
        space_after_auto: Some(true),
        jc: Some(Justify::Both),
        outline_lvl: Some(9),
        line: Some(300),
        line_rule: Some(LineRule::Exact),
        ind_right: Some(-50),
        shading: Some(Shading::fill(0xFFFF00)),
        borders: Some(ParaBorders {
            bottom: Some(Border::single(6)),
            ..ParaBorders::default()
        }),
        ..pstyle("Heading1")
    };
    let r = doc.resolve_para(&p, None);
    assert!(
        !r.widow_control
            && r.page_break_before
            && r.keep_next
            && r.keep_lines
            && r.bidi
            && r.suppress_auto_hyphens
    );
    assert!(r.space_before_auto && r.space_after_auto);
    assert_eq!(
        (r.jc, r.outline_lvl, r.line, r.line_rule, r.ind_right),
        (Justify::Both, None, 300, LineRule::Exact, -50)
    );
    assert_eq!(r.shading_fill, Some(0xFFFF00));
    assert_eq!(r.borders.bottom.map(|b| b.size), Some(6));
}

#[test]
fn borders_merge_edge_by_edge() {
    let mut doc = letter();
    add_style(
        &mut doc,
        para_style(
            "Boxed",
            None,
            ParaProps {
                borders: Some(ParaBorders {
                    top: Some(Border::single(4)),
                    ..ParaBorders::default()
                }),
                ..ParaProps::default()
            },
            RunProps::default(),
        ),
    );
    let direct = ParaProps {
        borders: Some(ParaBorders {
            bottom: Some(Border::single(8)),
            ..ParaBorders::default()
        }),
        ..pstyle("Boxed")
    };
    let r = doc.resolve_para(&direct, None);
    assert_eq!(r.borders.top.map(|b| b.size), Some(4));
    assert_eq!(r.borders.bottom.map(|b| b.size), Some(8));
}

#[test]
fn unknown_or_wrong_kind_pstyle_falls_back_to_normal() {
    let doc = letter();
    assert_eq!(doc.resolve_para(&pstyle("Nope"), None).style, "Normal");
    assert_eq!(doc.resolve_para(&pstyle("Hyperlink"), None).style, "Normal");
    let r = doc.resolve_run(Some("Nope"), &RunProps::default(), None);
    assert_eq!(r.size, 24);
}

#[test]
fn style_cycles_do_not_hang() {
    let mut doc = letter();
    add_style(
        &mut doc,
        para_style(
            "A",
            Some("B"),
            ParaProps {
                space_before: Some(1),
                ..ParaProps::default()
            },
            RunProps::default(),
        ),
    );
    add_style(
        &mut doc,
        para_style(
            "B",
            Some("A"),
            ParaProps {
                space_after: Some(2),
                ..ParaProps::default()
            },
            RunProps::default(),
        ),
    );
    let p = doc.resolve_para(&pstyle("A"), None);
    assert_eq!((p.space_before, p.space_after), (1, 2));
    add_style(&mut doc, char_style("X", Some("Y"), italic(true)));
    add_style(&mut doc, char_style("Y", Some("X"), italic(true)));
    assert!(
        !doc.resolve_run(None, &rstyle("X"), None).italic,
        "two toggles in the cycle, each once"
    );
}

#[test]
fn empty_style_sheet_still_resolves() {
    let mut doc = letter();
    *Arc::make_mut(&mut doc.styles) = StyleSheet::default();
    let p = doc.resolve_para(&ParaProps::default(), None);
    assert_eq!(p.style, "Normal");
    let p = doc.resolve_para(&pstyle("Heading1"), None);
    assert_eq!(p.style, "Heading1");
    let r = doc.resolve_run(None, &RunProps::default(), Some("TableGrid"));
    assert_eq!(r.font_ascii, "Times New Roman");
}
