//! What the ribbon and status bar show, computed from the editor and the layout.

use aw_edit::{Editor, ListKind, SelectionFormat};
use aw_layout::LayoutDoc;
use aw_model::{
    Block, Document, HdrFtrKind, InlineObject, LineRule, Paragraph, StoryId, StyleKind, Table,
    UnderlineStyle, twips_to_pt,
};

use crate::command::{ColumnPreset, LineSpacingRule, MarginPreset, Orientation, PaperSize};
use crate::host::{
    ContextFlags, FormatPainterState, HeaderFooterState, PageState, ParagraphState, PictureState,
    PreviewFace, RibbonState, StyleInfo, StylePreview, TableState, default_style_gallery,
};

/// Extra state the editor does not keep.
#[derive(Clone, Debug, Default)]
pub struct Extras {
    pub painter_sticky: bool,
    pub read_only: bool,
    pub show_document_text: bool,
    pub show_gridlines: bool,
    pub track_changes: bool,
    pub markup_view: crate::command::MarkupView,
}

/// "Aptos (Body)" / "Aptos Display (Headings)" for theme fonts, else the family.
pub fn font_label(doc: &Document, family: &str) -> String {
    if !doc.theme.minor_latin.is_empty() && family == doc.theme.minor_latin {
        format!("{family} (Body)")
    } else if !doc.theme.major_latin.is_empty() && family == doc.theme.major_latin {
        format!("{family} (Headings)")
    } else {
        family.to_owned()
    }
}

/// The ribbon's line-spacing value for a `(w:line, lineRule)` pair.
pub fn line_spacing_rule(line: i32, rule: LineRule) -> LineSpacingRule {
    match rule {
        LineRule::Auto => match line {
            240 => LineSpacingRule::Single,
            360 => LineSpacingRule::OnePointFive,
            480 => LineSpacingRule::Double,
            l => LineSpacingRule::Multiple(l.max(1) as f32 / 240.0),
        },
        LineRule::Exact => LineSpacingRule::Exactly(line as f32 / 20.0),
        LineRule::AtLeast => LineSpacingRule::AtLeast(line as f32 / 20.0),
    }
}

/// The table style of the table containing `path`, if any.
pub fn table_style_at(
    doc: &Document,
    story: StoryId,
    path: &aw_model::BlockPath,
) -> Option<String> {
    let tp = path.table_path()?;
    doc.story(story)?
        .block(&tp)?
        .as_table()?
        .props
        .style
        .clone()
}

/// The table containing the caret.
pub fn table_at<'a>(
    doc: &'a Document,
    story: StoryId,
    path: &aw_model::BlockPath,
) -> Option<&'a Table> {
    doc.story(story)?.block(&path.table_path()?)?.as_table()
}

/// The `w:tblLook` flag `name` ("w:firstRow"...), honouring the hex `w:val` form.
pub fn look_flag(t: &Table, name: &str) -> Option<bool> {
    let look = t.props.look.as_ref()?;
    if let Some((_, v)) = look.iter().find(|(k, _)| k == name) {
        return Some(v == "1" || v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("on"));
    }
    let bits = look
        .iter()
        .find(|(k, _)| k == "w:val")
        .and_then(|(_, v)| u32::from_str_radix(v, 16).ok())?;
    let mask = look_mask(name)?;
    Some(bits & mask != 0)
}

/// Bit of a tblLook attribute in the legacy hex `w:val`.
pub fn look_mask(name: &str) -> Option<u32> {
    Some(match name {
        "w:firstRow" => 0x0020,
        "w:lastRow" => 0x0040,
        "w:firstColumn" => 0x0080,
        "w:lastColumn" => 0x0100,
        "w:noHBand" => 0x0200,
        "w:noVBand" => 0x0400,
        _ => return None,
    })
}

/// The Styles gallery for a document: Word's quick styles in gallery order (with this
/// document's definitions when it has them), then its own quick styles.
pub fn style_gallery(doc: &Document) -> Vec<StyleInfo> {
    let mut out: Vec<StyleInfo> = Vec::new();
    for def in default_style_gallery() {
        match doc.styles.by_name(&def.name) {
            Some(s) if !s.hidden => out.push(StyleInfo {
                id: s.id.clone(),
                name: s.display_name(),
                preview: style_preview(doc, &s.id, s.kind).unwrap_or(def.preview),
            }),
            Some(_) => {}
            None => out.push(def),
        }
    }
    let mut custom: Vec<&aw_model::Style> = doc
        .styles
        .styles
        .iter()
        .filter(|s| {
            s.q_format
                && !s.hidden
                && !s.semi_hidden
                && matches!(s.kind, StyleKind::Paragraph | StyleKind::Character)
                && !out.iter().any(|o| o.id == s.id)
                // A linked character style ("Heading 1 Char") is shown through its
                // paragraph style.
                && !(s.kind == StyleKind::Character && s.link.is_some())
        })
        .collect();
    custom.sort_by_key(|s| (s.ui_priority.unwrap_or(99), s.display_name()));
    for s in custom {
        if let Some(preview) = style_preview(doc, &s.id, s.kind) {
            out.push(StyleInfo {
                id: s.id.clone(),
                name: s.display_name(),
                preview,
            });
        }
    }
    out
}

fn style_preview(doc: &Document, id: &str, kind: StyleKind) -> Option<StylePreview> {
    let r = match kind {
        StyleKind::Paragraph => doc.resolve_run(Some(id), &aw_model::RunProps::default(), None),
        StyleKind::Character => doc.resolve_run(
            None,
            &aw_model::RunProps {
                style: Some(id.to_owned()),
                ..aw_model::RunProps::default()
            },
            None,
        ),
        _ => return None,
    };
    let face = if !doc.theme.major_latin.is_empty() && r.font_ascii == doc.theme.major_latin {
        PreviewFace::Headings
    } else {
        PreviewFace::Body
    };
    let size = r.size_pt();
    Some(StylePreview {
        face,
        size_pt: if size.is_finite() && size > 0.0 {
            size
        } else {
            11.0
        },
        color: r.color.unwrap_or(0x000000),
        bold: r.bold,
        italic: r.italic,
        small_caps: r.small_caps,
        all_caps: r.caps,
        underline: r.underline != UnderlineStyle::None,
        letter_spacing: r.char_spacing as f32 / 20.0,
    })
}

/// Paragraph values of the caret paragraph, or of the first selected paragraph (Layout
/// tab, Paragraph dialog, ruler). A selection that ends at the start of the next
/// paragraph (a triple-click, Shift+Down) is about the paragraph it starts in, as in
/// Word.
pub fn paragraph_state(doc: &Document, ed: &Editor) -> ParagraphState {
    let (start, _) = doc.ordered(&ed.sel);
    let pos = &start;
    let Some(p) = doc.paragraph(pos.story, &pos.path) else {
        return ParagraphState::default();
    };
    let ts = table_style_at(doc, pos.story, &pos.path);
    let r = doc.resolve_para(&p.props, ts.as_deref());
    ParagraphState {
        indent_left: twips_to_pt(r.ind_left),
        indent_right: twips_to_pt(r.ind_right),
        first_line: twips_to_pt(r.ind_first),
        space_before: twips_to_pt(r.space_before),
        space_after: twips_to_pt(r.space_after),
        line_spacing: line_spacing_rule(r.line, r.line_rule),
        contextual_spacing: r.contextual_spacing,
        widow_control: r.widow_control,
        keep_with_next: r.keep_next,
        keep_lines_together: r.keep_lines,
        page_break_before: r.page_break_before,
        outline_level: r.outline_lvl.unwrap_or(9).min(9),
    }
}

/// The underline style at the selection start (the ribbon shows its style).
fn underline_style(doc: &Document, ed: &Editor, fmt: &SelectionFormat) -> Option<UnderlineStyle> {
    match fmt.underline {
        Some(true) => {}
        _ => return None,
    }
    if fmt.double_underline == Some(true) {
        return Some(UnderlineStyle::Double);
    }
    let (start, _) = doc.ordered(&ed.sel);
    let p = doc.paragraph(start.story, &start.path)?;
    let ts = table_style_at(doc, start.story, &start.path);
    let props = if p.spans.is_empty() {
        p.mark.clone()
    } else {
        p.spans[p.span_index_at(start.offset).unwrap_or(0)]
            .props
            .clone()
    };
    let r = doc.resolve_run(p.props.style.as_deref(), &props, ts.as_deref());
    Some(match r.underline {
        UnderlineStyle::None => UnderlineStyle::Single,
        u => u,
    })
}

/// The picture selected, if the selection is exactly one picture.
pub fn selected_picture(doc: &Document, ed: &Editor) -> Option<(aw_model::DocPos, PictureState)> {
    let (s, e) = doc.ordered(&ed.sel);
    if s.path != e.path || e.offset != s.offset + aw_model::CH_OBJECT.len_utf8() as u32 {
        return None;
    }
    let p = doc.paragraph(s.story, &s.path)?;
    let obj = p.objects.get(p.object_index_at(s.offset)?)?;
    let state = match obj {
        InlineObject::Image(img) => PictureState {
            width: aw_model::emu_to_pt(img.cx),
            height: aw_model::emu_to_pt(img.cy),
            alt_text: img.descr.clone().unwrap_or_default(),
        },
        InlineObject::Opaque {
            fallback_image: Some((_, cx, cy)),
            ..
        } => PictureState {
            width: aw_model::emu_to_pt(*cx),
            height: aw_model::emu_to_pt(*cy),
            alt_text: String::new(),
        },
        _ => return None,
    };
    Some((s, state))
}

/// Page Setup gallery state from the caret's section.
pub fn page_state(ed: &Editor) -> PageState {
    let s = ed.current_section();
    let (w, h) = (s.page_width, s.page_height);
    let (pw, ph) = (w.min(h), w.max(h));
    let paper = PaperSize::ALL.into_iter().find(|p| {
        let (tw, th) = p.twips();
        (tw - pw).abs() <= 20 && (th - ph).abs() <= 20
    });
    let m = (
        twips_to_pt(s.margin_top),
        twips_to_pt(s.margin_bottom),
        twips_to_pt(s.margin_left),
        twips_to_pt(s.margin_right),
    );
    let mirrored = ed.doc.settings.mirror_margins;
    let margins = MarginPreset::ALL.into_iter().find(|preset| {
        preset.mirrored() == mirrored
            && [false, true].into_iter().any(|metric| {
                let p = preset.points(metric);
                (p.0 - m.0).abs() < 1.0
                    && (p.1 - m.1).abs() < 1.0
                    && (p.2 - m.2).abs() < 1.0
                    && (p.3 - m.3).abs() < 1.0
            })
    });
    let cols = &s.columns;
    let columns = match (cols.count, cols.equal_width) {
        (0 | 1, _) => Some(ColumnPreset::One),
        (2, true) => Some(ColumnPreset::Two),
        (3, true) => Some(ColumnPreset::Three),
        (2, false) => match cols.cols.as_slice() {
            [(a, _), (b, _)] if a < b => Some(ColumnPreset::Left),
            [(a, _), (b, _)] if a > b => Some(ColumnPreset::Right),
            _ => Some(ColumnPreset::Two),
        },
        _ => None,
    };
    PageState {
        orientation: if s.landscape || w > h {
            Orientation::Landscape
        } else {
            Orientation::Portrait
        },
        paper,
        margins,
        columns,
        size: (twips_to_pt(w), twips_to_pt(h)),
    }
}

/// Header & Footer tab values for the caret's section.
pub fn header_footer_state(ed: &Editor, extras: &Extras) -> HeaderFooterState {
    let s = ed.current_section();
    let sections = ed.doc.sections();
    let first_section = sections.first().is_none_or(|(_, first)| **first == s);
    let hf_story = match ed.sel.focus.story {
        StoryId::HeaderFooter(id) => Some(id),
        _ => None,
    };
    let footer = hf_story
        .and_then(|id| ed.doc.header_footer(id))
        .is_some_and(|hf| hf.kind == aw_model::HfType::Footer);
    let own = if footer {
        !s.footers.is_empty()
    } else {
        !s.headers.is_empty()
    };
    HeaderFooterState {
        different_first_page: s.title_page,
        different_odd_even: ed.doc.settings.even_and_odd_headers,
        show_document_text: extras.show_document_text,
        link_to_previous: !first_section && !own,
        header_distance: twips_to_pt(s.margin_header),
        footer_distance: twips_to_pt(s.margin_footer),
    }
}

/// Table Design / Layout values for the table at the caret.
pub fn table_state(doc: &Document, ed: &Editor, show_gridlines: bool) -> TableState {
    let pos = &ed.sel.focus;
    let Some(t) = table_at(doc, pos.story, &pos.path) else {
        return TableState {
            show_gridlines,
            ..TableState::default()
        };
    };
    let flag = |name: &str, default: bool| look_flag(t, name).unwrap_or(default);
    let (row, cell) = pos.path.cell().unwrap_or((0, 0));
    let r = t.rows.get(row);
    let row_height = r
        .and_then(|r| r.props.height)
        .map_or(0.0, |(h, _)| twips_to_pt(h));
    let grid_col = r
        .map(|r| {
            let before = r.props.grid_before.unwrap_or(0) as usize;
            before
                + r.cells
                    .iter()
                    .take(cell)
                    .map(|c| c.props.grid_span.unwrap_or(1).max(1) as usize)
                    .sum::<usize>()
        })
        .unwrap_or(0);
    let span = r
        .and_then(|r| r.cells.get(cell))
        .map_or(1, |c| c.props.grid_span.unwrap_or(1).max(1) as usize);
    let column_width: f32 = t
        .grid
        .iter()
        .skip(grid_col)
        .take(span)
        .map(|&w| twips_to_pt(w))
        .sum();
    TableState {
        header_row: flag("w:firstRow", true),
        total_row: flag("w:lastRow", false),
        banded_rows: !flag("w:noHBand", false),
        first_column: flag("w:firstColumn", true),
        last_column: flag("w:lastColumn", false),
        banded_columns: !flag("w:noVBand", true),
        repeat_header_rows: t.rows.first().and_then(|r| r.props.header) == Some(true),
        show_gridlines,
        row_height,
        column_width,
        style: t.props.style.clone().unwrap_or_default(),
    }
}

/// Everything the ribbon shows.
pub fn ribbon_state(ed: &Editor, styles: &[StyleInfo], extras: &Extras) -> RibbonState {
    let doc = &ed.doc;
    let fmt = ed.selection_format();
    let picture = selected_picture(doc, ed);
    let strip = |l: Option<String>, prefix: &str| {
        l.map(|s| s.strip_prefix(prefix).map(str::to_owned).unwrap_or(s))
    };
    let painter = if fmt.painter_armed {
        if extras.painter_sticky {
            FormatPainterState::Sticky
        } else {
            FormatPainterState::Once
        }
    } else {
        FormatPainterState::Off
    };
    let list = fmt.list;
    RibbonState {
        font_name: fmt.font.as_deref().map(|f| font_label(doc, f)),
        font_size: fmt.size,
        style_id: fmt.style_id.clone(),
        bold: fmt.bold == Some(true),
        italic: fmt.italic == Some(true),
        underline: underline_style(doc, ed, &fmt),
        strikethrough: fmt.strike == Some(true),
        subscript: fmt.subscript == Some(true),
        superscript: fmt.superscript == Some(true),
        small_caps: fmt.small_caps == Some(true),
        all_caps: fmt.all_caps == Some(true),
        align: fmt.jc,
        bullets: list == Some(ListKind::Bullet),
        numbering: list == Some(ListKind::Numbered),
        multilevel: false,
        paragraph: paragraph_state(doc, ed),
        undo_label: strip(ed.undo_label(), "Undo "),
        undo_history: ed.undo_labels(),
        redo_label: strip(ed.redo_label(), "Redo "),
        repeat_label: strip(ed.repeat_label(), "Repeat "),
        has_selection: !ed.sel.is_caret(),
        format_painter: painter,
        track_changes: extras.track_changes,
        markup_view: extras.markup_view,
        context: ContextFlags {
            table: fmt.in_table,
            picture: picture.is_some(),
            header_footer: fmt.in_header_footer,
        },
        table: table_state(doc, ed, extras.show_gridlines),
        header_footer: header_footer_state(ed, extras),
        picture: picture.map(|(_, p)| p).unwrap_or_default(),
        page: page_state(ed),
        styles: styles.to_vec(),
        read_only: extras.read_only,
        find_seed: super::host::find_seed(ed),
    }
}

/// Which header/footer of a section a page shows: First on the section's first page
/// with Different First Page, Even on even pages with Different Odd & Even, else
/// Default.
pub fn hf_kind_for_page(
    title_page: bool,
    even_odd: bool,
    first_of_section: bool,
    number: u32,
) -> HdrFtrKind {
    if title_page && first_of_section {
        HdrFtrKind::First
    } else if even_odd && number.is_multiple_of(2) {
        HdrFtrKind::Even
    } else {
        HdrFtrKind::Default
    }
}

/// The header/footer frame label Word shows ("First Page Header -Section 2-").
pub fn hf_label(
    kind: HdrFtrKind,
    footer: bool,
    even_odd: bool,
    section: usize,
    sections: usize,
) -> String {
    let part = if footer { "Footer" } else { "Header" };
    let mut s = match kind {
        HdrFtrKind::First => format!("First Page {part}"),
        HdrFtrKind::Even => format!("Even Page {part}"),
        HdrFtrKind::Default if even_odd => format!("Odd Page {part}"),
        HdrFtrKind::Default => part.to_owned(),
    };
    if sections > 1 {
        s.push_str(&format!(" -Section {}-", section + 1));
    }
    s
}

/// Plain text of a paragraph for UI purposes (no objects, breaks as spaces).
pub fn paragraph_display_text(p: &Paragraph) -> String {
    p.plain_text()
        .chars()
        .map(|c| if c == '\n' || c == '\t' { ' ' } else { c })
        .collect()
}

/// Word's Save As suggestion: the start of the first non-empty paragraph.
pub fn suggested_name(doc: &Document) -> Option<String> {
    for b in &doc.body.blocks {
        let Block::Paragraph(p) = &**b else { continue };
        let text = paragraph_display_text(p);
        let words: Vec<&str> = text.split_whitespace().collect();
        if words.is_empty() {
            continue;
        }
        let mut name = String::new();
        for w in words {
            let w: String = w
                .chars()
                .filter(|c| !matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
                .collect();
            if w.is_empty() {
                continue;
            }
            if name.chars().count() + w.chars().count() + 1 > 40 && !name.is_empty() {
                break;
            }
            if !name.is_empty() {
                name.push(' ');
            }
            name.push_str(&w);
        }
        let name = name.trim_end_matches(['.', ',', ';', '!']).to_owned();
        if !name.is_empty() {
            return Some(name.chars().take(64).collect());
        }
    }
    None
}

/// Lines of `layout` holding body text on `page`, in order (for the status bar's Line).
pub fn body_line_number(layout: &LayoutDoc, page: usize, line: usize) -> u32 {
    let Some(p) = layout.pages.get(page) else {
        return 1;
    };
    p.lines
        .iter()
        .take(line + 1)
        .filter(|l| l.story == StoryId::Body)
        .count()
        .max(1) as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    use aw_edit::Toggle;
    use aw_model::testing::doc_with_paragraphs;

    #[test]
    fn line_spacing_maps_to_ribbon_rules() {
        assert_eq!(
            line_spacing_rule(240, LineRule::Auto),
            LineSpacingRule::Single
        );
        assert_eq!(
            line_spacing_rule(360, LineRule::Auto),
            LineSpacingRule::OnePointFive
        );
        assert_eq!(
            line_spacing_rule(480, LineRule::Auto),
            LineSpacingRule::Double
        );
        assert_eq!(
            line_spacing_rule(278, LineRule::Auto),
            LineSpacingRule::Multiple(278.0 / 240.0)
        );
        assert_eq!(
            line_spacing_rule(240, LineRule::Exact),
            LineSpacingRule::Exactly(12.0)
        );
        assert_eq!(
            line_spacing_rule(300, LineRule::AtLeast),
            LineSpacingRule::AtLeast(15.0)
        );
    }

    #[test]
    fn ribbon_state_follows_selection_format() {
        let mut ed = Editor::new(aw_model::template::new_blank_document(
            aw_model::template::Paper::Letter,
        ));
        ed.type_text("Hello world");
        let styles = style_gallery(&ed.doc);
        let extras = Extras::default();
        let st = ribbon_state(&ed, &styles, &extras);
        assert!(!st.bold && !st.has_selection);
        assert_eq!(st.style_id.as_deref(), Some("Normal"));
        assert_eq!(st.undo_label.as_deref(), Some("Typing"));
        assert_eq!(st.undo_history.first().map(String::as_str), Some("Typing"));
        assert!(
            st.font_name
                .as_deref()
                .is_some_and(|f| f.ends_with("(Body)"))
        );
        assert_eq!(st.font_size, Some(12.0));
        ed.select_all();
        ed.toggle(Toggle::Bold);
        ed.toggle(Toggle::Underline);
        let st = ribbon_state(&ed, &styles, &extras);
        assert!(st.bold && st.has_selection);
        assert_eq!(st.underline, Some(UnderlineStyle::Single));
        assert_eq!(st.undo_label.as_deref(), Some("Underline"));
        assert!(st.repeat_label.is_some());
        assert_eq!(st.page.paper, Some(PaperSize::Letter));
        assert_eq!(st.page.margins, Some(MarginPreset::Normal));
        assert_eq!(st.page.columns, Some(ColumnPreset::One));
        assert_eq!(st.page.orientation, Orientation::Portrait);
        assert!(!st.context.table && !st.context.header_footer && !st.context.picture);
        // The Normal paragraph of the blank template: 8 pt after, 1.16 lines.
        assert_eq!(st.paragraph.space_after, 8.0);
        assert!(matches!(
            st.paragraph.line_spacing,
            LineSpacingRule::Multiple(_)
        ));
        ed.insert_table(2, 2);
        let st = ribbon_state(&ed, &styles, &extras);
        assert!(st.context.table);
        assert!(st.table.header_row && st.table.banded_rows && !st.table.total_row);
        assert!(st.table.column_width > 100.0);
    }

    #[test]
    fn gallery_is_in_word_order_with_document_styles() {
        let doc = aw_model::template::new_blank_document(aw_model::template::Paper::Letter);
        let g = style_gallery(&doc);
        let names: Vec<&str> = g.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(
            &names[..4],
            ["Normal", "No Spacing", "Heading 1", "Heading 2"]
        );
        let h1 = g.iter().find(|s| s.name == "Heading 1").unwrap();
        assert_eq!(h1.preview.face, PreviewFace::Headings);
        assert!(h1.preview.size_pt > 14.0);
        let plain = doc_with_paragraphs(&["x"]);
        assert!(!style_gallery(&plain).is_empty());
    }

    #[test]
    fn theme_fonts_are_labelled() {
        let doc = aw_model::template::new_blank_document(aw_model::template::Paper::Letter);
        assert_eq!(font_label(&doc, "Aptos"), "Aptos (Body)");
        assert_eq!(
            font_label(&doc, "Aptos Display"),
            "Aptos Display (Headings)"
        );
        assert_eq!(font_label(&doc, "Carlito"), "Carlito");
    }

    #[test]
    fn header_footer_labels() {
        assert_eq!(hf_label(HdrFtrKind::Default, false, false, 0, 1), "Header");
        assert_eq!(
            hf_label(HdrFtrKind::First, true, false, 1, 2),
            "First Page Footer -Section 2-"
        );
        assert_eq!(
            hf_label(HdrFtrKind::Default, false, true, 0, 1),
            "Odd Page Header"
        );
        assert_eq!(hf_kind_for_page(true, false, true, 1), HdrFtrKind::First);
        assert_eq!(hf_kind_for_page(false, true, false, 4), HdrFtrKind::Even);
        assert_eq!(hf_kind_for_page(false, true, false, 3), HdrFtrKind::Default);
    }

    #[test]
    fn suggested_names_use_the_first_words() {
        let doc = doc_with_paragraphs(&["", "  Quarterly report: draft / v2  ", "x"]);
        assert_eq!(
            suggested_name(&doc).as_deref(),
            Some("Quarterly report draft v2")
        );
        assert_eq!(suggested_name(&doc_with_paragraphs(&["", " "])), None);
    }

    #[test]
    fn look_flags_read_both_forms() {
        let mut t = aw_model::testing::table(vec![vec![aw_model::testing::cell(vec![])]]);
        t.props.look = Some(vec![("w:val".into(), "0420".into())]);
        assert_eq!(look_flag(&t, "w:firstRow"), Some(true));
        assert_eq!(look_flag(&t, "w:noVBand"), Some(true));
        assert_eq!(look_flag(&t, "w:lastRow"), Some(false));
        t.props.look = Some(vec![("w:firstRow".into(), "0".into())]);
        assert_eq!(look_flag(&t, "w:firstRow"), Some(false));
    }
}
