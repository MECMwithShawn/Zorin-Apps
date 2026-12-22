//! Ribbon and command icons: Fluent UI System Icons (and Axentra originals in the same
//! style) embedded by `build.rs`, parsed with `kurbo::BezPath::from_svg`, rasterised with
//! vello_cpu into white coverage textures and tinted per state when drawn
//! (research/GAPS.md §2.8).
//!
//! An icon has up to two layers: paths painted `currentColor` (tinted with the control's
//! text colour) and paths painted with the non-standard value `accent` (tinted with the
//! theme accent), which gives the Word-like blue highlights on page and table glyphs.

use std::collections::HashMap;

use eframe::egui::{self, Color32, ColorImage, Rect, TextureHandle, TextureOptions, pos2};
use vello_cpu::kurbo::{self, Affine, BezPath, Cap, Join, Stroke};

include!(concat!(env!("OUT_DIR"), "/icons.rs"));

/// Which layer a path paints into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    /// `currentColor` (or any explicit colour): the control's text colour.
    Base,
    /// `accent`: the theme accent.
    Accent,
}

/// Stroke parameters of one path.
#[derive(Clone, Debug, PartialEq)]
pub struct StrokeSpec {
    pub layer: Layer,
    pub width: f64,
    pub cap: Cap,
    pub join: Join,
    pub dashes: Vec<f64>,
}

/// One `<path>` element.
#[derive(Clone, Debug)]
pub struct IconPath {
    pub path: BezPath,
    pub fill: Option<Layer>,
    pub even_odd: bool,
    pub stroke: Option<StrokeSpec>,
    pub opacity: f32,
}

/// A parsed SVG icon.
#[derive(Clone, Debug)]
pub struct ParsedIcon {
    /// `viewBox` as (x, y, width, height).
    pub view_box: (f64, f64, f64, f64),
    pub paths: Vec<IconPath>,
}

impl ParsedIcon {
    /// Whether any path paints with the accent.
    pub fn has_accent(&self) -> bool {
        self.paths.iter().any(|p| {
            p.fill == Some(Layer::Accent)
                || p.stroke.as_ref().is_some_and(|s| s.layer == Layer::Accent)
        })
    }
}

/// Why an icon could not be parsed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IconError {
    NoViewBox,
    NoPaths,
    BadPath(String),
}

impl std::fmt::Display for IconError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoViewBox => f.write_str("missing or invalid viewBox"),
            Self::NoPaths => f.write_str("no <path> elements"),
            Self::BadPath(e) => write!(f, "invalid path data: {e}"),
        }
    }
}

/// The value of `name="..."` inside one tag.
fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = tag;
    loop {
        let idx = rest.find(name)?;
        let before = rest[..idx].chars().last();
        let after = &rest[idx + name.len()..];
        if before.is_none_or(|c| c.is_whitespace()) {
            let after = after.trim_start();
            if let Some(value) = after.strip_prefix('=') {
                let value = value.trim_start();
                let quote = value.chars().next()?;
                if quote == '"' || quote == '\'' {
                    let body = &value[1..];
                    let end = body.find(quote)?;
                    return Some(&body[..end]);
                }
            }
        }
        rest = &rest[idx + name.len()..];
    }
}

fn paint_layer(value: Option<&str>, default: Option<Layer>) -> Option<Layer> {
    match value.map(str::trim) {
        None => default,
        Some("none") | Some("transparent") => None,
        Some("accent") => Some(Layer::Accent),
        Some(_) => Some(Layer::Base),
    }
}

/// Parse the subset of SVG our icons use (see `assets/icons/README.md`).
pub fn parse(svg: &str) -> Result<ParsedIcon, IconError> {
    let svg_tag_start = svg.find("<svg").ok_or(IconError::NoViewBox)?;
    let svg_tag_end = svg[svg_tag_start..].find('>').ok_or(IconError::NoViewBox)? + svg_tag_start;
    let svg_tag = &svg[svg_tag_start..svg_tag_end];
    let nums: Vec<f64> = attr(svg_tag, "viewBox")
        .ok_or(IconError::NoViewBox)?
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|s| !s.is_empty())
        .map(str::parse)
        .collect::<Result<_, _>>()
        .map_err(|_| IconError::NoViewBox)?;
    let [x, y, w, h] = nums[..] else {
        return Err(IconError::NoViewBox);
    };
    if !(w > 0.0 && h > 0.0) {
        return Err(IconError::NoViewBox);
    }

    let mut paths = Vec::new();
    let mut rest = &svg[svg_tag_end..];
    while let Some(start) = rest.find("<path") {
        let tail = &rest[start..];
        let end = tail
            .find('>')
            .ok_or_else(|| IconError::BadPath("unterminated <path>".into()))?;
        let tag = &tail[..end];
        rest = &tail[end..];
        let Some(d) = attr(tag, "d") else { continue };
        let path = BezPath::from_svg(d).map_err(|e| IconError::BadPath(e.to_string()))?;
        let has_stroke = attr(tag, "stroke").is_some();
        // SVG's default fill is black (our base layer) unless a stroke-only path says none.
        let fill = paint_layer(attr(tag, "fill"), Some(Layer::Base));
        let stroke = paint_layer(attr(tag, "stroke"), None).map(|layer| StrokeSpec {
            layer,
            width: attr(tag, "stroke-width")
                .and_then(|v| v.trim().parse().ok())
                .filter(|w: &f64| *w > 0.0)
                .unwrap_or(1.0),
            cap: match attr(tag, "stroke-linecap").map(str::trim) {
                Some("round") => Cap::Round,
                Some("square") => Cap::Square,
                _ => Cap::Butt,
            },
            join: match attr(tag, "stroke-linejoin").map(str::trim) {
                Some("round") => Join::Round,
                Some("bevel") => Join::Bevel,
                _ => Join::Miter,
            },
            dashes: attr(tag, "stroke-dasharray")
                .map(|v| {
                    v.split(|c: char| c.is_whitespace() || c == ',')
                        .filter_map(|s| s.parse::<f64>().ok())
                        .filter(|d| *d >= 0.0)
                        .collect()
                })
                .unwrap_or_default(),
        });
        let fill = if has_stroke && attr(tag, "fill").is_none() {
            None
        } else {
            fill
        };
        let opacity = attr(tag, "opacity")
            .and_then(|v| v.trim().parse::<f32>().ok())
            .map_or(1.0, |o| o.clamp(0.0, 1.0));
        let even_odd = attr(tag, "fill-rule").is_some_and(|v| v.trim() == "evenodd");
        paths.push(IconPath {
            path,
            fill,
            even_odd,
            stroke,
            opacity,
        });
    }
    if paths.is_empty() {
        return Err(IconError::NoPaths);
    }
    Ok(ParsedIcon {
        view_box: (x, y, w, h),
        paths,
    })
}

/// Coverage bitmaps of one icon at one pixel size.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RasterIcon {
    pub size: u16,
    /// Alpha coverage of the base layer, row-major `size * size`.
    pub base: Vec<u8>,
    /// Alpha coverage of the accent layer, when the icon has one.
    pub accent: Option<Vec<u8>>,
}

fn render_layer(icon: &ParsedIcon, layer: Layer, px: u16) -> Vec<u8> {
    use vello_cpu::color::{AlphaColor, Srgb};
    let mut ctx = vello_cpu::RenderContext::new(px, px);
    let (vx, vy, vw, vh) = icon.view_box;
    let scale = f64::from(px) / vw.max(vh);
    let transform = Affine::scale(scale) * Affine::translate((-vx, -vy));
    ctx.set_transform(transform);
    for p in &icon.paths {
        let white = AlphaColor::<Srgb>::new([1.0, 1.0, 1.0, p.opacity]);
        if p.fill == Some(layer) {
            ctx.set_paint(white);
            ctx.set_fill_rule(if p.even_odd {
                vello_cpu::peniko::Fill::EvenOdd
            } else {
                vello_cpu::peniko::Fill::NonZero
            });
            ctx.fill_path(&p.path);
        }
        if let Some(s) = &p.stroke
            && s.layer == layer
        {
            let mut stroke = Stroke::new(s.width).with_caps(s.cap).with_join(s.join);
            if !s.dashes.is_empty() && s.dashes.iter().any(|d| *d > 0.0) {
                stroke = stroke.with_dashes(0.0, s.dashes.iter().copied());
            }
            ctx.set_paint(white);
            ctx.set_stroke(stroke);
            ctx.stroke_path(&p.path);
        }
    }
    let mut pixmap = vello_cpu::Pixmap::new(px, px);
    ctx.render(&mut pixmap, &mut vello_cpu::Resources::new());
    pixmap
        .data_as_u8_slice()
        .as_chunks::<4>()
        .0
        .iter()
        .map(|rgba| rgba[3])
        .collect()
}

/// Rasterise an icon to `px` × `px` pixels.
pub fn rasterize(icon: &ParsedIcon, px: u16) -> RasterIcon {
    let px = px.clamp(1, 512);
    let accent = icon
        .has_accent()
        .then(|| render_layer(icon, Layer::Accent, px));
    RasterIcon {
        size: px,
        base: render_layer(icon, Layer::Base, px),
        accent,
    }
}

fn coverage_image(size: u16, alpha: &[u8]) -> ColorImage {
    let pixels = alpha
        .iter()
        .map(|&a| Color32::from_rgba_premultiplied(a, a, a, a))
        .collect();
    ColorImage::new([usize::from(size), usize::from(size)], pixels)
}

/// Uploaded textures of one icon at one pixel size.
pub struct IconTextures {
    pub base: TextureHandle,
    pub accent: Option<TextureHandle>,
}

/// Rasterised icons, uploaded on first use and cached per (name, pixel size).
#[derive(Default)]
pub struct IconCache {
    parsed: HashMap<&'static str, Option<ParsedIcon>>,
    textures: HashMap<(&'static str, u16), Option<IconTextures>>,
}

impl IconCache {
    /// Look up a known icon name (returns the `'static` name from the embedded table).
    fn static_name(name: &str) -> Option<&'static str> {
        ICON_NAMES.binary_search(&name).ok().map(|i| ICON_NAMES[i])
    }

    fn parsed(&mut self, name: &'static str) -> Option<&ParsedIcon> {
        self.parsed
            .entry(name)
            .or_insert_with(|| match icon_svg(name).map(parse) {
                Some(Ok(icon)) => Some(icon),
                Some(Err(e)) => {
                    log::warn!("icon {name}: {e}");
                    None
                }
                None => None,
            })
            .as_ref()
    }

    /// Textures for `name` at `size` logical points (rendered at the screen's scale).
    pub fn textures(
        &mut self,
        ctx: &egui::Context,
        name: &str,
        size: f32,
    ) -> Option<&IconTextures> {
        let name = Self::static_name(name)?;
        let px = (size * ctx.pixels_per_point()).round().clamp(1.0, 512.0) as u16;
        if !self.textures.contains_key(&(name, px)) {
            let made = self
                .parsed(name)
                .map(|icon| rasterize(icon, px))
                .map(|raster| IconTextures {
                    base: ctx.load_texture(
                        format!("icon:{name}:{px}"),
                        coverage_image(px, &raster.base),
                        TextureOptions::LINEAR,
                    ),
                    accent: raster.accent.map(|a| {
                        ctx.load_texture(
                            format!("icon:{name}:{px}:accent"),
                            coverage_image(px, &a),
                            TextureOptions::LINEAR,
                        )
                    }),
                });
            self.textures.insert((name, px), made);
        }
        self.textures.get(&(name, px)).and_then(Option::as_ref)
    }

    /// Paint `name` centred in `rect` at `size` points. Returns false for unknown icons.
    pub fn paint(
        &mut self,
        ui: &egui::Ui,
        rect: Rect,
        name: &str,
        size: f32,
        tint: Color32,
        accent: Color32,
    ) -> bool {
        let ctx = ui.ctx().clone();
        let ppp = ctx.pixels_per_point();
        let Some(tex) = self.textures(&ctx, name, size) else {
            return false;
        };
        // Snap to the pixel grid so 1-unit strokes stay crisp.
        let px = (size * ppp).round() / ppp;
        let min = rect.center() - egui::vec2(px, px) / 2.0;
        let min = pos2((min.x * ppp).round() / ppp, (min.y * ppp).round() / ppp);
        let target = Rect::from_min_size(min, egui::vec2(px, px));
        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        let painter = ui.painter();
        painter.image(tex.base.id(), target, uv, tint);
        if let Some(a) = &tex.accent {
            painter.image(a.id(), target, uv, accent);
        }
        true
    }
}

/// Whether `name` is an embedded icon.
pub fn exists(name: &str) -> bool {
    ICON_NAMES.binary_search(&name).is_ok()
}

/// A path's bounding box (tests and layout helpers).
pub fn bounds(icon: &ParsedIcon) -> kurbo::Rect {
    use kurbo::Shape as _;
    icon.paths
        .iter()
        .map(|p| p.path.bounding_box())
        .reduce(|a, b| a.union(b))
        .unwrap_or(kurbo::Rect::ZERO)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_embedded_icon_parses_and_renders() {
        assert!(ICON_NAMES.len() > 100, "icons are embedded");
        assert!(
            ICON_NAMES.windows(2).all(|w| w[0] < w[1]),
            "names are sorted for binary search"
        );
        for name in ICON_NAMES {
            let svg = icon_svg(name).expect(name);
            let icon = parse(svg).unwrap_or_else(|e| panic!("{name}: {e}"));
            let b = bounds(&icon);
            assert!(
                b.x0 >= -0.5 && b.y0 >= -0.5 && b.x1 <= 20.5 && b.y1 <= 20.5,
                "{name} stays inside the 20-unit grid: {b:?}"
            );
            let r = rasterize(&icon, 20);
            let covered = r.base.iter().filter(|&&a| a > 32).count()
                + r.accent
                    .as_ref()
                    .map_or(0, |a| a.iter().filter(|&&v| v > 32).count());
            assert!(covered > 10, "{name} draws something ({covered} px)");
            assert!(covered < 400, "{name} is not a solid block ({covered} px)");
        }
    }

    #[test]
    fn attribute_parsing() {
        let tag =
            r#"<path d="M0 0H1" stroke-width="1.5" stroke="accent" fill="none" opacity=".35""#;
        assert_eq!(attr(tag, "d"), Some("M0 0H1"));
        assert_eq!(attr(tag, "stroke"), Some("accent"));
        assert_eq!(attr(tag, "stroke-width"), Some("1.5"));
        assert_eq!(
            attr(tag, "width"),
            None,
            "does not match inside stroke-width"
        );
        assert_eq!(attr(tag, "opacity"), Some(".35"));
    }

    #[test]
    fn fluent_fill_and_custom_stroke_layers() {
        let fluent = parse(icon_svg("text_bold").unwrap()).unwrap();
        assert_eq!(fluent.paths[0].fill, Some(Layer::Base));
        assert!(fluent.paths[0].stroke.is_none());
        assert!(!fluent.has_accent());
        let custom = parse(icon_svg("document_header").unwrap()).unwrap();
        assert!(custom.has_accent());
        assert_eq!(custom.paths[0].fill, None, "stroke-only path has no fill");
        assert_eq!(custom.paths[0].stroke.as_ref().unwrap().cap, Cap::Round);
    }

    #[test]
    fn malformed_svg_is_an_error_not_a_panic() {
        assert_eq!(
            parse("<svg><path d=\"M0 0\"/></svg>").unwrap_err(),
            IconError::NoViewBox
        );
        assert_eq!(
            parse("<svg viewBox=\"0 0 20 20\"></svg>").unwrap_err(),
            IconError::NoPaths
        );
        assert!(matches!(
            parse("<svg viewBox=\"0 0 20 20\"><path d=\"M0 0 Q\"/></svg>"),
            Err(IconError::BadPath(_))
        ));
        assert_eq!(
            parse("<svg viewBox=\"0 0 0 20\"><path d=\"M0 0\"/></svg>").unwrap_err(),
            IconError::NoViewBox
        );
        assert_eq!(parse("not svg").unwrap_err(), IconError::NoViewBox);
    }

    #[test]
    fn evenodd_is_honoured() {
        let svg = r#"<svg viewBox="0 0 20 20"><path fill-rule="evenodd" d="M2 2H18V18H2ZM6 6H14V14H6Z" fill="currentColor"/></svg>"#;
        let icon = parse(svg).unwrap();
        let r = rasterize(&icon, 20);
        assert_eq!(r.base[10 * 20 + 10], 0, "the hole stays empty");
        assert_eq!(r.base[3 * 20 + 3], 255);
    }

    /// `AW_ICON_SHEET=/path/sheet.png cargo test icon_contact_sheet -- --ignored` writes every
    /// icon at 16, 20 and 32 px into one PNG for visual review.
    #[test]
    #[ignore]
    fn icon_contact_sheet() {
        let Some(out) = std::env::var_os("AW_ICON_SHEET") else {
            return;
        };
        let cols = 6usize;
        let cell_w = 16 + 20 + 32 + 40 + 180;
        let cell_h = 40usize;
        let rows = ICON_NAMES.len().div_ceil(cols);
        let mut img = image::RgbaImage::from_pixel(
            (cols * cell_w) as u32,
            (rows * cell_h) as u32,
            image::Rgba([255, 255, 255, 255]),
        );
        for (i, name) in ICON_NAMES.iter().enumerate() {
            let icon = parse(icon_svg(name).unwrap()).unwrap();
            let (cx, cy) = ((i % cols) * cell_w, (i / cols) * cell_h);
            let mut x = cx + 4;
            for px in [16u16, 20, 32] {
                let r = rasterize(&icon, px);
                for yy in 0..px as usize {
                    for xx in 0..px as usize {
                        let a = r.base[yy * px as usize + xx] as u32;
                        let acc = r
                            .accent
                            .as_ref()
                            .map_or(0, |v| v[yy * px as usize + xx] as u32);
                        let blend =
                            |bg: u32, fg: u32, a: u32| ((bg * (255 - a) + fg * a) / 255) as u8;
                        let p = img.get_pixel_mut((x + xx) as u32, (cy + 4 + yy) as u32);
                        let base = [
                            blend(p[0] as u32, 0x1F, a),
                            blend(p[1] as u32, 0x23, a),
                            blend(p[2] as u32, 0x28, a),
                        ];
                        *p = image::Rgba([
                            blend(base[0] as u32, 0x2E, acc),
                            blend(base[1] as u32, 0x64, acc),
                            blend(base[2] as u32, 0xE6, acc),
                            255,
                        ]);
                    }
                }
                x += px as usize + 8;
            }
        }
        img.save(std::path::PathBuf::from(out)).unwrap();
    }
}
