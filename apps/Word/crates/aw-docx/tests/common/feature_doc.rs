//! A hand-built document that uses every modelled feature.
#![allow(dead_code)]

use std::sync::Arc;

use aw_model::*;

use super::*;

/// A comments part holding comment 0, which the feature document anchors.
pub const COMMENTS_XML: &str = concat!(
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
    "\r\n",
    r#"<w:comments xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:comment w:id="0" w:author="Tester" w:date="2026-10-21T10:00:00Z" w:initials="T"><w:p><w:r><w:annotationRef/></w:r><w:r><w:t>Check this.</w:t></w:r></w:p></w:comment></w:comments>"#
);

pub fn rich_run() -> RunProps {
    RunProps {
        style: Some("Strong".into()),
        fonts: Some(FontSpec {
            ascii: Some("Georgia".into()),
            h_ansi: Some("Georgia".into()),
            east_asia: Some("MS Mincho".into()),
            cs: Some("Arial".into()),
            ascii_theme: None,
            h_ansi_theme: None,
            east_asia_theme: Some(ThemeFont::MinorEastAsia),
            cs_theme: Some(ThemeFont::MinorBidi),
            hint: Some("eastAsia".into()),
        }),
        bold: Some(true),
        bold_cs: Some(false),
        italic: Some(true),
        italic_cs: Some(true),
        caps: Some(true),
        small_caps: Some(false),
        strike: Some(true),
        dstrike: Some(false),
        outline: Some(true),
        shadow: Some(true),
        emboss: Some(false),
        imprint: Some(false),
        hidden: Some(false),
        color: Some(ColorRef {
            val: ColorVal::Rgb(0x0F4761),
            theme: Some(ThemeColorRef {
                color: ThemeColor::Accent1,
                tint: None,
                shade: Some(0xBF),
            }),
        }),
        char_spacing: Some(-10),
        scale: Some(150),
        kern: Some(2),
        position: Some(-4),
        size: Some(28),
        size_cs: Some(26),
        highlight: Some(Highlight::BrightGreen),
        underline: Some(Underline {
            style: UnderlineStyle::WavyDouble,
            color: Some(ColorRef {
                val: ColorVal::Rgb(0xFF0000),
                theme: None,
            }),
        }),
        shading: Some(Shading {
            pattern: "pct10".into(),
            color: ColorRef::rgb(0x000000),
            fill: ColorRef {
                val: ColorVal::Rgb(0xC1E4F5),
                theme: Some(ThemeColorRef {
                    color: ThemeColor::Accent1,
                    tint: Some(0x33),
                    shade: None,
                }),
            },
        }),
        vert_align: Some(VertAlign::Superscript),
        rtl: Some(false),
        no_proof: Some(true),
        lang: Some("en-GB".into()),
        lang_ea: Some("ja-JP".into()),
        lang_bidi: Some("ar-SA".into()),
        ligatures: Some(Ligatures::StandardContextual),
        contextual_alternates: Some(true),
        extra: Vec::new(),
    }
}

pub fn rich_para() -> ParaProps {
    ParaProps {
        style: Some("Heading1".into()),
        keep_next: Some(true),
        keep_lines: Some(true),
        page_break_before: Some(false),
        widow_control: Some(false),
        numbering: Some(NumRef { num_id: 1, ilvl: 1 }),
        suppress_line_numbers: Some(true),
        borders: Some(ParaBorders {
            top: Some(Border::single(4)),
            left: Some(Border {
                style: "double".into(),
                size: 6,
                space: 4,
                color: ColorRef::rgb(0x00FF00),
            }),
            bottom: Some(Border {
                style: "dotted".into(),
                size: 8,
                space: 1,
                color: ColorRef {
                    val: ColorVal::Rgb(0x156082),
                    theme: Some(ThemeColorRef {
                        color: ThemeColor::Accent1,
                        tint: None,
                        shade: None,
                    }),
                },
            }),
            right: Some(Border::single(2)),
            between: Some(Border::single(4)),
            bar: Some(Border::single(12)),
        }),
        shading: Some(Shading::fill(0xFFFF00)),
        tabs: Some(vec![
            TabStop {
                pos: 720,
                kind: TabKind::Left,
                leader: TabLeader::None,
            },
            TabStop {
                pos: 4680,
                kind: TabKind::Center,
                leader: TabLeader::Dot,
            },
            TabStop {
                pos: 6000,
                kind: TabKind::Decimal,
                leader: TabLeader::Hyphen,
            },
            TabStop {
                pos: 7000,
                kind: TabKind::Bar,
                leader: TabLeader::Underscore,
            },
            TabStop {
                pos: 8000,
                kind: TabKind::Clear,
                leader: TabLeader::None,
            },
            TabStop {
                pos: 9360,
                kind: TabKind::Right,
                leader: TabLeader::MiddleDot,
            },
        ]),
        suppress_auto_hyphens: Some(true),
        space_before: Some(240),
        space_before_auto: Some(false),
        space_after: Some(120),
        space_after_auto: Some(true),
        line: Some(300),
        line_rule: Some(LineRule::Exact),
        ind_left: Some(720),
        ind_right: Some(-360),
        ind_first_line: Some(240),
        ind_hanging: None,
        contextual_spacing: Some(true),
        mirror_indents: Some(false),
        jc: Some(Justify::Distribute),
        jc_raw: None,
        outline_lvl: Some(0),
        bidi: Some(false),
        section: None,
        extra: Vec::new(),
    }
}

pub fn rev(kind: RevisionKind, id: i64, is_move: bool) -> Revision {
    Revision {
        kind,
        id: Some(id),
        author: Some("Tester".into()),
        date: Some("2026-10-21T10:00:00Z".into()),
        is_move,
    }
}

fn header(text: &str) -> Story {
    Story::from_blocks(vec![Block::Paragraph(
        PB::new()
            .props(ParaProps {
                style: Some("Header".into()),
                ..ParaProps::default()
            })
            .text(text, RunProps::default())
            .text("\t", RunProps::default())
            .obj(
                InlineObject::Field {
                    kind: FieldKind::Page,
                    instr: " PAGE   \\* MERGEFORMAT ".into(),
                    cached: "1".into(),
                    simple: false,
                },
                RunProps {
                    no_proof: Some(true),
                    ..RunProps::default()
                },
            )
            .build(),
    )])
}

pub fn table() -> Table {
    let cell = |text: &str, props: CellProps| Cell {
        props,
        blocks: vec![Block::Paragraph(plain(text))],
    };
    let nested = Table {
        props: TableProps {
            style: Some("TableGrid".into()),
            width: Some(TableWidth::Pct(5000)),
            ..TableProps::default()
        },
        grid: vec![2000, 2000],
        rows: vec![Row {
            props: RowProps::default(),
            cells: vec![
                cell("n1", CellProps::default()),
                cell("n2", CellProps::default()),
            ],
            extra: vec![],
            attrs: vec![],
        }],
    };
    Table {
        props: TableProps {
            style: Some("TableGrid".into()),
            width: Some(TableWidth::Dxa(9000)),
            jc: Some("center".into()),
            indent: Some(108),
            borders: Some(TableBorders {
                top: Some(Border::single(8)),
                left: Some(Border::single(4)),
                bottom: Some(Border::single(8)),
                right: Some(Border::single(4)),
                inside_h: Some(Border {
                    style: "dashed".into(),
                    size: 4,
                    space: 0,
                    color: ColorRef::AUTO,
                }),
                inside_v: Some(Border {
                    style: "nil".into(),
                    size: 0,
                    space: 0,
                    color: ColorRef::AUTO,
                }),
            }),
            shading: Some(Shading::fill(0xEEEEEE)),
            fixed_layout: Some(true),
            cell_margins: Some(CellMargins {
                top: Some(0),
                left: Some(108),
                bottom: Some(0),
                right: Some(108),
            }),
            cell_spacing: Some(20),
            look: Some(vec![
                ("w:val".into(), "04A0".into()),
                ("w:firstRow".into(), "1".into()),
                ("w:noVBand".into(), "1".into()),
            ]),
            caption: Some("Results".into()),
            description: Some("A table of results".into()),
            extra: vec![],
        },
        grid: vec![3000, 3000, 3000],
        rows: vec![
            Row {
                props: RowProps {
                    height: Some((400, HeightRule::Exact)),
                    header: Some(true),
                    cant_split: Some(true),
                    jc: Some("center".into()),
                    ..RowProps::default()
                },
                cells: vec![
                    cell(
                        "A1:A2",
                        CellProps {
                            width: Some(TableWidth::Dxa(3000)),
                            v_merge: Some(VMerge::Restart),
                            v_align: Some(CellVAlign::Bottom),
                            no_wrap: Some(true),
                            text_direction: Some("btLr".into()),
                            ..CellProps::default()
                        },
                    ),
                    cell(
                        "B1:C1",
                        CellProps {
                            width: Some(TableWidth::Dxa(6000)),
                            grid_span: Some(2),
                            borders: Some(TableBorders {
                                top: Some(Border::single(12)),
                                ..TableBorders::default()
                            }),
                            shading: Some(Shading::fill(0xFF0000)),
                            margins: Some(CellMargins {
                                top: Some(50),
                                left: None,
                                bottom: Some(50),
                                right: None,
                            }),
                            ..CellProps::default()
                        },
                    ),
                ],
                extra: vec![],
                attrs: vec![],
            },
            Row {
                props: RowProps {
                    height: Some((300, HeightRule::AtLeast)),
                    grid_before: Some(0),
                    grid_after: Some(0),
                    ..RowProps::default()
                },
                cells: vec![
                    cell(
                        "",
                        CellProps {
                            v_merge: Some(VMerge::Continue),
                            ..CellProps::default()
                        },
                    ),
                    Cell {
                        props: CellProps::default(),
                        blocks: vec![
                            Block::Table(nested),
                            Block::Paragraph(plain("after nested")),
                        ],
                    },
                    cell(
                        "C2",
                        CellProps {
                            v_align: Some(CellVAlign::Center),
                            ..CellProps::default()
                        },
                    ),
                ],
                extra: vec![],
                attrs: vec![],
            },
        ],
    }
}

fn styles() -> StyleSheet {
    let mut normal = Style::new("Normal", "Normal", StyleKind::Paragraph);
    normal.is_default = true;
    normal.q_format = true;
    let mut h1 = Style::new("Heading1", "heading 1", StyleKind::Paragraph);
    h1.based_on = Some("Normal".into());
    h1.next = Some("Normal".into());
    h1.link = Some("Heading1Char".into());
    h1.ui_priority = Some(9);
    h1.q_format = true;
    h1.para = ParaProps {
        keep_next: Some(true),
        space_before: Some(360),
        outline_lvl: Some(0),
        ..ParaProps::default()
    };
    h1.run = RunProps {
        size: Some(40),
        bold: Some(true),
        ..RunProps::default()
    };
    let mut strong = Style::new("Strong", "Strong", StyleKind::Character);
    strong.run = RunProps {
        bold: Some(true),
        ..RunProps::default()
    };
    strong.custom = true;
    strong.semi_hidden = true;
    strong.unhide_when_used = true;
    strong.hidden = true;
    strong.locked = true;
    strong.aliases = Some("Bold text".into());
    let mut grid = Style::new("TableGrid", "Table Grid", StyleKind::Table);
    grid.ui_priority = Some(39);
    grid.para = ParaProps {
        space_after: Some(0),
        line: Some(240),
        line_rule: Some(LineRule::Auto),
        ..ParaProps::default()
    };
    grid.table = Some(TableStyleProps {
        table: TableProps {
            borders: Some(TableBorders {
                top: Some(Border::single(4)),
                ..TableBorders::default()
            }),
            ..TableProps::default()
        },
        row: RowProps {
            cant_split: Some(true),
            ..RowProps::default()
        },
        cell: CellProps {
            v_align: Some(CellVAlign::Center),
            ..CellProps::default()
        },
        conditional: vec![op(
            r#"<w:tblStylePr w:type="firstRow"><w:rPr><w:b/></w:rPr></w:tblStylePr>"#,
            &[("w", W)],
            None,
        )],
        // The same block read into properties, as the reader gives it.
        cond: vec![TableCondFormat {
            kind: TableCond::FirstRow,
            run: RunProps {
                bold: Some(true),
                ..RunProps::default()
            },
            ..TableCondFormat::default()
        }],
    });
    let mut list = Style::new("ListNumbers", "List Numbers", StyleKind::Numbering);
    list.para = ParaProps {
        numbering: Some(NumRef { num_id: 1, ilvl: 0 }),
        ..ParaProps::default()
    };
    let mut annotation = Style::new(
        "CommentReference",
        "annotation reference",
        StyleKind::Character,
    );
    annotation.run = RunProps {
        size: Some(16),
        ..RunProps::default()
    };
    let mut fnref = Style::new(
        "FootnoteReference",
        "footnote reference",
        StyleKind::Character,
    );
    fnref.run = RunProps {
        vert_align: Some(VertAlign::Superscript),
        ..RunProps::default()
    };
    StyleSheet {
        default_run: RunProps {
            size: Some(24),
            kern: Some(2),
            lang: Some("en-US".into()),
            ..RunProps::default()
        },
        default_para: ParaProps {
            space_after: Some(160),
            line: Some(278),
            line_rule: Some(LineRule::Auto),
            ..ParaProps::default()
        },
        styles: vec![normal, h1, strong, grid, list, annotation, fnref],
        latent: None,
        extra: vec![],
    }
}

fn level(ilvl: u8, fmt: NumFmt, text: &str) -> Level {
    Level {
        ilvl,
        start: Some(1),
        num_fmt: fmt,
        restart: if ilvl > 0 { Some(1) } else { None },
        p_style: if ilvl == 0 {
            Some("ListNumbers".into())
        } else {
            None
        },
        is_legal: ilvl == 1,
        suffix: if ilvl == 1 {
            LevelSuffix::Space
        } else {
            LevelSuffix::Tab
        },
        text: text.into(),
        pic_bullet_id: None,
        jc: if ilvl == 1 {
            Justify::Right
        } else {
            Justify::Left
        },
        para: ParaProps {
            ind_left: Some(720 * (ilvl as i32 + 1)),
            ind_hanging: Some(360),
            ..ParaProps::default()
        },
        run: if ilvl == 0 {
            RunProps {
                fonts: Some(FontSpec::family("Symbol")),
                ..RunProps::default()
            }
        } else {
            RunProps::default()
        },
        extra: vec![],
    }
}

fn numbering() -> Numbering {
    Numbering {
        abstracts: vec![AbstractNum {
            id: 0,
            nsid: Some("5ADC642A".into()),
            multi_level_type: Some("hybridMultilevel".into()),
            tmpl: Some("D068DA16".into()),
            name: Some("Outline".into()),
            style_link: None,
            num_style_link: None,
            levels: vec![
                level(0, NumFmt::Decimal, "%1."),
                level(1, NumFmt::LowerLetter, "%1.%2"),
                level(2, NumFmt::Other("hebrew1".into()), "%3"),
            ],
            extra: vec![],
        }],
        nums: vec![
            Num {
                id: 1,
                abstract_id: 0,
                overrides: vec![],
                extra: vec![],
            },
            Num {
                id: 2,
                abstract_id: 0,
                overrides: vec![
                    LevelOverride {
                        ilvl: 0,
                        start_override: Some(5),
                        level: None,
                    },
                    LevelOverride {
                        ilvl: 1,
                        start_override: None,
                        level: Some(level(1, NumFmt::UpperRoman, "%2)")),
                    },
                ],
                extra: vec![],
            },
        ],
        extra: vec![],
    }
}

/// A document using every modelled feature.
pub fn feature_doc() -> Document {
    let mut doc = base_doc();
    let mut images = ImageStore::default();
    let img = images.add(Arc::from(PNG_1X1), "png");
    doc.images = Arc::new(images);
    doc.styles = Arc::new(styles());
    doc.numbering = Arc::new(numbering());
    doc.settings = Arc::new(Settings {
        default_tab_stop: 708,
        compat_mode: 15,
        even_and_odd_headers: true,
        mirror_margins: true,
        track_revisions: true,
        do_not_use_html_paragraph_auto_spacing: true,
        do_not_expand_shift_return: true,
        zoom_percent: Some(120),
        extra: vec![],
    });
    let mut theme = Theme::default();
    theme.colors[4] = 0x123456;
    theme.major_latin = "Georgia".into();
    theme.minor_latin = "Verdana".into();
    theme.minor_east_asia = "MS Mincho".into();
    doc.theme = Arc::new(theme);
    doc.core = Arc::new(CoreProps {
        title: Some("Feature <test> & more".into()),
        subject: Some("Subject".into()),
        creator: Some("Axentra Tester".into()),
        keywords: Some("docx, round trip".into()),
        description: Some("Every feature".into()),
        last_modified_by: Some("Someone".into()),
        revision: Some("3".into()),
        created: Some("2026-10-20T08:00:00Z".into()),
        modified: Some("2026-10-21T09:30:00Z".into()),
        category: Some("Tests".into()),
        company: Some("Axentra".into()),
        total_time: None,
    });

    let link = Hyperlink {
        url: Some("https://example.com/a?b=1&c=\"2\"".into()),
        anchor: None,
        tooltip: Some("Go there".into()),
        history: true,
        extra_attrs: vec![("w:tgtFrame".into(), "_blank".into())],
    };
    let anchor = Hyperlink {
        url: None,
        anchor: Some("_Toc1".into()),
        tooltip: None,
        history: false,
        extra_attrs: vec![],
    };
    let p_rich = PB::new()
        .props(rich_para())
        .mark(
            RunProps {
                bold: Some(true),
                ..RunProps::default()
            },
            Some(rev(RevisionKind::Insert, 3, false)),
        )
        .attrs(&[("w14:paraId", "1A2B3C4D"), ("w14:textId", "77777777")])
        .marker(MarkerKind::BookmarkStart {
            id: 0,
            name: "_Toc1".into(),
        })
        .text("Rich ", rich_run())
        .text("  spaced  ", RunProps::default())
        .marker(MarkerKind::BookmarkEnd { id: 0 })
        .text(
            "tab\there\u{000B}line\u{000C}page\u{000E}col non\u{2011}break soft\u{00AD}hyphen",
            RunProps {
                italic: Some(true),
                ..RunProps::default()
            },
        )
        .obj(
            InlineObject::Symbol {
                font: "Wingdings".into(),
                code: 0xF04A,
            },
            RunProps::default(),
        )
        .build();
    let p_links = PB::new()
        .text("Visit ", RunProps::default())
        .in_link(Some(link))
        .text(
            "example",
            RunProps {
                style: Some("Hyperlink".into()),
                ..RunProps::default()
            },
        )
        .in_link(Some(anchor))
        .text(" and the top", RunProps::default())
        .in_link(None)
        .text(".", RunProps::default())
        .build();
    let p_fields = PB::new()
        .text("Page ", RunProps::default())
        .obj(
            InlineObject::Field {
                kind: FieldKind::Page,
                instr: " PAGE ".into(),
                cached: "1".into(),
                simple: false,
            },
            RunProps {
                bold: Some(true),
                ..RunProps::default()
            },
        )
        .text(" of ", RunProps::default())
        .obj(
            InlineObject::Field {
                kind: FieldKind::NumPages,
                instr: " NUMPAGES ".into(),
                cached: "3".into(),
                simple: true,
            },
            RunProps::default(),
        )
        .text(" sec ", RunProps::default())
        .obj(
            InlineObject::Field {
                kind: FieldKind::SectionPages,
                instr: "SECTIONPAGES".into(),
                cached: String::new(),
                simple: false,
            },
            RunProps::default(),
        )
        .marker(MarkerKind::FieldBegin {
            instr: format!(
                " IF {}MERGEFIELD x{}«x»{} = \"1\" \"yes\" \"no\" ",
                '\u{1}', '\u{2}', '\u{3}'
            ),
            extra: None,
        })
        .marker(MarkerKind::FieldSeparate)
        .text("yes", RunProps::default())
        .marker(MarkerKind::FieldEnd)
        .marker(MarkerKind::FieldBegin {
            instr: " DATE \\@ \"yyyy-MM-dd\" ".into(),
            extra: Some(op(
                r#"<w:fldChar w:fldCharType="begin" w:dirty="true"/>"#,
                &[("w", W)],
                None,
            )),
        })
        .marker(MarkerKind::FieldSeparate)
        .text("2026-10-21", RunProps::default())
        .marker(MarkerKind::FieldEnd)
        .build();
    // A TOC-like field spanning two paragraphs.
    let p_toc1 = PB::new()
        .marker(MarkerKind::FieldBegin {
            instr: " TOC \\o \"1-3\" \\h \\z \\u ".into(),
            extra: None,
        })
        .marker(MarkerKind::FieldSeparate)
        .text("Contents line\t1", RunProps::default())
        .build();
    let p_toc2 = PB::new()
        .text("Second line\t2", RunProps::default())
        .marker(MarkerKind::FieldEnd)
        .build();
    let p_revs = PB::new()
        .text("Kept ", RunProps::default())
        .in_rev(Some(rev(RevisionKind::Insert, 10, false)))
        .text("inserted ", RunProps::default())
        .in_rev(Some(rev(RevisionKind::Delete, 11, false)))
        .text("deleted\ttext ", RunProps::default())
        .in_rev(Some(rev(RevisionKind::Insert, 12, true)))
        .text("moved here ", RunProps::default())
        .in_rev(Some(rev(RevisionKind::Delete, 13, true)))
        .text("moved away", RunProps::default())
        .in_rev(None)
        .text(".", RunProps::default())
        .build();
    let p_notes = PB::new()
        .marker(MarkerKind::CommentStart { id: 0 })
        .text("Commented", RunProps::default())
        .marker(MarkerKind::CommentEnd { id: 0 })
        .marker(MarkerKind::CommentRef { id: 0 })
        .text(" note", RunProps::default())
        .obj(
            InlineObject::FootnoteRef(NoteId(1)),
            RunProps {
                style: Some("FootnoteReference".into()),
                ..RunProps::default()
            },
        )
        .text(" end", RunProps::default())
        .obj(
            InlineObject::EndnoteRef(NoteId(1)),
            RunProps {
                style: Some("FootnoteReference".into()),
                ..RunProps::default()
            },
        )
        .build();
    let p_objects = PB::new()
        .text("Image: ", RunProps::default())
        .obj(
            InlineObject::Image(InlineImage {
                image: img,
                cx: 952_500,
                cy: 476_250,
                name: "Picture 7".into(),
                descr: Some("A \"tiny\" pixel".into()),
                original: None,
            }),
            RunProps {
                no_proof: Some(true),
                ..RunProps::default()
            },
        )
        .text(" pict: ", RunProps::default())
        .obj(
            InlineObject::Opaque {
                xml: op(
                    r#"<w:pict><v:rect style="width:10pt;height:10pt"/></w:pict>"#,
                    &[("w", W), ("v", V)],
                    None,
                ),
                fallback_image: None,
                anchored: false,
                drawing: Default::default(),
            },
            RunProps::default(),
        )
        .text(" math: ", RunProps::default())
        .obj(
            InlineObject::Opaque {
                xml: op(
                    "<m:oMath><m:r><m:t>x</m:t></m:r></m:oMath>",
                    &[("m", M)],
                    Some("w:p"),
                ),
                fallback_image: None,
                anchored: false,
                drawing: Default::default(),
            },
            RunProps::default(),
        )
        .marker(MarkerKind::Opaque(op(
            r#"<w:permStart w:id="1" w:edGrp="everyone"/>"#,
            &[("w", W)],
            None,
        )))
        .text(" perm", RunProps::default())
        .marker(MarkerKind::Opaque(op(
            r#"<w:permEnd w:id="1"/>"#,
            &[("w", W)],
            None,
        )))
        .build();
    let sdt_shell = op(
        r#"<w:sdt><w:sdtPr><w:alias w:val="Name"/><w:id w:val="5"/></w:sdtPr></w:sdt>"#,
        &[("w", W)],
        Some("wrap:inline"),
    );
    let p_sdt = PB::new()
        .text("Name: ", RunProps::default())
        .marker(MarkerKind::Opaque(sdt_shell))
        .text(
            "Ada",
            RunProps {
                bold: Some(true),
                ..RunProps::default()
            },
        )
        .marker(MarkerKind::Opaque(op("", &[], Some("wrap:end"))))
        .text(".", RunProps::default())
        .build();
    let block_shell = op(
        r#"<w:sdt><w:sdtPr><w:docPartObj><w:docPartGallery w:val="Table of Contents"/></w:docPartObj></w:sdtPr></w:sdt>"#,
        &[("w", W)],
        Some("wrap:block"),
    );
    let p_block1 = PB::new()
        .marker(MarkerKind::Opaque(block_shell))
        .text("In a block control", RunProps::default())
        .build();
    let p_block2 = PB::new()
        .text("Still inside", RunProps::default())
        .marker(MarkerKind::Opaque(op("", &[], Some("wrap:block-end"))))
        .build();

    // Section 1 ends here: A4 landscape, two columns, first-page header.
    let section1 = SectionProps {
        page_width: 16838,
        page_height: 11906,
        landscape: true,
        margin_top: 1417,
        margin_right: 1417,
        margin_bottom: 1134,
        margin_left: 1417,
        margin_header: 708,
        margin_footer: 708,
        gutter: 0,
        columns: Columns {
            count: 2,
            space: 720,
            equal_width: false,
            separator: true,
            cols: vec![(6000, 720), (7287, 0)],
        },
        start: SectionStart::NextPage,
        headers: vec![
            HdrFtrRef {
                kind: HdrFtrKind::Default,
                id: HfId(0),
            },
            HdrFtrRef {
                kind: HdrFtrKind::First,
                id: HfId(1),
            },
        ],
        footers: vec![HdrFtrRef {
            kind: HdrFtrKind::Default,
            id: HfId(2),
        }],
        title_page: true,
        page_numbering: PageNumbering {
            fmt: Some("lowerRoman".into()),
            start: Some(3),
        },
        v_align: Some("center".into()),
        doc_grid_line_pitch: Some(360),
        doc_grid_type: Some("lines".into()),
        extra: vec![],
    };
    let p_section = PB::new()
        .props(ParaProps {
            section: Some(Box::new(section1)),
            ..ParaProps::default()
        })
        .text("End of section one", RunProps::default())
        .build();
    let p_last = PB::new()
        .props(ParaProps {
            jc: Some(Justify::Right),
            jc_raw: Some("end".into()),
            ..ParaProps::default()
        })
        .text("The end", RunProps::default())
        .build();

    doc.body = Story::from_blocks(vec![
        Block::Paragraph(p_rich),
        Block::Paragraph(p_links),
        Block::Paragraph(p_fields),
        Block::Paragraph(p_toc1),
        Block::Paragraph(p_toc2),
        Block::Paragraph(p_revs),
        Block::Paragraph(p_notes),
        Block::Paragraph(p_objects),
        Block::Paragraph(p_sdt),
        Block::Paragraph(p_block1),
        Block::Paragraph(p_block2),
        Block::Table(table()),
        Block::Paragraph(plain("")),
        Block::Opaque(op(
            r#"<x:block x:a="1"><x:inner>kept</x:inner></x:block>"#,
            &[("x", "urn:axentra:test")],
            None,
        )),
        Block::Paragraph(p_section),
        Block::Paragraph(p_last),
    ]);
    // The unknown block's namespace is declared on the root and is ignorable, as a real
    // extension namespace would be.
    doc.package = Arc::new(Package {
        document_root_attrs: vec![
            ("xmlns:x".into(), "urn:axentra:test".into()),
            ("mc:Ignorable".into(), "x".into()),
        ],
        parts: vec![PassthroughPart {
            name: "word/comments.xml".into(),
            content_type:
                "application/vnd.openxmlformats-officedocument.wordprocessingml.comments+xml".into(),
            data: Arc::from(COMMENTS_XML.as_bytes()),
        }],
        doc_rels: vec![Relationship {
            id: "rIdC1".into(),
            rel_type:
                "http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments"
                    .into(),
            target: "comments.xml".into(),
            external: false,
        }],
        ..Package::default()
    });
    doc.final_section = SectionProps {
        start: SectionStart::Continuous,
        headers: vec![
            HdrFtrRef {
                kind: HdrFtrKind::Default,
                id: HfId(0),
            },
            HdrFtrRef {
                kind: HdrFtrKind::Even,
                id: HfId(3),
            },
        ],
        footers: vec![HdrFtrRef {
            kind: HdrFtrKind::Default,
            id: HfId(2),
        }],
        doc_grid_line_pitch: None,
        ..SectionProps::letter()
    };
    doc.headers_footers = vec![
        HeaderFooter {
            kind: HfType::Header,
            story: header("Default header"),
            part_name: None,
            root_attrs: vec![],
        },
        HeaderFooter {
            kind: HfType::Header,
            story: header("First header"),
            part_name: None,
            root_attrs: vec![],
        },
        HeaderFooter {
            kind: HfType::Footer,
            story: header("Footer"),
            part_name: None,
            root_attrs: vec![],
        },
        HeaderFooter {
            kind: HfType::Header,
            story: header("Even header"),
            part_name: None,
            root_attrs: vec![],
        },
    ];
    let separator = |id: i32, kind: NoteKind, special: &str, el: &str| Note {
        id: NoteId(id),
        kind,
        special: Some(special.into()),
        story: Story::from_blocks(vec![Block::Paragraph(
            PB::new()
                .props(ParaProps {
                    space_after: Some(0),
                    line: Some(240),
                    line_rule: Some(LineRule::Auto),
                    ..ParaProps::default()
                })
                .obj(
                    InlineObject::Opaque {
                        xml: op(el, &[("w", W)], None),
                        fallback_image: None,
                        anchored: false,
                        drawing: Default::default(),
                    },
                    RunProps::default(),
                )
                .build(),
        )]),
    };
    let note = |kind: NoteKind, text: &str| Note {
        id: NoteId(1),
        kind,
        special: None,
        story: Story::from_blocks(vec![Block::Paragraph(
            PB::new()
                .obj(
                    InlineObject::NoteNumber,
                    RunProps {
                        style: Some("FootnoteReference".into()),
                        ..RunProps::default()
                    },
                )
                .text(text, RunProps::default())
                .build(),
        )]),
    };
    doc.footnotes = vec![
        separator(-1, NoteKind::Footnote, "separator", "<w:separator/>"),
        separator(
            0,
            NoteKind::Footnote,
            "continuationSeparator",
            "<w:continuationSeparator/>",
        ),
        note(NoteKind::Footnote, " A footnote."),
    ];
    doc.endnotes = vec![
        separator(-1, NoteKind::Endnote, "separator", "<w:separator/>"),
        separator(
            0,
            NoteKind::Endnote,
            "continuationSeparator",
            "<w:continuationSeparator/>",
        ),
        note(NoteKind::Endnote, " An endnote."),
    ];
    doc
}
