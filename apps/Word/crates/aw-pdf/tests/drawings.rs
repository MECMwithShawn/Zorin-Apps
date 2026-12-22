//! Vector shapes and cropped pictures of drawings (`Item::Path`, `Item::Picture`) in PDF
//! export, checked by rendering the PDF with poppler.

mod common;

use std::io::Cursor;

use aw_layout::{Item, PathSeg, Rect, ShapePaint, ShapePath, ShapeStroke, StrokeCap, StrokeJoin};
use aw_model::StoryId;
use aw_pdf::{PdfOptions, export_pdf};
use common::*;
use image::{DynamicImage, ImageFormat, RgbImage};

fn shape(
    segs: Vec<PathSeg>,
    fill: Option<(u32, u8)>,
    stroke: Option<ShapeStroke>,
    even_odd: bool,
) -> Item {
    Item::Path(Box::new(ShapePath {
        segs,
        fill: fill.map(|(color, alpha)| ShapePaint { color, alpha }),
        even_odd,
        stroke,
        story: StoryId::Body,
        behind: false,
    }))
}

fn rect_segs(x: f32, y: f32, w: f32, h: f32) -> Vec<PathSeg> {
    vec![
        PathSeg::MoveTo(x, y),
        PathSeg::LineTo(x + w, y),
        PathSeg::LineTo(x + w, y + h),
        PathSeg::LineTo(x, y + h),
        PathSeg::Close,
    ]
}

/// A PNG whose left half is blue and right half red.
fn two_tone_png() -> Vec<u8> {
    let img = RgbImage::from_fn(20, 10, |x, _| {
        if x < 10 {
            image::Rgb([0, 0, 255])
        } else {
            image::Rgb([255, 0, 0])
        }
    });
    let mut out = Vec::new();
    DynamicImage::ImageRgb8(img)
        .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
        .expect("encode");
    out
}

#[test]
fn shapes_and_cropped_pictures_are_drawn() {
    let mut doc = doc();
    let png = add_image(&mut doc, two_tone_png(), "png");
    let mut ring = rect_segs(300.0, 100.0, 100.0, 100.0);
    ring.extend(rect_segs(330.0, 130.0, 40.0, 40.0));
    let items = vec![
        // Filled triangle with a curved side.
        shape(
            vec![
                PathSeg::MoveTo(100.0, 100.0),
                PathSeg::LineTo(200.0, 100.0),
                PathSeg::CubicTo(200.0, 150.0, 150.0, 200.0, 100.0, 200.0),
                PathSeg::Close,
            ],
            Some((0xFF0000, 255)),
            None,
            false,
        ),
        // Even-odd ring: the inner square is a hole.
        shape(ring, Some((0x00AA00, 255)), None, true),
        // Thick dashed stroke.
        shape(
            vec![PathSeg::MoveTo(100.0, 300.0), PathSeg::LineTo(400.0, 300.0)],
            None,
            Some(ShapeStroke {
                width: 6.0,
                paint: ShapePaint {
                    color: 0x0000FF,
                    alpha: 255,
                },
                dash: vec![30.0, 30.0],
                cap: StrokeCap::Butt,
                join: StrokeJoin::Miter,
            }),
            false,
        ),
        // Half-transparent black square.
        shape(
            rect_segs(100.0, 400.0, 50.0, 50.0),
            Some((0x000000, 128)),
            None,
            false,
        ),
        // Picture cropped to its right (red) half.
        Item::Picture {
            rect: Rect::new(200.0, 400.0, 200.0, 50.0),
            clip: Rect::new(300.0, 400.0, 100.0, 50.0),
            image: png,
            story: StoryId::Body,
            behind: false,
        },
        // Degenerate paths are skipped without failing the export.
        shape(Vec::new(), Some((0, 255)), None, false),
        shape(
            vec![PathSeg::LineTo(f32::NAN, 1.0)],
            Some((0, 255)),
            None,
            false,
        ),
        shape(
            vec![
                PathSeg::Close,
                PathSeg::CubicTo(1.0, 1.0, 2.0, 2.0, 3.0, 3.0),
            ],
            None,
            None,
            false,
        ),
    ];
    let layout = layout(vec![letter(0, items)]);
    for pdfa in [false, true] {
        let opts = PdfOptions {
            pdfa,
            ..PdfOptions::default()
        };
        let bytes = export_pdf(&layout, &doc, fonts(), &opts).expect("export");
        assert!(bytes.starts_with(b"%PDF-"));
        if pdfa {
            continue;
        }
        let path = write_pdf("drawings", &bytes);
        let Some(img) = render(&path, 1, 144) else {
            return;
        };
        let px = |x: f32, y: f32| pixel_at(&img, 144, x, y);
        // Triangle: inside near the straight corner, outside beyond the curve.
        assert!(
            near(px(110.0, 110.0), [255, 0, 0], 30),
            "{:?}",
            px(110.0, 110.0)
        );
        assert!(is_white(px(195.0, 195.0)), "{:?}", px(195.0, 195.0));
        // Ring and its hole.
        assert!(near(px(310.0, 110.0), [0, 170, 0], 30));
        assert!(
            is_white(px(350.0, 150.0)),
            "even-odd hole: {:?}",
            px(350.0, 150.0)
        );
        // Dashes: first dash drawn, first gap empty.
        assert!(
            near(px(115.0, 300.0), [0, 0, 255], 40),
            "{:?}",
            px(115.0, 300.0)
        );
        assert!(is_white(px(145.0, 300.0)), "{:?}", px(145.0, 300.0));
        // 50 % black over white is mid grey.
        let g = px(125.0, 425.0);
        assert!(g.iter().all(|&c| (100..160).contains(&c)), "{g:?}");
        // Cropped picture: only the red half shows, nothing left of the clip.
        assert!(
            near(px(350.0, 425.0), [255, 0, 0], 40),
            "{:?}",
            px(350.0, 425.0)
        );
        assert!(is_white(px(250.0, 425.0)), "{:?}", px(250.0, 425.0));
    }
}
