//! Page marks from the original Page Layout tab: header & footer, watermark,
//! Bates numbering and background (axentra/core/stamping.py). Marks are placed
//! in displayed page space, so they read upright on rotated and cropped pages.
use crate::document::{Document, Operation};
use crate::editing::FONT_CHOICES;
use anyhow::{bail, ensure, Context, Result};
use mupdf::{
    pdf::{PdfDocument, PdfPage},
    shape::{PdfColor, Shape, TextOptions},
    Font, Matrix, MetadataName, Point, Rect,
};

/// Header/footer and Bates positions, in the original order.
pub const SLOTS: [&str; 6] = [
    "Top left",
    "Top center",
    "Top right",
    "Bottom left",
    "Bottom center",
    "Bottom right",
];
pub const TOKENS: [&str; 6] = ["page", "pages", "date", "time", "filename", "title"];

#[derive(Clone, Debug)]
pub struct TextStyle {
    /// A code from `FONT_CHOICES`, e.g. `helv`.
    pub font: String,
    pub size: f32,
    pub color: [f32; 3],
}
#[derive(Clone, Debug)]
pub struct HeaderFooter {
    /// Templates in `SLOTS` order; blank ones are skipped.
    pub slots: [String; 6],
    pub style: TextStyle,
    pub side_margin: f32,
    pub vertical_margin: f32,
    pub start_number: usize,
    pub pages: Vec<usize>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkPosition {
    Center,
    Top,
    Bottom,
}
#[derive(Clone, Debug)]
pub enum WatermarkSource {
    Text(String),
    Image(Vec<u8>),
}
#[derive(Clone, Debug)]
pub struct Watermark {
    pub source: WatermarkSource,
    pub style: TextStyle,
    /// Image width as a fraction of the page width.
    pub image_scale: f32,
    pub opacity: f32,
    /// Counter-clockwise degrees; images stay upright, as in the original.
    pub angle: f32,
    pub position: MarkPosition,
    pub behind: bool,
    pub pages: Vec<usize>,
}
#[derive(Clone, Debug)]
pub struct Bates {
    pub prefix: String,
    pub start: u64,
    pub digits: usize,
    pub suffix: String,
    /// Index into `SLOTS`.
    pub slot: usize,
    pub style: TextStyle,
    pub pages: Vec<usize>,
}
#[derive(Clone, Debug)]
pub struct Background {
    pub color: [f32; 3],
    pub opacity: f32,
    pub pages: Vec<usize>,
}
/// Values available to header and footer templates.
#[derive(Clone, Debug, Default)]
pub struct Tokens {
    pub page: usize,
    pub pages: usize,
    pub date: String,
    pub time: String,
    pub filename: String,
    pub title: String,
    pub bates: String,
}

pub fn expand_tokens(template: &str, t: &Tokens) -> String {
    template
        .replace("<<page>>", &t.page.to_string())
        .replace("<<pages>>", &t.pages.to_string())
        .replace("<<date>>", &t.date)
        .replace("<<time>>", &t.time)
        .replace("<<filename>>", &t.filename)
        .replace("<<title>>", &t.title)
        .replace("<<bates>>", &t.bates)
}
pub fn bates_label(prefix: &str, number: u64, digits: usize, suffix: &str) -> String {
    format!("{prefix}{number:0digits$}{suffix}")
}

/// Local date and time as `%Y-%m-%d` and `%H:%M`, like the original.
fn now() -> (String, String) {
    #[cfg(unix)]
    unsafe {
        let stamp = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        if !libc::localtime_r(&stamp, &mut tm).is_null() {
            return (
                format!("{:04}-{:02}-{:02}", tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday),
                format!("{:02}:{:02}", tm.tm_hour, tm.tm_min),
            );
        }
    }
    (String::new(), String::new())
}

fn base14(code: &str) -> Result<&'static str> {
    Ok(match code {
        "helv" => "Helvetica",
        "hebo" => "Helvetica-Bold",
        "heit" => "Helvetica-Oblique",
        "tiro" => "Times-Roman",
        "tibo" => "Times-Bold",
        "tiit" => "Times-Italic",
        "cour" => "Courier",
        "cobo" => "Courier-Bold",
        _ => bail!("Unknown font"),
    })
}
fn check_style(style: &TextStyle, sizes: std::ops::RangeInclusive<f32>) -> Result<Font> {
    ensure!(
        FONT_CHOICES.iter().any(|(_, code)| *code == style.font),
        "Unknown font"
    );
    ensure!(
        style.size.is_finite() && sizes.contains(&style.size),
        "Font size must be {}-{} pt",
        sizes.start(),
        sizes.end()
    );
    check_color(style.color)?;
    Ok(Font::new(base14(&style.font)?)?)
}
fn check_color(color: [f32; 3]) -> Result<()> {
    ensure!(
        color.iter().all(|c| c.is_finite() && (0.0..=1.0).contains(c)),
        "Invalid colour"
    );
    Ok(())
}
fn check_opacity(opacity: f32) -> Result<()> {
    ensure!(
        opacity.is_finite() && (0.05..=1.0).contains(&opacity),
        "Opacity must be 5-100 %"
    );
    Ok(())
}
/// The base-14 fonts cover Latin-1; never drop characters silently.
fn text_width(font: &Font, text: &str, size: f32) -> Result<f32> {
    ensure!(text.len() <= 4096, "Page mark text is too long");
    let mut width = 0.;
    for c in text.chars() {
        ensure!(
            !c.is_control(),
            "Page mark text must be a single line without control characters"
        );
        ensure!(
            (c as u32) <= 255,
            "{c:?} needs an embedded Unicode font, which page marks don't support yet"
        );
        let glyph = font.encode_character(c as i32)?;
        ensure!(
            glyph != 0 || c.is_whitespace(),
            "The selected font cannot display {c:?}"
        );
        width += font.advance_glyph(glyph)? * size;
    }
    Ok(width)
}

/// Row-vector product: apply `a`, then `b`.
fn mul(a: &Matrix, b: &Matrix) -> Matrix {
    Matrix::new(
        a.a * b.a + a.b * b.c,
        a.a * b.b + a.b * b.d,
        a.c * b.a + a.d * b.c,
        a.c * b.b + a.d * b.d,
        a.e * b.a + a.f * b.c + b.e,
        a.e * b.b + a.f * b.d + b.f,
    )
}
fn cm(m: &Matrix) -> String {
    format!("{} {} {} {} {} {} cm\n", m.a, m.b, m.c, m.d, m.e, m.f)
}
/// Displayed page geometry: its bounds and the matrix back to PDF space.
struct Display {
    bounds: Rect,
    to_pdf: Matrix,
}
impl Display {
    fn of(page: &PdfPage) -> Result<Self> {
        Ok(Self {
            bounds: page.bounds()?,
            to_pdf: page.ctm()?.invert().context("Invalid page transformation")?,
        })
    }
    fn width(&self) -> f32 {
        self.bounds.x1 - self.bounds.x0
    }
    fn height(&self) -> f32 {
        self.bounds.y1 - self.bounds.y0
    }
}

/// One line of text whose baseline starts at displayed (`x`, `y`), turned
/// `angle` degrees counter-clockwise as the reader sees it.
struct TextMark<'a> {
    text: &'a str,
    style: &'a TextStyle,
    opacity: Option<f32>,
    x: f32,
    y: f32,
    angle: f32,
}
fn draw_text(
    doc: &mut PdfDocument,
    page: &mut PdfPage,
    display: &Display,
    mark: &TextMark,
    overlay: bool,
) -> Result<()> {
    if mark.text.trim().is_empty() {
        return Ok(());
    }
    // Shape registers the font and opacity and encodes the text; its block is
    // upright at `anchor` in PDF space, and `cm` moves it to the mark.
    let b = &display.bounds;
    let anchor = Point::new((b.x0 + b.x1) / 2., (b.y0 + b.y1) / 2.);
    let [r, g, bl] = mark.style.color;
    let mut shape = Shape::new(page)?;
    shape.insert_text(
        anchor,
        mark.text,
        &TextOptions {
            fontname: mark.style.font.clone(),
            simple: true,
            fontsize: mark.style.size,
            fill: Some(PdfColor::rgb(r, g, bl)),
            fill_opacity: mark.opacity.filter(|o| *o < 1.),
            ..Default::default()
        },
    )?;
    let origin = anchor.mul_matrix(shape.ipctm());
    let block = shape.text_cont().to_owned();
    drop(shape);
    let (sin, cos) = mark.angle.to_radians().sin_cos();
    let glyphs_to_display = Matrix::new(cos, -sin, -sin, -cos, mark.x, mark.y);
    let placement = mul(
        &Matrix::new_translate(-origin.x, -origin.y),
        &mul(&glyphs_to_display, &display.to_pdf),
    );
    page.insert_contents(doc, format!("q\n{}{block}Q\n", cm(&placement)).as_bytes(), overlay)?;
    Ok(())
}
/// Baseline start of `width`-wide text in a header/footer slot (original `_place_text`).
fn slot_point(display: &Display, slot: usize, width: f32, size: f32, mx: f32, my: f32) -> Point {
    let (w, h) = (display.width(), display.height());
    let x = match slot % 3 {
        0 => mx,
        1 => (w - width) / 2.,
        _ => w - mx - width,
    };
    let y = if slot < 3 { my + size * 0.8 } else { h - my };
    Point::new(display.bounds.x0 + x, display.bounds.y0 + y)
}
/// Pages are validated once; marks never reach outside the selection.
fn check_pages(doc: &Document, pages: &[usize]) -> Result<()> {
    ensure!(!pages.is_empty(), "No pages selected");
    for &page in pages {
        doc.check_page(page)?;
    }
    Ok(())
}
fn check_margins(side: f32, vertical: f32) -> Result<()> {
    ensure!(
        [side, vertical]
            .iter()
            .all(|m| m.is_finite() && (0.0..=200.0).contains(m)),
        "Margins must be 0-200 pt"
    );
    Ok(())
}

impl Document {
    fn tokens(&self) -> Result<Tokens> {
        let (date, time) = now();
        Ok(Tokens {
            pages: self.page_count()?,
            date,
            time,
            filename: self
                .path()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "Untitled.pdf".into()),
            title: self.inner.metadata(MetadataName::Title).unwrap_or_default(),
            ..Tokens::default()
        })
    }
    pub fn add_header_footer(&mut self, options: &HeaderFooter) -> Result<()> {
        self.require(Operation::Modify)?;
        check_pages(self, &options.pages)?;
        let font = check_style(&options.style, 4.0..=72.0)?;
        check_margins(options.side_margin, options.vertical_margin)?;
        ensure!(
            (1..=100_000).contains(&options.start_number),
            "Start page number must be 1-100000"
        );
        let used: Vec<(usize, &str)> = options
            .slots
            .iter()
            .enumerate()
            .filter(|(_, t)| !t.trim().is_empty())
            .map(|(i, t)| (i, t.as_str()))
            .collect();
        ensure!(!used.is_empty(), "Enter header or footer text");
        let mut tokens = self.tokens()?;
        tokens.pages += options.start_number - 1;
        // Expand and measure every mark before changing anything.
        let mut planned = Vec::new();
        for &index in &options.pages {
            tokens.page = options.start_number + index;
            for &(slot, template) in &used {
                let text = expand_tokens(template, &tokens);
                let width = text_width(&font, &text, options.style.size)?;
                planned.push((index, slot, text, width));
            }
        }
        self.edit("Add header & footer", Operation::Modify, |doc| {
            let mut wrapped = Vec::new();
            for (index, slot, text, width) in &planned {
                let mut page = doc.load_pdf_page(*index as i32)?;
                if !wrapped.contains(index) {
                    page.wrap_contents(doc)?;
                    wrapped.push(*index);
                }
                let display = Display::of(&page)?;
                let at = slot_point(
                    &display,
                    *slot,
                    *width,
                    options.style.size,
                    options.side_margin,
                    options.vertical_margin,
                );
                let mark = TextMark { text, style: &options.style, opacity: None, x: at.x, y: at.y, angle: 0. };
                draw_text(doc, &mut page, &display, &mark, true)?;
            }
            Ok(())
        })
    }
    /// Returns the first and last label applied.
    pub fn add_bates_numbers(&mut self, options: &Bates) -> Result<(String, String)> {
        self.require(Operation::Modify)?;
        check_pages(self, &options.pages)?;
        let font = check_style(&options.style, 4.0..=48.0)?;
        ensure!(options.slot < SLOTS.len(), "Unknown position");
        ensure!((1..=15).contains(&options.digits), "Digits must be 1-15");
        ensure!(options.start <= 1_000_000_000, "Start number must be 0-1000000000");
        let labels: Vec<String> = (0..options.pages.len() as u64)
            .map(|i| bates_label(&options.prefix, options.start + i, options.digits, &options.suffix))
            .collect();
        let widths = labels
            .iter()
            .map(|l| text_width(&font, l, options.style.size))
            .collect::<Result<Vec<_>>>()?;
        self.edit("Bates numbering", Operation::Modify, |doc| {
            for ((&index, label), width) in options.pages.iter().zip(&labels).zip(&widths) {
                let mut page = doc.load_pdf_page(index as i32)?;
                page.wrap_contents(doc)?;
                let display = Display::of(&page)?;
                let at = slot_point(&display, options.slot, *width, options.style.size, 36., 24.);
                let mark = TextMark { text: label, style: &options.style, opacity: None, x: at.x, y: at.y, angle: 0. };
                draw_text(doc, &mut page, &display, &mark, true)?;
            }
            Ok(())
        })?;
        Ok((labels[0].clone(), labels[labels.len() - 1].clone()))
    }
    pub fn add_watermark(&mut self, options: &Watermark) -> Result<()> {
        self.require(Operation::Modify)?;
        check_pages(self, &options.pages)?;
        check_opacity(options.opacity)?;
        ensure!(
            options.angle.is_finite() && (-180.0..=180.0).contains(&options.angle),
            "Rotation must be -180° to 180°"
        );
        let center_y = |h: f32| match options.position {
            MarkPosition::Center => h / 2.,
            MarkPosition::Top => h * 0.18,
            MarkPosition::Bottom => h * 0.82,
        };
        match &options.source {
            WatermarkSource::Text(text) => {
                let font = check_style(&options.style, 6.0..=300.0)?;
                ensure!(!text.trim().is_empty(), "Enter watermark text");
                let width = text_width(&font, text, options.style.size)?;
                self.edit("Add watermark", Operation::Modify, |doc| {
                    for &index in &options.pages {
                        let mut page = doc.load_pdf_page(index as i32)?;
                        if !options.behind {
                            page.wrap_contents(doc)?;
                        }
                        let display = Display::of(&page)?;
                        let (sin, cos) = options.angle.to_radians().sin_cos();
                        // Centre the text on its baseline midpoint and half its cap height.
                        let (cx, cy) = (
                            display.bounds.x0 + display.width() / 2.,
                            display.bounds.y0 + center_y(display.height()),
                        );
                        let lift = options.style.size * 0.35;
                        let mark = TextMark {
                            text,
                            style: &options.style,
                            opacity: Some(options.opacity),
                            x: cx - width / 2. * cos + lift * sin,
                            y: cy + width / 2. * sin + lift * cos,
                            angle: options.angle,
                        };
                        draw_text(doc, &mut page, &display, &mark, !options.behind)?;
                    }
                    Ok(())
                })
            }
            WatermarkSource::Image(bytes) => {
                ensure!(
                    options.image_scale.is_finite() && (0.05..=1.0).contains(&options.image_scale),
                    "Image size must be 5-100 % of the page width"
                );
                let source = crate::images::image(bytes)?;
                let aspect = source.height() as f32 / source.width() as f32;
                self.edit("Add watermark", Operation::Modify, |doc| {
                    let object = doc.add_image(&source)?;
                    for &index in &options.pages {
                        let mut page = doc.load_pdf_page(index as i32)?;
                        let display = Display::of(&page)?;
                        let (pw, ph) = (display.width(), display.height());
                        let mut w = pw * options.image_scale;
                        let mut h = w * aspect;
                        if h > ph {
                            (w, h) = (ph / aspect, ph);
                        }
                        let x = display.bounds.x0 + (pw - w) / 2.;
                        let y = display.bounds.y0
                            + (center_y(ph) - h / 2.).clamp(0., ph - h);
                        let name = add_xobject(doc, &mut page, object.clone())?;
                        let opacity = page.register_ext_gstate(doc, None, Some(options.opacity).filter(|o| *o < 1.))?;
                        let placement = mul(&Matrix::new(w, 0., 0., -h, x, y + h), &display.to_pdf);
                        if !options.behind {
                            page.wrap_contents(doc)?;
                        }
                        let gs = opacity.map(|n| format!("{n} gs\n")).unwrap_or_default();
                        page.insert_contents(
                            doc,
                            format!("q\n{gs}{}/{name} Do\nQ\n", cm(&placement)).as_bytes(),
                            !options.behind,
                        )?;
                    }
                    Ok(())
                })
            }
        }
    }
    pub fn add_background(&mut self, options: &Background) -> Result<()> {
        self.require(Operation::Modify)?;
        check_pages(self, &options.pages)?;
        check_color(options.color)?;
        check_opacity(options.opacity)?;
        self.edit("Add background", Operation::Modify, |doc| {
            for &index in &options.pages {
                let mut page = doc.load_pdf_page(index as i32)?;
                let display = Display::of(&page)?;
                let r = display.bounds.transform(&display.to_pdf);
                let opacity = page.register_ext_gstate(doc, None, Some(options.opacity).filter(|o| *o < 1.))?;
                let gs = opacity.map(|n| format!("{n} gs\n")).unwrap_or_default();
                let [red, green, blue] = options.color;
                page.insert_contents(
                    doc,
                    format!(
                        "q\n{gs}{red} {green} {blue} rg\n{} {} {} {} re f\nQ\n",
                        r.x0,
                        r.y0,
                        r.x1 - r.x0,
                        r.y1 - r.y0
                    )
                    .as_bytes(),
                    false,
                )?;
            }
            Ok(())
        })
    }
}
/// Adds `object` under a fresh name in a page-owned copy of the page's
/// resources, so pages that share resources are not changed.
fn add_xobject(
    doc: &mut PdfDocument,
    page: &mut PdfPage,
    object: mupdf::pdf::PdfObject,
) -> Result<String> {
    let mut resources = page.resources()?.copy_dict()?;
    let mut objects = resources
        .get_dict("XObject")?
        .map(|o| o.copy_dict())
        .transpose()?
        .unwrap_or(doc.new_dict()?);
    let mut number = 0;
    let name = loop {
        let name = format!("AxentraMark{number}");
        if objects.get_dict(&*name)?.is_none() {
            break name;
        }
        number += 1;
        ensure!(number < 100_000, "Too many page resources");
    };
    objects.dict_put(&*name, object)?;
    resources.dict_put("XObject", objects)?;
    page.object().dict_put("Resources", resources)?;
    Ok(name)
}

#[derive(Clone, Copy, Debug)]
pub enum CropMode {
    /// Trim white margins down to the visible content, keeping `padding` points.
    Trim { padding: f32 },
    /// Remove fixed margins (points) from each displayed edge.
    Margins { left: f32, top: f32, right: f32, bottom: f32 },
}
/// The smallest crop allowed on either side, in points.
const MIN_CROP: f32 = 18.;

impl Document {
    /// Displayed rectangle of everything that isn't near-white, or `None` for a blank page.
    fn content_bounds(&self, index: usize) -> Result<Option<Rect>> {
        let bounds = self.page_bounds(index)?;
        let longest = (bounds.x1 - bounds.x0).max(bounds.y1 - bounds.y0);
        let scale = (2000. / longest).clamp(0.05, 2.);
        let pix = self.render_rgb(index, scale)?;
        let (w, h, n, stride) = (
            pix.width() as usize,
            pix.height() as usize,
            pix.n() as usize,
            pix.stride() as usize,
        );
        let samples = pix.samples();
        let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
        for y in 0..h {
            let row = &samples[y * stride..y * stride + w * n];
            for x in 0..w {
                if row[x * n..x * n + 3].iter().any(|&v| v < 245) {
                    x0 = x0.min(x);
                    x1 = x1.max(x + 1);
                    y0 = y0.min(y);
                    y1 = y1.max(y + 1);
                }
            }
        }
        if x0 == usize::MAX {
            return Ok(None);
        }
        Ok(Some(Rect::new(
            bounds.x0 + x0 as f32 / scale,
            bounds.y0 + y0 as f32 / scale,
            bounds.x0 + x1 as f32 / scale,
            bounds.y0 + y1 as f32 / scale,
        )))
    }
    /// Sets each selected page's crop box from its displayed page. Returns how
    /// many pages changed; blank pages are left alone when trimming.
    pub fn crop_pages(&mut self, pages: &[usize], mode: CropMode) -> Result<usize> {
        self.require(Operation::Modify)?;
        check_pages(self, pages)?;
        let mut planned = Vec::new();
        for &index in pages {
            let b = self.page_bounds(index)?;
            let rect = match mode {
                CropMode::Trim { padding } => {
                    ensure!(
                        padding.is_finite() && (0.0..=200.0).contains(&padding),
                        "Padding must be 0-200 pt"
                    );
                    let Some(c) = self.content_bounds(index)? else {
                        continue;
                    };
                    Rect::new(
                        (c.x0 - padding).max(b.x0),
                        (c.y0 - padding).max(b.y0),
                        (c.x1 + padding).min(b.x1),
                        (c.y1 + padding).min(b.y1),
                    )
                }
                CropMode::Margins { left, top, right, bottom } => {
                    ensure!(
                        [left, top, right, bottom]
                            .iter()
                            .all(|m| m.is_finite() && *m >= 0.),
                        "Margins must be 0 pt or more"
                    );
                    Rect::new(b.x0 + left, b.y0 + top, b.x1 - right, b.y1 - bottom)
                }
            };
            ensure!(
                rect.x1 - rect.x0 >= MIN_CROP && rect.y1 - rect.y0 >= MIN_CROP,
                "Page {} would be smaller than {MIN_CROP} pt; use smaller margins",
                index + 1
            );
            if rect != b {
                planned.push((index, rect));
            }
        }
        if planned.is_empty() {
            return Ok(0);
        }
        self.edit("Crop pages", Operation::Modify, |doc| {
            for (index, rect) in &planned {
                let page = doc.load_pdf_page(*index as i32)?;
                let display = Display::of(&page)?;
                let r = rect.transform(&display.to_pdf);
                let mut array = doc.new_array_with_capacity(4)?;
                for v in [r.x0.min(r.x1), r.y0.min(r.y1), r.x0.max(r.x1), r.y0.max(r.y1)] {
                    array.array_push(doc.new_real(v)?)?;
                }
                page.object().dict_put("CropBox", array)?;
            }
            Ok(())
        })?;
        Ok(planned.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::security::{SecurityMethod, SecuritySettings};
    use mupdf::{pdf::Permission, TextPageFlags};

    /// The original fixture: three 595×842 pages, the second rotated 90°.
    fn fixture() -> Document {
        let mut doc = Document::blank().unwrap();
        doc.add_blank_page(595., 842.).unwrap();
        doc.add_blank_page(595., 842.).unwrap();
        doc.rotate_page(1, 90).unwrap();
        doc
    }
    fn style(font: &str, size: f32) -> TextStyle {
        TextStyle { font: font.into(), size, color: [0.2, 0.2, 0.2] }
    }
    fn footer(template: &str, pages: Vec<usize>) -> HeaderFooter {
        let mut slots: [String; 6] = Default::default();
        slots[4] = template.into();
        HeaderFooter { slots, style: style("helv", 10.), side_margin: 36., vertical_margin: 24., start_number: 1, pages }
    }
    /// Displayed origins of the characters of `needle` on a page.
    fn origins(doc: &Document, index: usize, needle: &str) -> Vec<Point> {
        let page = doc.inner.load_page(index as i32).unwrap();
        let text = page.to_text_page(TextPageFlags::empty()).unwrap();
        let mut chars = Vec::new();
        for block in text.blocks() {
            for line in block.lines() {
                for ch in line.chars() {
                    chars.push((ch.char().unwrap_or('\0'), ch.origin()));
                }
            }
        }
        let wanted: Vec<char> = needle.chars().collect();
        chars
            .windows(wanted.len())
            .find(|w| w.iter().map(|(c, _)| *c).eq(wanted.iter().copied()))
            .map(|w| w.iter().map(|(_, p)| *p).collect())
            .unwrap_or_default()
    }
    fn pixel(doc: &Document, index: usize, x: usize, y: usize) -> [u8; 3] {
        let pix = doc.render_rgb(index, 1.).unwrap();
        let at = y * pix.stride() as usize + x * pix.n() as usize;
        pix.samples()[at..at + 3].try_into().unwrap()
    }

    #[test]
    fn tokens_expand_like_the_original() {
        let tokens = Tokens { page: 2, pages: 9, filename: "a.pdf".into(), ..Default::default() };
        assert_eq!(expand_tokens("<<page>>/<<pages>> <<filename>>", &tokens), "2/9 a.pdf");
        assert_eq!(bates_label("ABC", 7, 4, "-X"), "ABC0007-X");
    }
    #[test]
    fn footer_on_every_page_reads_upright_on_rotated_pages() {
        let mut doc = fixture();
        let before = doc.snapshot().unwrap();
        doc.add_header_footer(&footer("Page <<page>> of <<pages>>", vec![0, 1, 2])).unwrap();
        assert_eq!(doc.undo_label(), Some("Add header & footer"));
        for index in 0..3 {
            let wanted = format!("Page {} of 3", index + 1);
            assert!(doc.text(index).unwrap().contains(&wanted), "{wanted}");
            let points = origins(&doc, index, "of 3");
            assert_eq!(points.len(), 4);
            // Upright: left to right on one baseline, near the displayed bottom centre.
            assert!(points.windows(2).all(|p| p[1].x > p[0].x && (p[1].y - p[0].y).abs() < 0.5));
            let b = doc.page_bounds(index).unwrap();
            assert!((points[0].y - (b.y1 - 24.)).abs() < 1., "{index}: {points:?}");
            assert!((points[0].x - (b.x0 + b.x1) / 2.).abs() < 40.);
        }
        doc.undo().unwrap();
        assert_eq!(*doc.snapshot().unwrap(), *before);
    }
    #[test]
    fn header_slots_start_number_and_blank_templates() {
        let mut doc = fixture();
        let mut options = footer("", vec![1]);
        options.slots[0] = "Left <<page>>/<<pages>>".into();
        options.slots[2] = "Right".into();
        options.start_number = 10;
        doc.add_header_footer(&options).unwrap();
        assert!(doc.text(1).unwrap().contains("Left 11/12"));
        assert!(!doc.text(0).unwrap().contains("Left"));
        let left = origins(&doc, 1, "Left");
        let right = origins(&doc, 1, "Right");
        let b = doc.page_bounds(1).unwrap();
        assert!((left[0].x - (b.x0 + 36.)).abs() < 0.5);
        assert!(left[0].y < b.y0 + 40. && right[0].x > b.x1 - 80.);
        assert!(doc.add_header_footer(&footer("  ", vec![0])).is_err());
        assert!(doc.add_header_footer(&footer("Ω", vec![0])).is_err());
        assert!(doc.add_header_footer(&footer("x", vec![3])).is_err());
    }
    #[test]
    fn bates_numbers_are_sequential_over_the_selection() {
        let mut doc = fixture();
        let options = Bates {
            prefix: "ABC".into(),
            start: 7,
            digits: 4,
            suffix: String::new(),
            slot: 5,
            style: style("helv", 10.),
            pages: vec![0, 1, 2],
        };
        assert_eq!(doc.add_bates_numbers(&options).unwrap(), ("ABC0007".into(), "ABC0009".into()));
        assert!(doc.text(1).unwrap().contains("ABC0008"));
        assert_eq!(doc.undo_label(), Some("Bates numbering"));
    }
    #[test]
    fn text_and_image_watermarks() {
        let mut doc = fixture();
        let mut options = Watermark {
            source: WatermarkSource::Text("DRAFT".into()),
            style: style("hebo", 60.),
            image_scale: 0.5,
            opacity: 0.25,
            angle: 45.,
            position: MarkPosition::Center,
            behind: false,
            pages: vec![0, 1, 2],
        };
        doc.add_watermark(&options).unwrap();
        for index in 0..3 {
            assert!(doc.text(index).unwrap().contains("DRAFT"));
            // Diagonal and centred as displayed, rising left to right.
            let points = origins(&doc, index, "DRAFT");
            assert!(points.windows(2).all(|p| p[1].x > p[0].x && p[1].y < p[0].y), "{points:?}");
            let b = doc.page_bounds(index).unwrap();
            let mid = Point::new((points[0].x + points[4].x) / 2., (points[0].y + points[4].y) / 2.);
            assert!((mid.x - (b.x0 + b.x1) / 2.).abs() < 30. && (mid.y - (b.y0 + b.y1) / 2.).abs() < 40.);
        }
        assert_eq!(doc.undo_label(), Some("Add watermark"));
        // Coloured quadrants at half opacity, behind the content; the original
        // keeps images upright and ignores the angle.
        let quadrants = include_bytes!("../../tests/fixtures/images/quadrants.png");
        options.source = WatermarkSource::Image(quadrants.to_vec());
        options.opacity = 0.5;
        options.behind = true;
        doc.add_watermark(&options).unwrap();
        for index in 0..3 {
            let b = doc.page_bounds(index).unwrap();
            let (w, cx, cy) = (b.x1 - b.x0, (b.x0 + b.x1) / 2., (b.y0 + b.y1) / 2.);
            let inside = pixel(&doc, index, (cx - w * 0.15) as usize, (cy - w * 0.1) as usize);
            assert!(inside != [255, 255, 255] && inside.iter().all(|&v| v > 60), "page {index}: {inside:?}");
            assert_eq!(pixel(&doc, index, (cx - w * 0.3) as usize, (cy - w * 0.1) as usize), [255, 255, 255]);
            let page = doc.inner.load_pdf_page(index as i32).unwrap();
            let objects = page.resources().unwrap().get_dict("XObject").unwrap().unwrap();
            assert_eq!(objects.dict_len().unwrap(), 1);
        }
        options.opacity = 0.;
        assert!(doc.add_watermark(&options).is_err());
    }
    #[test]
    fn background_fills_behind_content() {
        let mut doc = fixture();
        doc.add_text(0, 72., 100., 24., "Visible").unwrap();
        doc.add_background(&Background { color: [1.0, 0.98, 0.9], opacity: 1., pages: vec![0, 1] }).unwrap();
        assert_ne!(pixel(&doc, 0, 1, 1), [255, 255, 255]);
        assert_ne!(pixel(&doc, 1, 1, 1), [255, 255, 255]);
        assert_eq!(pixel(&doc, 2, 1, 1), [255, 255, 255]);
        assert!(doc.text(0).unwrap().contains("Visible"));
        assert_eq!(doc.undo_label(), Some("Add background"));
    }
    #[test]
    fn trim_and_margin_crops_follow_the_displayed_page() {
        let mut doc = fixture();
        doc.rotate_page(1, -90).unwrap();
        doc.add_text(1, 200., 300., 24., "Trim").unwrap();
        doc.rotate_page(1, 90).unwrap();
        let before = doc.snapshot().unwrap();
        let content = doc.content_bounds(1).unwrap().unwrap();
        // Blank pages are left alone; the rotated page is trimmed around its text.
        assert_eq!(doc.crop_pages(&[0, 1], CropMode::Trim { padding: 6. }).unwrap(), 1);
        let b = doc.page_bounds(1).unwrap();
        assert!((b.x1 - b.x0 - (content.x1 - content.x0 + 12.)).abs() < 2., "{b:?} {content:?}");
        assert!((b.y1 - b.y0 - (content.y1 - content.y0 + 12.)).abs() < 2.);
        assert!(doc.text(1).unwrap().contains("Trim"));
        assert_eq!(doc.undo_label(), Some("Crop pages"));
        doc.undo().unwrap();
        assert_eq!(*doc.snapshot().unwrap(), *before);
        // Margins come off the edges as displayed (page 2 shows 842 × 595).
        let margins = CropMode::Margins { left: 10., top: 20., right: 30., bottom: 40. };
        assert_eq!(doc.crop_pages(&[1, 2], margins).unwrap(), 2);
        let b = doc.page_bounds(1).unwrap();
        assert!((b.x1 - b.x0 - 802.).abs() < 0.5 && (b.y1 - b.y0 - 535.).abs() < 0.5, "{b:?}");
        let b = doc.page_bounds(2).unwrap();
        assert!((b.x1 - b.x0 - 555.).abs() < 0.5 && (b.y1 - b.y0 - 782.).abs() < 0.5);
        let too_much = CropMode::Margins { left: 300., top: 0., right: 290., bottom: 0. };
        assert!(doc.crop_pages(&[2], too_much).is_err());
    }
    #[test]
    fn marks_and_crops_need_modify_permission() {
        let mut doc = fixture();
        doc.set_security(&SecuritySettings {
            method: SecurityMethod::Aes256,
            open_password: zeroize::Zeroizing::new("reader".into()),
            permissions_password: zeroize::Zeroizing::new("owner".into()),
            permissions: Permission::PRINT,
        })
        .unwrap();
        let mut reader = Document::from_bytes(&doc.snapshot().unwrap(), Some("reader")).unwrap();
        let before = reader.snapshot().unwrap();
        assert!(reader.add_header_footer(&footer("x", vec![0])).is_err());
        assert!(reader.add_background(&Background { color: [1., 1., 1.], opacity: 1., pages: vec![0] }).is_err());
        assert!(reader.crop_pages(&[0], CropMode::Margins { left: 5., top: 5., right: 5., bottom: 5. }).is_err());
        assert_eq!(*reader.snapshot().unwrap(), *before);
    }
}
