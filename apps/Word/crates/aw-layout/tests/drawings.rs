//! Floating (anchored) and inline DrawingML drawings: positions on the page, paint items
//! and paint order. Documents are synthetic.

mod common;

use std::sync::Arc;

use aw_layout::{Item, LayoutDoc, PathSeg, Rect};
use aw_model::drawing::*;
use aw_model::testing::{cell, doc_with_blocks, table};
use aw_model::*;
use common::approx;

const PT: Emu = 12_700;

fn frame_anchor(h: AxisPos<HRel>, v: AxisPos<VRel>) -> Anchor {
    Anchor {
        simple_pos: None,
        horizontal: h,
        vertical: v,
        wrap: Wrap::None,
        dist: [0; 4],
        behind_doc: false,
        layout_in_cell: true,
        allow_overlap: true,
        locked: false,
        z: 1,
        size_rel_h: None,
        size_rel_v: None,
    }
}

fn h(rel: HRel, pos: PosSpec) -> AxisPos<HRel> {
    AxisPos {
        relative_from: rel,
        pos,
    }
}

fn v(rel: VRel, pos: PosSpec) -> AxisPos<VRel> {
    AxisPos {
        relative_from: rel,
        pos,
    }
}

fn drawing(placement: Placement, cx: Emu, cy: Emu, mut root: Shape) -> Drawing {
    root.xfrm.cx = cx;
    root.xfrm.cy = cy;
    Drawing {
        placement,
        cx,
        cy,
        effect: [0; 4],
        hidden: false,
        root,
        complete: true,
    }
}

fn solid(rgb: Rgb) -> Fill {
    Fill::Solid(aw_model::drawing::Color::rgb(rgb))
}

fn outline(rgb: Rgb, width: Emu) -> aw_model::drawing::Line {
    aw_model::drawing::Line {
        present: true,
        width: Some(width),
        fill: solid(rgb),
        ..Default::default()
    }
}

/// A horizontal custom-geometry line `w` units long at child position (x, y).
fn line_shape(x: Emu, y: Emu, w: Emu, rgb: Rgb) -> Shape {
    let mut s = Shape::new(
        ShapeKind::Vector,
        Xfrm {
            x,
            y,
            cx: w,
            cy: 0,
            ..Xfrm::default()
        },
    );
    s.geometry = Geometry::Custom(CustomGeometry {
        guides: Vec::new(),
        paths: vec![GeomPath {
            w,
            h: 0,
            fill: true,
            stroke: true,
            cmds: vec![
                PathCmd::MoveTo(GeomVal::Lit(0), GeomVal::Lit(0)),
                PathCmd::LineTo(GeomVal::Lit(w), GeomVal::Lit(0)),
            ],
        }],
    });
    s.fill = Fill::None;
    s.line = outline(rgb, PT);
    s
}

fn preset(name: &str, fill: Fill, line: aw_model::drawing::Line) -> Shape {
    let mut s = Shape::new(ShapeKind::Vector, Xfrm::default());
    s.geometry = Geometry::Preset {
        name: name.into(),
        adjust: Vec::new(),
    };
    s.fill = fill;
    s.line = line;
    s
}

fn object(d: Drawing) -> InlineObject {
    let anchored = matches!(d.placement, Placement::Anchor(_));
    InlineObject::Opaque {
        xml: OpaqueXml::new("<w:drawing/>"),
        fallback_image: None,
        anchored,
        drawing: DrawingSlot::new(d),
    }
}

/// A paragraph "Anchor<obj>... paragraph text" holding `objects` right after "Anchor".
fn para_with(objects: Vec<InlineObject>) -> Paragraph {
    let marks: String = std::iter::repeat_n(CH_OBJECT, objects.len()).collect();
    let mut p = Paragraph::with_text(
        ParaProps::default(),
        &format!("Anchor{marks} paragraph text"),
        RunProps::default(),
    );
    p.objects = objects;
    p.normalize();
    p.check().expect("valid paragraph");
    p
}

/// A one-page document: a first paragraph, then the anchor paragraph.
fn doc_with(objects: Vec<InlineObject>) -> Document {
    doc_with_blocks(vec![
        Block::Paragraph(aw_model::testing::para("First paragraph")),
        Block::Paragraph(para_with(objects)),
    ])
}

fn paths(l: &LayoutDoc) -> Vec<&aw_layout::ShapePath> {
    l.pages[0]
        .items
        .iter()
        .filter_map(|i| match i {
            Item::Path(p) => Some(&**p),
            _ => None,
        })
        .collect()
}

fn pictures(l: &LayoutDoc) -> Vec<(Rect, Rect, bool)> {
    l.pages[0]
        .items
        .iter()
        .filter_map(|i| match i {
            Item::Picture {
                rect, clip, behind, ..
            } => Some((*rect, *clip, *behind)),
            _ => None,
        })
        .collect()
}

fn lines(l: &LayoutDoc) -> Vec<(f32, f32, f32, f32, f32, Rgb)> {
    l.pages[0]
        .items
        .iter()
        .filter_map(|i| match i {
            Item::Line {
                x0,
                y0,
                x1,
                y1,
                width,
                color,
                ..
            } => Some((*x0, *y0, *x1, *y1, *width, *color)),
            _ => None,
        })
        .collect()
}

/// Top of the anchor paragraph (block 1) on page 0.
fn para_top(l: &LayoutDoc) -> f32 {
    l.pages[0]
        .lines
        .iter()
        .filter(|x| x.path == BlockPath::top(1))
        .map(|x| x.rect.y)
        .fold(f32::MAX, f32::min)
}

fn rect_close(a: Rect, b: Rect) -> bool {
    approx(a.x, b.x, 0.01)
        && approx(a.y, b.y, 0.01)
        && approx(a.w, b.w, 0.01)
        && approx(a.h, b.h, 0.01)
}

#[test]
fn page_relative_group_of_lines_scales_child_coordinates() {
    let fonts = fonts_or_skip!();
    // Group: 200 pt x 2 pt at (72 pt, 144 pt) of the page; child space 1000 x 10 from
    // (100, 0): one child unit is 0.2 pt.
    let group = Shape::new(
        ShapeKind::Group {
            ch_off: (100, 0),
            ch_ext: (1000, 10),
            children: vec![
                line_shape(100, 5, 400, 0x5B7A99),
                line_shape(500, 5, 600, 0x5B7A99),
            ],
        },
        Xfrm::default(),
    );
    let a = frame_anchor(
        h(HRel::Page, PosSpec::Offset(72 * PT)),
        v(VRel::Page, PosSpec::Offset(144 * PT)),
    );
    let d = drawing(Placement::Anchor(Box::new(a)), 200 * PT, 2 * PT, group);
    let l = common::layout(&doc_with(vec![object(d)]), &fonts);
    let ls = lines(&l);
    assert_eq!(ls.len(), 2, "{:?}", l.pages[0].items);
    let (x0, y0, x1, y1, w, c) = ls[0];
    assert!(approx(x0, 72.0, 0.01) && approx(x1, 152.0, 0.01), "{ls:?}");
    assert!(approx(y0, 145.0, 0.01) && approx(y1, 145.0, 0.01), "{ls:?}");
    assert_eq!((w, c), (1.0, 0x5B7A99));
    assert!(
        approx(ls[1].0, 152.0, 0.01) && approx(ls[1].2, 272.0, 0.01),
        "{ls:?}"
    );
}

#[test]
fn column_and_paragraph_relative_picture_with_negative_offset() {
    let fonts = fonts_or_skip!();
    let mut doc = doc_with(Vec::new());
    let img = Arc::make_mut(&mut doc.images).add(Arc::from(&b"\x89PNG"[..]), "png");
    let pic = Shape::new(
        ShapeKind::Picture {
            image: Some(img),
            crop: [0; 4],
        },
        Xfrm::default(),
    );
    let a = frame_anchor(
        h(HRel::Column, PosSpec::Offset(72 * PT)),
        v(VRel::Paragraph, PosSpec::Offset(-6 * PT)),
    );
    let d = drawing(Placement::Anchor(Box::new(a)), 100 * PT, 50 * PT, pic);
    *aw_model::testing::body_paragraph_mut(&mut doc, 1) = para_with(vec![object(d)]);
    let l = common::layout(&doc, &fonts);
    let body = l.pages[0].body;
    let pics = pictures(&l);
    assert_eq!(pics.len(), 1);
    let (rect, clip, behind) = pics[0];
    let want = Rect::new(body.x + 72.0, para_top(&l) - 6.0, 100.0, 50.0);
    assert!(rect_close(rect, want), "{rect:?} vs {want:?}");
    assert_eq!(rect, clip);
    assert!(!behind);
    // The anchor takes no room in its line: the paragraph is one line as without it.
    assert_eq!(
        l.pages[0]
            .lines
            .iter()
            .filter(|x| x.path == BlockPath::top(1))
            .count(),
        1
    );
}

#[test]
fn behind_text_objects_paint_before_the_text_and_z_order_holds() {
    let fonts = fonts_or_skip!();
    let at = |z: u32, behind: bool, color: Rgb| {
        let mut a = frame_anchor(
            h(HRel::Margin, PosSpec::Offset(0)),
            v(VRel::Paragraph, PosSpec::Offset(0)),
        );
        a.z = z;
        a.behind_doc = behind;
        object(drawing(
            Placement::Anchor(Box::new(a)),
            50 * PT,
            50 * PT,
            preset("rect", solid(color), aw_model::drawing::Line::default()),
        ))
    };
    // Document order: front z=9 (red), behind (blue), front z=2 (green).
    let doc = doc_with(vec![
        at(9, false, 0xFF0000),
        at(1, true, 0x0000FF),
        at(2, false, 0x00FF00),
    ]);
    let l = common::layout(&doc, &fonts);
    let items = &l.pages[0].items;
    let first_text = items
        .iter()
        .position(|i| matches!(i, Item::Glyphs(_)))
        .expect("text");
    let last_text = items
        .iter()
        .rposition(|i| matches!(i, Item::Glyphs(_)))
        .expect("text");
    let fill_at = |c: Rgb| {
        items
            .iter()
            .position(|i| matches!(i, Item::Path(p) if p.fill.map(|f| f.color) == Some(c)))
            .expect("shape")
    };
    let (blue, green, red) = (fill_at(0x0000FF), fill_at(0x00FF00), fill_at(0xFF0000));
    assert!(blue < first_text, "behind-text shape before the text");
    assert!(
        green > last_text && red > green,
        "front shapes after the text, by z"
    );
    let Item::Path(p) = &items[blue] else {
        unreachable!()
    };
    assert!(p.behind);
}

#[test]
fn preset_shapes_with_fill_outline_and_alignment() {
    let fonts = fonts_or_skip!();
    let mut line = outline(0x000000, 2 * PT);
    line.dash = Dash::Preset("dash".into());
    let mut fill = aw_model::drawing::Color::rgb(0xFFC000);
    fill.mods.push(ColorMod::Alpha(50_000));
    let shape = preset("roundRect", Fill::Solid(fill), line);
    let a = frame_anchor(
        h(HRel::Margin, PosSpec::Align(PosAlign::End)),
        v(VRel::Page, PosSpec::Align(PosAlign::End)),
    );
    let d = drawing(Placement::Anchor(Box::new(a)), 100 * PT, 50 * PT, shape);
    let l = common::layout(&doc_with(vec![object(d)]), &fonts);
    let p = paths(&l);
    assert_eq!(p.len(), 1);
    let s = p[0];
    let fill = s.fill.expect("fill");
    assert_eq!((fill.color, fill.alpha), (0xFFC000, 128));
    let st = s.stroke.as_ref().expect("stroke");
    assert_eq!(st.width, 2.0);
    assert_eq!(st.dash, vec![8.0, 6.0]);
    // Right edge on the right margin, bottom on the page bottom.
    let b = s.bounds().expect("bounds");
    let page = &l.pages[0];
    assert!(approx(b.right(), page.body.right() + 1.0, 0.05), "{b:?}");
    assert!(approx(b.bottom(), page.height + 1.0, 0.05), "{b:?}");
    assert!(
        s.segs.iter().any(|g| matches!(g, PathSeg::CubicTo(..))),
        "rounded corners"
    );
}

#[test]
fn objects_in_table_cells_are_positioned_against_the_cell() {
    let fonts = fonts_or_skip!();
    // Page-relative offsets use the cell's box, column-relative ones its text area
    // (inside the cell margins), as Word does with "layout in table cell".
    let mk = |rel: HRel| {
        let a = frame_anchor(
            h(rel, PosSpec::Offset(10 * PT)),
            v(VRel::Page, PosSpec::Offset(20 * PT)),
        );
        object(drawing(
            Placement::Anchor(Box::new(a)),
            30 * PT,
            30 * PT,
            preset(
                "rect",
                solid(if rel == HRel::Page {
                    0x111111
                } else {
                    0x222222
                }),
                Default::default(),
            ),
        ))
    };
    let t = table(vec![vec![
        cell(vec![Block::Paragraph(aw_model::testing::para("left"))]),
        cell(vec![Block::Paragraph(para_with(vec![
            mk(HRel::Page),
            mk(HRel::Column),
        ]))]),
    ]]);
    let doc = doc_with_blocks(vec![
        Block::Paragraph(aw_model::testing::para("Above")),
        Block::Table(t),
    ]);
    let l = common::layout(&doc, &fonts);
    let cell_rect = l.pages[0]
        .cells
        .iter()
        .find(|c| c.cell == 1)
        .expect("cell")
        .rect;
    let bounds = |c: Rgb| {
        paths(&l)
            .into_iter()
            .find(|p| p.fill.map(|f| f.color) == Some(c))
            .and_then(|p| p.bounds())
            .expect("shape")
    };
    let page_rel = bounds(0x111111);
    assert!(
        approx(page_rel.x, cell_rect.x + 10.0, 0.01),
        "{page_rel:?} {cell_rect:?}"
    );
    assert!(
        approx(page_rel.y, cell_rect.y + 20.0, 0.01),
        "{page_rel:?} {cell_rect:?}"
    );
    // Table Grid's default cell margins: 5.4 pt left and right.
    let col_rel = bounds(0x222222);
    assert!(
        approx(col_rel.x, cell_rect.x + 5.4 + 10.0, 0.01),
        "{col_rel:?} {cell_rect:?}"
    );
}

#[test]
fn inline_drawings_reserve_their_extent_and_draw_in_it() {
    let fonts = fonts_or_skip!();
    let shape = preset("ellipse", solid(0x00AA00), Default::default());
    let d = drawing(Placement::Inline, 40 * PT, 30 * PT, shape);
    let l = common::layout(&doc_with(vec![object(d)]), &fonts);
    let obj = l.pages[0]
        .objects
        .iter()
        .find(|o| o.path == BlockPath::top(1))
        .expect("object box");
    assert!(approx(obj.rect.w, 40.0, 0.01) && approx(obj.rect.h, 30.0, 0.01));
    let line = l.pages[0]
        .lines
        .iter()
        .find(|x| x.path == BlockPath::top(1))
        .expect("line");
    assert!(line.rect.h >= 30.0, "the line grows to hold the shape");
    let b = paths(&l)[0].bounds().expect("bounds");
    assert!(rect_close(b, obj.rect), "{b:?} vs {:?}", obj.rect);
}

#[test]
fn cropped_rotated_hidden_and_absurd_drawings() {
    let fonts = fonts_or_skip!();
    let mut doc = doc_with(Vec::new());
    let img = Arc::make_mut(&mut doc.images).add(Arc::from(&b"\x89PNG"[..]), "png");
    let a = || {
        frame_anchor(
            h(HRel::Page, PosSpec::Offset(100 * PT)),
            v(VRel::Page, PosSpec::Offset(100 * PT)),
        )
    };
    // 25 % cropped from the left: the whole picture is 4/3 as wide, starting left of
    // the visible frame.
    let cropped = drawing(
        Placement::Anchor(Box::new(a())),
        90 * PT,
        60 * PT,
        Shape::new(
            ShapeKind::Picture {
                image: Some(img),
                crop: [25_000, 0, 0, 0],
            },
            Xfrm::default(),
        ),
    );
    let mut hidden = cropped.clone();
    hidden.hidden = true;
    // Absurd: huge offsets and extents, degenerate crops.
    let mut far = a();
    far.horizontal.pos = PosSpec::Offset(Emu::MAX / 4);
    let absurd = drawing(
        Placement::Anchor(Box::new(far)),
        Emu::MAX / 4,
        -5,
        Shape::new(
            ShapeKind::Picture {
                image: Some(img),
                crop: [60_000, 0, 60_000, 0],
            },
            Xfrm::default(),
        ),
    );
    let mut rotated = preset("rightArrow", solid(0x123456), Default::default());
    rotated.xfrm.rot = 5_400_000;
    let rotated = drawing(Placement::Anchor(Box::new(a())), 100 * PT, 20 * PT, rotated);
    *aw_model::testing::body_paragraph_mut(&mut doc, 1) = para_with(vec![
        object(cropped),
        object(hidden),
        object(absurd),
        object(rotated),
    ]);
    let l = common::layout(&doc, &fonts);
    let pics = pictures(&l);
    assert_eq!(pics.len(), 1, "{pics:?}");
    let (rect, clip, _) = pics[0];
    assert!(
        rect_close(clip, Rect::new(100.0, 100.0, 90.0, 60.0)),
        "{clip:?}"
    );
    assert!(
        rect_close(rect, Rect::new(70.0, 100.0, 120.0, 60.0)),
        "{rect:?}"
    );
    // The arrow turned a quarter: 20 wide, 100 tall around the same centre.
    let b = paths(&l)[0].bounds().expect("bounds");
    assert!(approx(b.w, 20.0, 0.05) && approx(b.h, 100.0, 0.05), "{b:?}");
    assert!(approx(b.x + b.w / 2.0, 150.0, 0.05) && approx(b.y + b.h / 2.0, 110.0, 0.05));
}

#[test]
fn drawings_read_from_xml_alternate_content_uses_the_choice() {
    let fonts = fonts_or_skip!();
    let xml = r#"<mc:AlternateContent><mc:Choice Requires="wps"><w:drawing><wp:anchor distT="0" distB="0" distL="0" distR="0" simplePos="0" relativeHeight="5" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1"><wp:simplePos x="0" y="0"/><wp:positionH relativeFrom="page"><wp:posOffset>1270000</wp:posOffset></wp:positionH><wp:positionV relativeFrom="page"><wp:posOffset>2540000</wp:posOffset></wp:positionV><wp:extent cx="635000" cy="635000"/><wp:effectExtent l="0" t="0" r="0" b="0"/><wp:wrapNone/><wp:docPr id="7" name="Oval 7"/><a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp><wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="635000" cy="635000"/></a:xfrm><a:prstGeom prst="ellipse"><a:avLst/></a:prstGeom></wps:spPr><wps:style><a:lnRef idx="2"><a:schemeClr val="accent1"><a:shade val="50000"/></a:schemeClr></a:lnRef><a:fillRef idx="1"><a:schemeClr val="accent1"/></a:fillRef><a:effectRef idx="0"><a:schemeClr val="accent1"/></a:effectRef><a:fontRef idx="minor"><a:schemeClr val="lt1"/></a:fontRef></wps:style><wps:bodyPr/></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></mc:Choice><mc:Fallback><w:pict><v:oval style="position:absolute;width:50pt;height:50pt"/></w:pict></mc:Fallback></mc:AlternateContent>"#;
    let ns = [
        ("w", aw_model::template::W_NS),
        (
            "mc",
            "http://schemas.openxmlformats.org/markup-compatibility/2006",
        ),
        (
            "wp",
            "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing",
        ),
        ("a", "http://schemas.openxmlformats.org/drawingml/2006/main"),
        (
            "wps",
            "http://schemas.microsoft.com/office/word/2010/wordprocessingShape",
        ),
        ("v", "urn:schemas-microsoft-com:vml"),
    ];
    let op = OpaqueXml {
        xml: xml.into(),
        ns: ns
            .iter()
            .map(|(p, u)| ((*p).to_owned(), (*u).to_owned()))
            .collect(),
        after: None,
        rel_ids: Vec::new(),
    };
    let obj = InlineObject::Opaque {
        xml: op,
        fallback_image: None,
        anchored: true,
        drawing: DrawingSlot::default(),
    };
    let bytes = aw_docx::write_docx(&doc_with(vec![obj])).expect("write");
    let (doc, report) = aw_docx::read_docx(&bytes).expect("read");
    assert!(!report.has_unsupported_objects);
    let l = common::layout(&doc, &fonts);
    let p = paths(&l);
    assert_eq!(p.len(), 1);
    let b = p[0].bounds().expect("bounds");
    // 100 x 200 pt from the page corner, 50 pt across; the theme line (idx 2 = 1 pt).
    assert!(
        approx(b.x, 99.5, 0.05) && approx(b.y, 199.5, 0.05) && approx(b.w, 51.0, 0.05),
        "{b:?}"
    );
    assert_eq!(p[0].fill.map(|f| f.color), Some(doc.theme.colors[4]));
    assert_eq!(p[0].stroke.as_ref().map(|s| s.width), Some(1.0));
}
