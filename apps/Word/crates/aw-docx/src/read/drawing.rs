//! DrawingML graphics (`wp:anchor` / `wp:inline` with pictures, shapes, groups and
//! canvases) read into an [`aw_model::Drawing`] for layout and painting.
//!
//! The drawing's XML is always kept verbatim as well (`InlineObject::Opaque::xml`) and is
//! what the writer writes, so nothing here affects round-tripping. Anything we cannot
//! draw marks the drawing incomplete (the open-file info bar then still mentions objects
//! that cannot be shown) or, for graphics we do not understand at all (charts, SmartArt,
//! ink, OLE, VML-only shapes), gives no drawing.

use aw_model::drawing::*;
use aw_model::{Emu, ImageId};

use crate::dom::Element;
use crate::ns::{self, NsId};
use crate::read::props::int;

/// The interned id of a namespace in `ns::KNOWN` (fixed at compile time).
const fn known(uri: &str) -> NsId {
    let mut i = 0;
    while i < ns::KNOWN.len() {
        if str_eq(ns::KNOWN[i].1, uri) {
            return NsId(i as u16);
        }
        i += 1;
    }
    panic!("namespace not in ns::KNOWN");
}

const fn str_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

const WPS: NsId = known(ns::WPS);
const WPG: NsId = known(ns::WPG);
const WPC: NsId = known(ns::WPC);

/// Deepest group nesting followed (the DOM bounds depth too; this keeps recursion small).
const MAX_GROUP_DEPTH: usize = 32;
/// Most shapes read from one drawing.
const MAX_SHAPES: usize = 10_000;

/// Resolves a relationship id (`r:embed`) to a picture of the document.
pub(crate) type ImageLookup<'a> = &'a mut dyn FnMut(&str) -> Option<ImageId>;

/// Read the drawing of an opaque run-level (or paragraph-level) element: a `w:drawing`,
/// or an `mc:AlternateContent` whose choice holds one. `None` when there is no DrawingML
/// graphic we understand.
pub(crate) fn read_drawing(el: &Element<'_>, images: ImageLookup<'_>) -> Option<Drawing> {
    if el.is(NsId::W, "drawing") {
        return drawing(el, images);
    }
    if el.is(NsId::MC, "AlternateContent") {
        for choice in el.elems().filter(|c| c.is(NsId::MC, "Choice")) {
            let found = choice.find(&|e: &Element<'_>| e.is(NsId::W, "drawing"));
            if let Some(dr) = found
                && let Some(d) = drawing(dr, images)
            {
                return Some(d);
            }
        }
        return None;
    }
    // A run (paragraph-level AlternateContent may wrap runs) holding a drawing.
    if el.is(NsId::W, "r") {
        let dr = el.child(NsId::W, "drawing")?;
        return drawing(dr, images);
    }
    None
}

struct Reader<'i, 'a> {
    images: &'i mut ImageLookup<'a>,
    complete: bool,
    shapes: usize,
}

fn drawing(dr: &Element<'_>, mut images: ImageLookup<'_>) -> Option<Drawing> {
    let frame = dr
        .elems()
        .find(|e| e.is(NsId::WP, "anchor") || e.is(NsId::WP, "inline"))?;
    let (cx, cy) = frame
        .child(NsId::WP, "extent")
        .map(|e| (emu_attr(e, "cx"), emu_attr(e, "cy")))
        .unwrap_or((0, 0));
    let effect = frame
        .child(NsId::WP, "effectExtent")
        .map(|e| ["l", "t", "r", "b"].map(|k| emu_attr(e, k).clamp(-MAX_EMU, MAX_EMU)))
        .unwrap_or([0; 4]);
    let hidden = frame
        .child(NsId::WP, "docPr")
        .and_then(|e| e.attr(NsId::NONE, "hidden"))
        .is_some_and(on);
    let placement = if frame.is(NsId::WP, "anchor") {
        Placement::Anchor(Box::new(anchor(frame)))
    } else {
        Placement::Inline
    };
    let data = frame
        .child(NsId::A, "graphic")?
        .child(NsId::A, "graphicData")?;
    let mut r = Reader {
        images: &mut images,
        complete: true,
        shapes: 0,
    };
    let (cx, cy) = (cx.clamp(0, MAX_EMU), cy.clamp(0, MAX_EMU));
    let root = graphic_data(&mut r, data, cx, cy)?;
    let complete = r.complete && root.drawable();
    Some(Drawing {
        placement,
        cx,
        cy,
        effect,
        hidden,
        root,
        complete,
    })
}

/// Largest size or offset accepted (about 20 m; Word's limit is far below).
const MAX_EMU: Emu = 914_400 * 1000;

fn emu_attr(e: &Element<'_>, k: &str) -> Emu {
    e.attr(NsId::NONE, k).and_then(int).unwrap_or(0)
}

fn on(v: &str) -> bool {
    matches!(v.trim(), "1" | "true" | "on")
}

fn flag(e: &Element<'_>, k: &str, default: bool) -> bool {
    e.attr(NsId::NONE, k).map_or(default, on)
}

fn anchor(a: &Element<'_>) -> Anchor {
    let simple_pos = flag(a, "simplePos", false)
        .then(|| a.child(NsId::WP, "simplePos"))
        .flatten()
        .map(|e| (emu_attr(e, "x"), emu_attr(e, "y")));
    let pos_of = |axis: &Element<'_>, pct: &str| -> PosSpec {
        for c in axis.elems() {
            if c.is(NsId::WP, "posOffset") {
                if let Some(v) = int(&c.text()) {
                    return PosSpec::Offset(v.clamp(-MAX_EMU, MAX_EMU));
                }
            } else if c.is(NsId::WP, "align") {
                let a = match c.text().trim() {
                    "center" => PosAlign::Center,
                    "right" | "bottom" => PosAlign::End,
                    "inside" => PosAlign::Inside,
                    "outside" => PosAlign::Outside,
                    _ => PosAlign::Start,
                };
                return PosSpec::Align(a);
            } else if c.is(NsId::WP14, pct)
                && let Some(v) = int(&c.text())
            {
                return PosSpec::Percent(v.clamp(-10_000_000, 10_000_000) as i32);
            }
        }
        PosSpec::Offset(0)
    };
    let horizontal = match a.child(NsId::WP, "positionH") {
        Some(h) => AxisPos {
            relative_from: match h.attr(NsId::NONE, "relativeFrom").unwrap_or("") {
                "page" => HRel::Page,
                "margin" => HRel::Margin,
                "character" => HRel::Character,
                "leftMargin" => HRel::LeftMargin,
                "rightMargin" => HRel::RightMargin,
                "insideMargin" => HRel::InsideMargin,
                "outsideMargin" => HRel::OutsideMargin,
                _ => HRel::Column,
            },
            pos: pos_of(h, "pctPosHOffset"),
        },
        None => AxisPos {
            relative_from: HRel::Column,
            pos: PosSpec::Offset(0),
        },
    };
    let vertical = match a.child(NsId::WP, "positionV") {
        Some(v) => AxisPos {
            relative_from: match v.attr(NsId::NONE, "relativeFrom").unwrap_or("") {
                "page" => VRel::Page,
                "margin" => VRel::Margin,
                "line" => VRel::Line,
                "topMargin" => VRel::TopMargin,
                "bottomMargin" => VRel::BottomMargin,
                "insideMargin" => VRel::InsideMargin,
                "outsideMargin" => VRel::OutsideMargin,
                _ => VRel::Paragraph,
            },
            pos: pos_of(v, "pctPosVOffset"),
        },
        None => AxisPos {
            relative_from: VRel::Paragraph,
            pos: PosSpec::Offset(0),
        },
    };
    let side = |e: &Element<'_>| match e.attr(NsId::NONE, "wrapText").unwrap_or("") {
        "left" => WrapSide::Left,
        "right" => WrapSide::Right,
        "largest" => WrapSide::Largest,
        _ => WrapSide::Both,
    };
    let mut wrap = Wrap::None;
    for c in a.elems() {
        if c.ns != NsId::WP {
            continue;
        }
        wrap = match c.local() {
            "wrapNone" => Wrap::None,
            "wrapTopAndBottom" => Wrap::TopAndBottom,
            "wrapSquare" => Wrap::Square(side(c)),
            "wrapTight" => Wrap::Tight(side(c)),
            "wrapThrough" => Wrap::Through(side(c)),
            _ => continue,
        };
        break;
    }
    let size_rel = |name: &str, pct: &str| -> Option<(SizeRel, i32)> {
        let e = a.child(NsId::WP14, name)?;
        let rel = match e.attr(NsId::NONE, "relativeFrom").unwrap_or("") {
            "page" => SizeRel::Page,
            "leftMargin" => SizeRel::LeftMargin,
            "rightMargin" => SizeRel::RightMargin,
            "insideMargin" => SizeRel::InsideMargin,
            "outsideMargin" => SizeRel::OutsideMargin,
            "topMargin" => SizeRel::TopMargin,
            "bottomMargin" => SizeRel::BottomMargin,
            _ => SizeRel::Margin,
        };
        let v = int(&e.child(NsId::WP14, pct)?.text())?;
        (v > 0).then_some((rel, v.min(100_000_000) as i32))
    };
    Anchor {
        simple_pos,
        horizontal,
        vertical,
        wrap,
        dist: ["distT", "distB", "distL", "distR"].map(|k| emu_attr(a, k).clamp(0, MAX_EMU)),
        behind_doc: flag(a, "behindDoc", false),
        layout_in_cell: flag(a, "layoutInCell", true),
        allow_overlap: flag(a, "allowOverlap", true),
        locked: flag(a, "locked", false),
        z: a.attr(NsId::NONE, "relativeHeight")
            .and_then(int)
            .unwrap_or(0)
            .clamp(0, i64::from(u32::MAX)) as u32,
        size_rel_h: size_rel("sizeRelH", "pctWidth"),
        size_rel_v: size_rel("sizeRelV", "pctHeight"),
    }
}

/// The root shape of `a:graphicData` (sized to the drawing's extent).
fn graphic_data(r: &mut Reader<'_, '_>, data: &Element<'_>, cx: Emu, cy: Emu) -> Option<Shape> {
    let frame = Xfrm {
        cx,
        cy,
        ..Xfrm::default()
    };
    for c in data.elems() {
        let shape = if c.is(NsId::PIC, "pic") {
            picture(r, c)
        } else if c.is(WPS, "wsp") {
            vector(r, c)
        } else if c.is(WPG, "wgp") {
            group(r, c, 0)
        } else if c.is(WPC, "wpc") {
            canvas(r, c, cx, cy)
        } else {
            continue;
        };
        let mut shape = shape;
        // The root fills the extent; keep its own rotation and flips.
        shape.xfrm = Xfrm {
            rot: shape.xfrm.rot,
            flip_h: shape.xfrm.flip_h,
            flip_v: shape.xfrm.flip_v,
            ..frame
        };
        return Some(shape);
    }
    None
}

fn xfrm(e: Option<&Element<'_>>) -> Xfrm {
    let Some(x) = e else {
        return Xfrm::default();
    };
    let off = x
        .child(NsId::A, "off")
        .map(|o| (emu_attr(o, "x"), emu_attr(o, "y")))
        .unwrap_or((0, 0));
    let ext = x
        .child(NsId::A, "ext")
        .map(|o| (emu_attr(o, "cx"), emu_attr(o, "cy")))
        .unwrap_or((0, 0));
    Xfrm {
        x: off.0.clamp(-MAX_EMU, MAX_EMU),
        y: off.1.clamp(-MAX_EMU, MAX_EMU),
        cx: ext.0.clamp(0, MAX_EMU),
        cy: ext.1.clamp(0, MAX_EMU),
        rot: x
            .attr(NsId::NONE, "rot")
            .and_then(int)
            .unwrap_or(0)
            .rem_euclid(21_600_000) as i32,
        flip_h: flag(x, "flipH", false),
        flip_v: flag(x, "flipV", false),
    }
}

/// Shape properties shared by pictures and vector shapes (`pic:spPr`, `wps:spPr`).
fn sp_pr(r: &mut Reader<'_, '_>, sp: Option<&Element<'_>>, shape: &mut Shape) {
    let Some(sp) = sp else {
        return;
    };
    shape.xfrm = xfrm(sp.child(NsId::A, "xfrm"));
    for c in sp.elems() {
        if c.is(NsId::A, "prstGeom") {
            let name = c.attr(NsId::NONE, "prst").unwrap_or("rect").to_owned();
            let adjust = c
                .child(NsId::A, "avLst")
                .map(|av| {
                    av.elems()
                        .filter(|g| g.is(NsId::A, "gd"))
                        .filter_map(|g| {
                            let n = g.attr(NsId::NONE, "name")?.to_owned();
                            let f = g.attr(NsId::NONE, "fmla")?;
                            let v = f.trim().strip_prefix("val")?.trim();
                            Some((n, int(v)?))
                        })
                        .collect()
                })
                .unwrap_or_default();
            shape.geometry = Geometry::Preset { name, adjust };
        } else if c.is(NsId::A, "custGeom") {
            shape.geometry = Geometry::Custom(cust_geom(c));
        } else if c.is(NsId::A, "ln") {
            shape.line = line(r, c);
        } else if let Some(f) = fill_of(r, c) {
            shape.fill = f;
        }
    }
}

fn cust_geom(c: &Element<'_>) -> CustomGeometry {
    let mut g = CustomGeometry::default();
    for list in ["avLst", "gdLst"] {
        if let Some(l) = c.child(NsId::A, list) {
            for gd in l.elems().filter(|e| e.is(NsId::A, "gd")) {
                if let (Some(n), Some(f)) =
                    (gd.attr(NsId::NONE, "name"), gd.attr(NsId::NONE, "fmla"))
                {
                    g.guides.push((n.to_owned(), f.to_owned()));
                }
            }
        }
    }
    let val = |s: Option<&str>| -> GeomVal {
        let s = s.unwrap_or("0").trim();
        match s.parse::<i64>() {
            Ok(v) => GeomVal::Lit(v),
            Err(_) => GeomVal::Guide(s.to_owned()),
        }
    };
    let pt = |e: Option<&Element<'_>>| -> (GeomVal, GeomVal) {
        match e {
            Some(p) => (val(p.attr(NsId::NONE, "x")), val(p.attr(NsId::NONE, "y"))),
            None => (GeomVal::Lit(0), GeomVal::Lit(0)),
        }
    };
    let Some(list) = c.child(NsId::A, "pathLst") else {
        return g;
    };
    for p in list.elems().filter(|e| e.is(NsId::A, "path")) {
        let mut cmds = Vec::new();
        for c in p.elems() {
            if c.ns != NsId::A {
                continue;
            }
            let pts: Vec<&Element<'_>> = c.elems().filter(|e| e.is(NsId::A, "pt")).collect();
            let cmd = match c.local() {
                "moveTo" => {
                    let (x, y) = pt(pts.first().copied());
                    PathCmd::MoveTo(x, y)
                }
                "lnTo" => {
                    let (x, y) = pt(pts.first().copied());
                    PathCmd::LineTo(x, y)
                }
                "quadBezTo" => {
                    let (x1, y1) = pt(pts.first().copied());
                    let (x2, y2) = pt(pts.get(1).copied());
                    PathCmd::QuadTo([x1, y1, x2, y2])
                }
                "cubicBezTo" => {
                    let (x1, y1) = pt(pts.first().copied());
                    let (x2, y2) = pt(pts.get(1).copied());
                    let (x3, y3) = pt(pts.get(2).copied());
                    PathCmd::CubicTo([x1, y1, x2, y2, x3, y3])
                }
                "arcTo" => PathCmd::ArcTo([
                    val(c.attr(NsId::NONE, "wR")),
                    val(c.attr(NsId::NONE, "hR")),
                    val(c.attr(NsId::NONE, "stAng")),
                    val(c.attr(NsId::NONE, "swAng")),
                ]),
                "close" => PathCmd::Close,
                _ => continue,
            };
            cmds.push(cmd);
        }
        let dim = |k: &str| {
            p.attr(NsId::NONE, k)
                .and_then(int)
                .unwrap_or(0)
                .clamp(0, MAX_EMU)
        };
        g.paths.push(GeomPath {
            w: dim("w"),
            h: dim("h"),
            fill: p.attr(NsId::NONE, "fill") != Some("none"),
            stroke: flag(p, "stroke", true),
            cmds,
        });
    }
    g
}

/// A fill element (`a:noFill`, `a:solidFill`, `a:gradFill`, `a:pattFill`, `a:blipFill`,
/// `a:grpFill`), or `None` when `c` is not one.
fn fill_of(r: &mut Reader<'_, '_>, c: &Element<'_>) -> Option<Fill> {
    if c.ns != NsId::A {
        return None;
    }
    Some(match c.local() {
        "noFill" => Fill::None,
        "solidFill" => match color_in(c) {
            Some(col) => Fill::Solid(col),
            None => Fill::None,
        },
        "gradFill" => {
            let stops: Vec<(i32, Color)> = c
                .child(NsId::A, "gsLst")
                .map(|l| {
                    l.elems()
                        .filter(|g| g.is(NsId::A, "gs"))
                        .filter_map(|g| {
                            let pos = g.attr(NsId::NONE, "pos").and_then(int).unwrap_or(0);
                            Some((pos.clamp(0, 100_000) as i32, color_in(g)?))
                        })
                        .collect()
                })
                .unwrap_or_default();
            if stops.is_empty() {
                Fill::None
            } else {
                Fill::Gradient(stops)
            }
        }
        "pattFill" => match c.child(NsId::A, "fgClr").and_then(color_in) {
            Some(col) => Fill::Solid(col),
            None => Fill::None,
        },
        "blipFill" => {
            // Picture fills of shapes are not drawn.
            r.complete = false;
            Fill::None
        }
        // Group fill: the group's fill; approximated by no fill.
        "grpFill" => Fill::None,
        _ => return None,
    })
}

fn color_in(e: &Element<'_>) -> Option<Color> {
    e.elems().find_map(color)
}

fn hex(v: &str) -> Option<u32> {
    let v = v.trim();
    (v.len() == 6)
        .then(|| u32::from_str_radix(v, 16).ok())
        .flatten()
}

/// A colour element (`a:srgbClr`, `a:schemeClr`, ...) with its transforms.
fn color(e: &Element<'_>) -> Option<Color> {
    if e.ns != NsId::A {
        return None;
    }
    let val = e.attr(NsId::NONE, "val");
    let pct_rgb = |k: &str| -> u32 {
        let v = e.attr(NsId::NONE, k).and_then(int).unwrap_or(0);
        // scRGB is linear; convert to sRGB.
        let lin = (v as f64 / 100_000.0).clamp(0.0, 1.0);
        let s = if lin <= 0.003_130_8 {
            lin * 12.92
        } else {
            1.055 * lin.powf(1.0 / 2.4) - 0.055
        };
        (s * 255.0).round().clamp(0.0, 255.0) as u32
    };
    let base = match e.local() {
        "srgbClr" => ColorBase::Rgb(hex(val?)?),
        "schemeClr" => match val? {
            "phClr" => ColorBase::Placeholder,
            v => ColorBase::Scheme(scheme_index(v)?),
        },
        "prstClr" => ColorBase::Rgb(preset_color(val?)),
        "sysClr" => ColorBase::Rgb(e.attr(NsId::NONE, "lastClr").and_then(hex).unwrap_or(
            match val {
                Some("window") | Some("btnHighlight") | Some("highlightText") => 0xFFFFFF,
                _ => 0x000000,
            },
        )),
        "scrgbClr" => ColorBase::Rgb((pct_rgb("r") << 16) | (pct_rgb("g") << 8) | pct_rgb("b")),
        "hslClr" => {
            let g = |k: &str| e.attr(NsId::NONE, k).and_then(int).unwrap_or(0) as f64;
            ColorBase::Rgb(hsl(
                (g("hue") / 60_000.0).rem_euclid(360.0),
                (g("sat") / 100_000.0).clamp(0.0, 1.0),
                (g("lum") / 100_000.0).clamp(0.0, 1.0),
            ))
        }
        _ => return None,
    };
    Some(Color {
        base,
        mods: mods(e),
    })
}

/// HSL (degrees, 0..1, 0..1) to RGB.
fn hsl(h: f64, s: f64, l: f64) -> u32 {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let hp = h / 60.0;
    let x = c * (1.0 - (hp.rem_euclid(2.0) - 1.0).abs());
    let (r, g, b) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = l - c / 2.0;
    let to = |v: f64| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u32;
    (to(r) << 16) | (to(g) << 8) | to(b)
}

fn mods(e: &Element<'_>) -> Vec<ColorMod> {
    let mut out = Vec::new();
    for m in e.elems().filter(|m| m.ns == NsId::A) {
        let v = m
            .attr(NsId::NONE, "val")
            .and_then(int)
            .unwrap_or(0)
            .clamp(-100_000_000, 100_000_000) as i32;
        out.push(match m.local() {
            "lumMod" => ColorMod::LumMod(v),
            "lumOff" => ColorMod::LumOff(v),
            "satMod" => ColorMod::SatMod(v),
            "satOff" => ColorMod::SatOff(v),
            "hueMod" => ColorMod::HueMod(v),
            "hueOff" => ColorMod::HueOff(v),
            "tint" => ColorMod::Tint(v),
            "shade" => ColorMod::Shade(v),
            "alpha" => ColorMod::Alpha(v),
            "alphaMod" => ColorMod::AlphaMod(v),
            "alphaOff" => ColorMod::AlphaOff(v),
            "comp" => ColorMod::Comp,
            "inv" => ColorMod::Inv,
            "gray" => ColorMod::Gray,
            _ => continue,
        });
    }
    out
}

fn line(r: &mut Reader<'_, '_>, ln: &Element<'_>) -> Line {
    let mut out = Line {
        present: true,
        width: ln
            .attr(NsId::NONE, "w")
            .and_then(int)
            .map(|w| w.clamp(0, 20_116_800)),
        cap: match ln.attr(NsId::NONE, "cap") {
            Some("rnd") => LineCap::Round,
            Some("sq") => LineCap::Square,
            _ => LineCap::Flat,
        },
        ..Line::default()
    };
    let arrow = |e: &Element<'_>| -> Option<Arrow> {
        let kind = match e.attr(NsId::NONE, "type")? {
            "triangle" => ArrowKind::Triangle,
            "stealth" => ArrowKind::Stealth,
            "diamond" => ArrowKind::Diamond,
            "oval" => ArrowKind::Oval,
            "arrow" => ArrowKind::Arrow,
            _ => return None,
        };
        let size = |k: &str| match e.attr(NsId::NONE, k) {
            Some("sm") => 0,
            Some("lg") => 2,
            _ => 1,
        };
        Some(Arrow {
            kind,
            width: size("w"),
            length: size("len"),
        })
    };
    for c in ln.elems() {
        if c.ns != NsId::A {
            continue;
        }
        match c.local() {
            "prstDash" => {
                let v = c.attr(NsId::NONE, "val").unwrap_or("solid");
                out.dash = if v == "solid" {
                    Dash::Solid
                } else {
                    Dash::Preset(v.to_owned())
                };
            }
            "custDash" => {
                let ds: Vec<(i32, i32)> = c
                    .elems()
                    .filter(|d| d.is(NsId::A, "ds"))
                    .take(64)
                    .map(|d| {
                        let g = |k: &str| {
                            d.attr(NsId::NONE, k)
                                .and_then(int)
                                .unwrap_or(0)
                                .clamp(0, 100_000_000) as i32
                        };
                        (g("d"), g("sp"))
                    })
                    .collect();
                out.dash = if ds.is_empty() {
                    Dash::Solid
                } else {
                    Dash::Custom(ds)
                };
            }
            "round" => out.join = LineJoin::Round,
            "bevel" => out.join = LineJoin::Bevel,
            "miter" => out.join = LineJoin::Miter,
            "headEnd" => out.head = arrow(c),
            "tailEnd" => out.tail = arrow(c),
            _ => {
                if let Some(f) = fill_of(r, c) {
                    out.fill = f;
                }
            }
        }
    }
    out
}

fn style(st: Option<&Element<'_>>) -> Option<ShapeStyle> {
    let st = st?;
    let reference = |name: &str| -> Option<(u32, Color)> {
        let e = st.child(NsId::A, name)?;
        let idx = e.attr(NsId::NONE, "idx").and_then(int).unwrap_or(0);
        Some((idx.clamp(0, 10_000) as u32, color_in(e)?))
    };
    Some(ShapeStyle {
        line: reference("lnRef"),
        fill: reference("fillRef"),
    })
}

fn count(r: &mut Reader<'_, '_>) -> bool {
    r.shapes += 1;
    if r.shapes > MAX_SHAPES {
        r.complete = false;
        return false;
    }
    true
}

fn picture(r: &mut Reader<'_, '_>, pic: &Element<'_>) -> Shape {
    count(r);
    let blip_fill = pic.child(NsId::PIC, "blipFill");
    let blip = blip_fill.and_then(|b| b.child(NsId::A, "blip"));
    let image = blip
        .and_then(|b| b.attr(NsId::R, "embed"))
        .and_then(|rid| (r.images)(rid));
    if image.is_none() {
        // A linked (external) picture or one whose part is missing.
        r.complete = false;
    }
    let crop = blip_fill
        .and_then(|b| b.child(NsId::A, "srcRect"))
        .map(|s| {
            ["l", "t", "r", "b"].map(|k| {
                s.attr(NsId::NONE, k)
                    .and_then(int)
                    .unwrap_or(0)
                    .clamp(-10_000_000, 99_000) as i32
            })
        })
        .unwrap_or([0; 4]);
    let mut shape = Shape::new(ShapeKind::Picture { image, crop }, Xfrm::default());
    sp_pr(r, pic.child(NsId::PIC, "spPr"), &mut shape);
    // A picture's frame has no fill of its own.
    if shape.fill == Fill::Unset {
        shape.fill = Fill::None;
    }
    shape
}

fn vector(r: &mut Reader<'_, '_>, wsp: &Element<'_>) -> Shape {
    count(r);
    let mut shape = Shape::new(ShapeKind::Vector, Xfrm::default());
    sp_pr(r, wsp.child(WPS, "spPr"), &mut shape);
    shape.style = style(wsp.child(WPS, "style"));
    shape.has_text = wsp.child(WPS, "txbx").is_some_and(|t| {
        t.find(&|e: &Element<'_>| e.is(NsId::W, "t") && !e.text().trim().is_empty())
            .is_some()
    }) || wsp.child(WPS, "linkedTxbx").is_some();
    shape
}

/// Children of a group-like element (`wpg:wgp`, `wpg:grpSp`, `wpc:wpc`).
fn children(r: &mut Reader<'_, '_>, g: &Element<'_>, depth: usize) -> Vec<Shape> {
    let mut out = Vec::new();
    for c in g.elems() {
        if r.shapes > MAX_SHAPES {
            r.complete = false;
            break;
        }
        if c.is(WPS, "wsp") {
            out.push(vector(r, c));
        } else if c.is(NsId::PIC, "pic") {
            out.push(picture(r, c));
        } else if c.is(WPG, "grpSp") {
            if depth >= MAX_GROUP_DEPTH {
                r.complete = false;
                continue;
            }
            out.push(group(r, c, depth + 1));
        } else if c.is(WPG, "grpSpPr")
            || c.is(WPG, "cNvGrpSpPr")
            || c.is(WPG, "cNvPr")
            || c.is(WPC, "bg")
            || c.is(WPC, "whole")
            || c.is(WPG, "extLst")
            || c.is(WPC, "extLst")
        {
            continue;
        } else if c.is(NsId::MC, "AlternateContent") {
            // A child with a newer form (e.g. ink): read the DrawingML choice if any.
            let inner = c
                .elems()
                .filter(|ch| ch.is(NsId::MC, "Choice"))
                .flat_map(|ch| ch.elems())
                .find(|e| e.is(WPS, "wsp") || e.is(NsId::PIC, "pic") || e.is(WPG, "grpSp"));
            match inner {
                Some(e) if e.is(WPS, "wsp") => out.push(vector(r, e)),
                Some(e) if e.is(NsId::PIC, "pic") => out.push(picture(r, e)),
                Some(e) if depth < MAX_GROUP_DEPTH => out.push(group(r, e, depth + 1)),
                _ => r.complete = false,
            }
        } else {
            // Charts (graphicFrame), ink (contentPart) and the like.
            r.complete = false;
        }
    }
    out
}

fn group(r: &mut Reader<'_, '_>, g: &Element<'_>, depth: usize) -> Shape {
    count(r);
    let pr = g.child(WPG, "grpSpPr");
    let xf = pr.and_then(|p| p.child(NsId::A, "xfrm"));
    let base = xfrm(xf);
    let ch_off = xf
        .and_then(|x| x.child(NsId::A, "chOff"))
        .map(|o| (emu_attr(o, "x"), emu_attr(o, "y")))
        .unwrap_or((base.x, base.y));
    let ch_ext = xf
        .and_then(|x| x.child(NsId::A, "chExt"))
        .map(|o| (emu_attr(o, "cx"), emu_attr(o, "cy")))
        .unwrap_or((base.cx, base.cy));
    let kids = children(r, g, depth);
    let mut shape = Shape::new(
        ShapeKind::Group {
            ch_off: (
                ch_off.0.clamp(-MAX_EMU, MAX_EMU),
                ch_off.1.clamp(-MAX_EMU, MAX_EMU),
            ),
            ch_ext: (ch_ext.0.clamp(0, MAX_EMU), ch_ext.1.clamp(0, MAX_EMU)),
            children: kids,
        },
        base,
    );
    shape.fill = Fill::None;
    shape
}

/// A drawing canvas: its shapes are in EMU from the canvas's top-left corner.
fn canvas(r: &mut Reader<'_, '_>, c: &Element<'_>, cx: Emu, cy: Emu) -> Shape {
    count(r);
    let mut kids = Vec::new();
    // Background and outline of the canvas itself.
    let mut bg = Shape::new(
        ShapeKind::Vector,
        Xfrm {
            cx,
            cy,
            ..Xfrm::default()
        },
    );
    bg.fill = Fill::None;
    if let Some(b) = c.child(WPC, "bg") {
        for f in b.elems() {
            if let Some(fill) = fill_of(r, f) {
                bg.fill = fill;
            }
        }
    }
    if let Some(w) = c.child(WPC, "whole")
        && let Some(ln) = w.child(NsId::A, "ln")
    {
        bg.line = line(r, ln);
    }
    if !bg.line.present {
        bg.line = Line {
            present: true,
            fill: Fill::None,
            ..Line::default()
        };
    }
    kids.push(bg);
    kids.extend(children(r, c, 0));
    let mut shape = Shape::new(
        ShapeKind::Group {
            ch_off: (0, 0),
            ch_ext: (cx, cy),
            children: kids,
        },
        Xfrm {
            cx,
            cy,
            ..Xfrm::default()
        },
    );
    shape.fill = Fill::None;
    shape
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dom;

    const NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture" xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape" xmlns:wpg="http://schemas.microsoft.com/office/word/2010/wordprocessingGroup" xmlns:wp14="http://schemas.microsoft.com/office/word/2010/wordprocessingDrawing" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#;

    fn read(xml: &str) -> Option<Drawing> {
        let src = format!("<w:root {NS}>{xml}</w:root>");
        let d = dom::parse(&src).expect("parse");
        let el = d.root.elems().next().expect("element");
        let mut lookup = |rid: &str| (rid == "rId5").then_some(ImageId(3));
        read_drawing(el, &mut lookup)
    }

    #[test]
    fn anchored_group_of_lines() {
        let d = read(
            r#"<w:drawing><wp:anchor distT="0" distB="0" distL="114300" distR="114300" simplePos="0" relativeHeight="251700000" behindDoc="0" locked="0" layoutInCell="1" allowOverlap="1"><wp:simplePos x="0" y="0"/><wp:positionH relativeFrom="page"><wp:posOffset>25400</wp:posOffset></wp:positionH><wp:positionV relativeFrom="page"><wp:posOffset>3000000</wp:posOffset></wp:positionV><wp:extent cx="6000000" cy="6000"/><wp:effectExtent l="0" t="0" r="0" b="0"/><wp:wrapNone/><wp:docPr id="1" name="Group 7"/><a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingGroup"><wpg:wgp><wpg:cNvGrpSpPr/><wpg:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="6000000" cy="6000"/><a:chOff x="1000" y="1500"/><a:chExt cx="10000" cy="10"/></a:xfrm></wpg:grpSpPr><wps:wsp><wps:cNvSpPr/><wps:spPr><a:xfrm><a:off x="1010" y="1505"/><a:ext cx="2000" cy="0"/></a:xfrm><a:custGeom><a:avLst/><a:gdLst/><a:rect l="0" t="0" r="r" b="b"/><a:pathLst><a:path w="2000"><a:moveTo><a:pt x="0" y="0"/></a:moveTo><a:lnTo><a:pt x="2000" y="0"/></a:lnTo></a:path></a:pathLst></a:custGeom><a:noFill/><a:ln w="6350"><a:solidFill><a:srgbClr val="5B7A99"/></a:solidFill><a:round/></a:ln></wps:spPr><wps:bodyPr/></wps:wsp></wpg:wgp></a:graphicData></a:graphic></wp:anchor></w:drawing>"#,
        )
        .expect("drawing");
        assert!(d.complete);
        let Placement::Anchor(a) = &d.placement else {
            panic!("anchor");
        };
        assert_eq!(a.horizontal.relative_from, HRel::Page);
        assert_eq!(a.horizontal.pos, PosSpec::Offset(25400));
        assert_eq!(a.vertical.pos, PosSpec::Offset(3000000));
        assert_eq!(a.wrap, Wrap::None);
        assert_eq!(a.z, 251700000);
        assert!(a.layout_in_cell && !a.behind_doc);
        assert_eq!((d.cx, d.cy), (6000000, 6000));
        let ShapeKind::Group {
            ch_off,
            ch_ext,
            children,
        } = &d.root.kind
        else {
            panic!("group");
        };
        assert_eq!((*ch_off, *ch_ext), ((1000, 1500), (10000, 10)));
        assert_eq!(children.len(), 1);
        let line = &children[0];
        assert_eq!(line.xfrm.x, 1010);
        assert_eq!(line.line.width, Some(6350));
        assert_eq!(line.line.fill, Fill::Solid(Color::rgb(0x5B7A99)));
        assert_eq!(line.fill, Fill::None);
    }

    #[test]
    fn alternate_content_prefers_the_choice_and_reads_pictures() {
        let d = read(
            r#"<mc:AlternateContent><mc:Choice Requires="wps"><w:drawing><wp:anchor behindDoc="1" relativeHeight="5" layoutInCell="1" allowOverlap="1" simplePos="0" locked="0" distT="0" distB="0" distL="0" distR="0"><wp:simplePos x="0" y="0"/><wp:positionH relativeFrom="column"><wp:align>right</wp:align></wp:positionH><wp:positionV relativeFrom="paragraph"><wp:posOffset>-152400</wp:posOffset></wp:positionV><wp:extent cx="200" cy="100"/><wp:wrapSquare wrapText="largest"/><wp:docPr id="2" name="P"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr/><pic:blipFill><a:blip r:embed="rId5"/><a:srcRect l="10000" r="5000"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm rot="5400000"><a:off x="0" y="0"/><a:ext cx="200" cy="100"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:anchor></w:drawing></mc:Choice><mc:Fallback><w:pict/></mc:Fallback></mc:AlternateContent>"#,
        )
        .expect("drawing");
        let Placement::Anchor(a) = &d.placement else {
            panic!("anchor");
        };
        assert!(a.behind_doc);
        assert_eq!(a.horizontal.pos, PosSpec::Align(PosAlign::End));
        assert_eq!(a.vertical.pos, PosSpec::Offset(-152400));
        assert_eq!(a.wrap, Wrap::Square(WrapSide::Largest));
        assert_eq!(
            d.root.kind,
            ShapeKind::Picture {
                image: Some(ImageId(3)),
                crop: [10000, 0, 5000, 0]
            }
        );
        assert_eq!(d.root.xfrm.rot, 5_400_000);
        assert!(d.complete);
    }

    #[test]
    fn shapes_with_styles_text_and_unknown_content() {
        let d = read(
            r#"<w:drawing><wp:inline><wp:extent cx="100" cy="100"/><wp:docPr id="3" name="S"/><a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp><wps:spPr><a:prstGeom prst="ellipse"/><a:ln><a:prstDash val="dash"/><a:tailEnd type="triangle" w="lg"/></a:ln></wps:spPr><wps:style><a:lnRef idx="2"><a:schemeClr val="accent1"><a:shade val="50000"/></a:schemeClr></a:lnRef><a:fillRef idx="1"><a:schemeClr val="accent1"/></a:fillRef><a:effectRef idx="0"><a:schemeClr val="accent1"/></a:effectRef><a:fontRef idx="minor"><a:schemeClr val="lt1"/></a:fontRef></wps:style><wps:txbx><w:txbxContent><w:p><w:r><w:t>Hello</w:t></w:r></w:p></w:txbxContent></wps:txbx><wps:bodyPr/></wps:wsp></a:graphicData></a:graphic></wp:inline></w:drawing>"#,
        )
        .expect("drawing");
        assert_eq!(d.placement, Placement::Inline);
        assert!(d.root.has_text);
        assert!(!d.complete, "text boxes are not drawn yet");
        let st = d.root.style.as_ref().expect("style");
        assert_eq!(st.line.as_ref().map(|l| l.0), Some(2));
        assert_eq!(d.root.line.dash, Dash::Preset("dash".into()));
        assert_eq!(d.root.line.tail.map(|a| a.width), Some(2));

        // Charts are not drawings we understand.
        assert!(
            read(r#"<w:drawing><wp:inline><wp:extent cx="1" cy="1"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart"/></a:graphic></wp:inline></w:drawing>"#)
                .is_none()
        );
        // Missing picture parts make the drawing incomplete, malformed numbers are ignored.
        let d = read(
            r#"<w:drawing><wp:anchor relativeHeight="x" simplePos="1"><wp:simplePos x="5" y="zz"/><wp:extent cx="-5" cy="99999999999999999999"/><a:graphic><a:graphicData><pic:pic><pic:blipFill><a:blip r:embed="rId9"/></pic:blipFill></pic:pic></a:graphicData></a:graphic></wp:anchor></w:drawing>"#,
        )
        .expect("drawing");
        assert!(!d.complete);
        assert_eq!(d.cx, 0);
        let Placement::Anchor(a) = &d.placement else {
            panic!("anchor");
        };
        assert_eq!(a.simple_pos, Some((5, 0)));
        assert_eq!(a.z, 0);
    }
}
