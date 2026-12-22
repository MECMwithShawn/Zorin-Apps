//! Floating and inline DrawingML graphics: what the reader understands of them (for
//! drawing) and that untouched drawings are written back byte for byte.

mod common;

use aw_model::drawing::{Fill, HRel, Placement, PosSpec, ShapeKind, VRel, Wrap};
use aw_model::*;
use common::*;

fn edited_fixture(f: impl FnOnce(String) -> String) -> Vec<u8> {
    let mut entries = unzip(&fixture("minimal-sample.docx"));
    let xml = entry_text(&entries, "word/document.xml");
    set_entry(&mut entries, "word/document.xml", f(xml).into_bytes());
    rezip(&entries)
}

/// The fixture with `runs` (run content) appended to its first paragraph.
fn with_runs(runs: &[&str]) -> Vec<u8> {
    let anchor = "<w:t>Axentra Word sample</w:t></w:r>";
    edited_fixture(|x| {
        assert!(x.contains(anchor));
        let extra: String = runs.iter().map(|r| format!("<w:r>{r}</w:r>")).collect();
        x.replacen(anchor, &format!("{anchor}{extra}"), 1)
    })
}

const A: &str = r#"xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main""#;
const PIC: &str = r#"xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture""#;

/// A page-relative group of two custom-geometry lines (child space 1000 x 10 units).
fn group_of_lines() -> String {
    let line = |x: i32, w: i32| {
        format!(
            r#"<wps:wsp><wps:cNvSpPr/><wps:spPr bwMode="auto"><a:xfrm><a:off x="{x}" y="5"/><a:ext cx="{w}" cy="0"/></a:xfrm><a:custGeom><a:avLst/><a:gdLst/><a:ahLst/><a:cxnLst/><a:rect l="0" t="0" r="r" b="b"/><a:pathLst><a:path w="{w}"><a:moveTo><a:pt x="0" y="0"/></a:moveTo><a:lnTo><a:pt x="{w}" y="0"/></a:lnTo></a:path></a:pathLst></a:custGeom><a:noFill/><a:ln w="12700"><a:solidFill><a:srgbClr val="336699"/></a:solidFill><a:round/><a:headEnd/><a:tailEnd/></a:ln></wps:spPr><wps:bodyPr/></wps:wsp>"#
        )
    };
    format!(
        r#"<w:drawing><wp:anchor distT="0" distB="0" distL="114300" distR="114300" simplePos="0" relativeHeight="10" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1"><wp:simplePos x="0" y="0"/><wp:positionH relativeFrom="page"><wp:posOffset>914400</wp:posOffset></wp:positionH><wp:positionV relativeFrom="page"><wp:posOffset>1828800</wp:posOffset></wp:positionV><wp:extent cx="2540000" cy="25400"/><wp:effectExtent l="0" t="0" r="0" b="0"/><wp:wrapNone/><wp:docPr id="501" name="Group 501"/><wp:cNvGraphicFramePr/><a:graphic {A}><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingGroup"><wpg:wgp><wpg:cNvGrpSpPr/><wpg:grpSpPr bwMode="auto"><a:xfrm><a:off x="0" y="0"/><a:ext cx="2540000" cy="25400"/><a:chOff x="100" y="0"/><a:chExt cx="1000" cy="10"/></a:xfrm></wpg:grpSpPr>{}{}</wpg:wgp></a:graphicData></a:graphic></wp:anchor></w:drawing>"#,
        line(100, 400),
        line(500, 600),
    )
}

/// A picture behind the text, 1 inch right of the column and 6 pt above the paragraph.
fn behind_picture() -> String {
    format!(
        r#"<w:drawing><wp:anchor distT="0" distB="0" distL="0" distR="0" simplePos="0" relativeHeight="3" behindDoc="1" locked="0" layoutInCell="1" allowOverlap="1"><wp:simplePos x="0" y="0"/><wp:positionH relativeFrom="column"><wp:posOffset>914400</wp:posOffset></wp:positionH><wp:positionV relativeFrom="paragraph"><wp:posOffset>-76200</wp:posOffset></wp:positionV><wp:extent cx="914400" cy="457200"/><wp:effectExtent l="0" t="0" r="0" b="0"/><wp:wrapSquare wrapText="bothSides"/><wp:docPr id="502" name="Picture 502"/><wp:cNvGraphicFramePr/><a:graphic {A}><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic {PIC}><pic:nvPicPr><pic:cNvPr id="0" name="p"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="rId7"/><a:srcRect l="25000"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="457200"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom><a:ln w="9525"><a:solidFill><a:schemeClr val="accent1"/></a:solidFill></a:ln></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:anchor></w:drawing>"#
    )
}

/// A filled rounded rectangle, DrawingML choice with a VML fallback.
fn alternate_shape() -> String {
    format!(
        r#"<mc:AlternateContent><mc:Choice Requires="wps"><w:drawing><wp:anchor distT="0" distB="0" distL="114300" distR="114300" simplePos="0" relativeHeight="20" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1"><wp:simplePos x="0" y="0"/><wp:positionH relativeFrom="margin"><wp:align>right</wp:align></wp:positionH><wp:positionV relativeFrom="page"><wp:align>bottom</wp:align></wp:positionV><wp:extent cx="1270000" cy="635000"/><wp:effectExtent l="0" t="0" r="0" b="0"/><wp:wrapTopAndBottom/><wp:docPr id="503" name="Rounded Rectangle 503"/><wp:cNvGraphicFramePr/><a:graphic {A}><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp><wps:cNvSpPr/><wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1270000" cy="635000"/></a:xfrm><a:prstGeom prst="roundRect"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val="FFC000"><a:lumMod val="75000"/></a:srgbClr></a:solidFill><a:ln w="25400"><a:solidFill><a:srgbClr val="000000"/></a:solidFill><a:prstDash val="dash"/></a:ln></wps:spPr><wps:bodyPr/></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing></mc:Choice><mc:Fallback><w:pict><v:roundrect style="position:absolute;width:100pt;height:50pt" fillcolor="silver"/></w:pict></mc:Fallback></mc:AlternateContent>"#
    )
}

fn opaque_drawings(doc: &Document) -> Vec<(bool, &Drawing)> {
    let mut out = Vec::new();
    for p in all_paragraphs(doc) {
        for o in &p.objects {
            if let InlineObject::Opaque {
                drawing, anchored, ..
            } = o
                && let Some(d) = drawing.get()
            {
                out.push((*anchored, d));
            }
        }
    }
    out
}

#[test]
fn anchored_drawings_are_understood() {
    let bytes = with_runs(&[&group_of_lines(), &behind_picture(), &alternate_shape()]);
    let (doc, report) = aw_docx::read_docx(&bytes).expect("read");
    assert!(
        !report.has_unsupported_objects,
        "every drawing here can be drawn: no info bar"
    );
    let drawings = opaque_drawings(&doc);
    assert_eq!(drawings.len(), 3);
    assert!(drawings.iter().all(|(anchored, d)| *anchored && d.complete));

    // Group of lines: page-relative, child coordinate space kept.
    let (_, g) = drawings[0];
    let Placement::Anchor(a) = &g.placement else {
        panic!("anchor");
    };
    assert_eq!(a.horizontal.relative_from, HRel::Page);
    assert_eq!(a.vertical.pos, PosSpec::Offset(1_828_800));
    let ShapeKind::Group {
        children, ch_ext, ..
    } = &g.root.kind
    else {
        panic!("group");
    };
    assert_eq!((children.len(), *ch_ext), (2, (1000, 10)));

    // Picture: behind text, column/paragraph relative, cropped, outlined.
    let (_, p) = drawings[1];
    let Placement::Anchor(a) = &p.placement else {
        panic!("anchor");
    };
    assert!(a.behind_doc);
    assert_eq!(a.vertical.relative_from, VRel::Paragraph);
    assert_eq!(a.vertical.pos, PosSpec::Offset(-76_200));
    let ShapeKind::Picture { image, crop } = &p.root.kind else {
        panic!("picture");
    };
    assert!(doc.images.get(image.expect("image")).is_some());
    assert_eq!(*crop, [25_000, 0, 0, 0]);
    assert!(p.root.line.present);

    // AlternateContent: the DrawingML choice, not the VML fallback.
    let (_, s) = drawings[2];
    let Placement::Anchor(a) = &s.placement else {
        panic!("anchor");
    };
    assert_eq!(a.wrap, Wrap::TopAndBottom);
    assert!(matches!(s.root.fill, Fill::Solid(_)));
}

#[test]
fn untouched_drawings_round_trip_byte_identical() {
    let runs = [group_of_lines(), behind_picture(), alternate_shape()];
    let bytes = with_runs(&runs.iter().map(String::as_str).collect::<Vec<_>>());
    let (_, out) = round_trip(&bytes);
    let xml = entry_text(&unzip(&out), "word/document.xml");
    for r in &runs {
        assert!(
            xml.contains(r.as_str()),
            "drawing not written verbatim:\n{r}"
        );
    }
}

#[test]
fn drawings_we_cannot_draw_keep_the_info_bar() {
    let chart = format!(
        r#"<w:drawing><wp:inline><wp:extent cx="914400" cy="914400"/><wp:docPr id="510" name="Chart"/><a:graphic {A}><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart"/></a:graphic></wp:inline></w:drawing>"#
    );
    let (doc, report) = aw_docx::read_docx(&with_runs(&[&chart])).expect("read");
    assert!(report.has_unsupported_objects);
    assert!(opaque_drawings(&doc).is_empty());

    let text_box = format!(
        r#"<w:drawing><wp:anchor simplePos="0" relativeHeight="1" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1" distT="0" distB="0" distL="0" distR="0"><wp:simplePos x="0" y="0"/><wp:positionH relativeFrom="column"><wp:posOffset>0</wp:posOffset></wp:positionH><wp:positionV relativeFrom="paragraph"><wp:posOffset>0</wp:posOffset></wp:positionV><wp:extent cx="914400" cy="914400"/><wp:wrapNone/><wp:docPr id="511" name="Text Box 511"/><a:graphic {A}><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp><wps:cNvSpPr txBox="1"/><wps:spPr><a:prstGeom prst="rect"/></wps:spPr><wps:txbx><w:txbxContent><w:p><w:r><w:t>Boxed words</w:t></w:r></w:p></w:txbxContent></wps:txbx><wps:bodyPr/></wps:wsp></a:graphicData></a:graphic></wp:anchor></w:drawing>"#
    );
    let (doc, report) = aw_docx::read_docx(&with_runs(&[&text_box])).expect("read");
    assert!(
        report.has_unsupported_objects,
        "text in text boxes is not drawn yet"
    );
    let d = opaque_drawings(&doc);
    assert_eq!(d.len(), 1);
    assert!(!d[0].1.complete);
}
