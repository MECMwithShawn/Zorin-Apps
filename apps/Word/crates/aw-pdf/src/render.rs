//! The export driver: page selection, krilla document assembly, fallbacks on failure.

use std::any::Any;
use std::ops::Range;
use std::panic::{AssertUnwindSafe, catch_unwind};

use aw_layout::{LayoutDoc, Page};
use aw_model::{Document, twips_to_pt};
use aw_text::FontSystem;
use krilla::configure::{Archival, ConfigurationBuilder, PdfVersion, ValidationError, Validator};
use krilla::error::KrillaError;
use krilla::geom::Size;
use krilla::page::PageSettings;
use krilla::{Document as KrillaDocument, SerializeSettings};

use crate::fonts::FontCache;
use crate::images::ImageCache;
use crate::links::{LinkSpec, Links};
use crate::meta::Info;
use crate::paint::Painter;
use crate::{PdfError, PdfOptions, outline};

/// Each failed attempt switches the resources krilla rejected to a fallback (outlined
/// font, re-encoded image, placeholder) and tries again. Every retry changes at least one
/// resource one step down a finite chain, so the loop ends by itself; this is only a
/// safety net.
const MAX_ATTEMPTS: usize = 1024;
/// PDF page boxes are limited to 14400 units (200 in) by common readers.
const MAX_PAGE_PT: f32 = 14_400.0;
const MIN_PAGE_PT: f32 = 3.0;
const LETTER: (f32, f32) = (612.0, 792.0);

pub(crate) fn export(
    layout: &LayoutDoc,
    doc: &Document,
    fonts: &FontSystem,
    opts: &PdfOptions,
) -> Result<Vec<u8>, PdfError> {
    let exported = select_pages(layout.pages.len(), opts.pages)?;
    let info = Info::new(doc, opts);
    let bookmarks = if opts.bookmarks {
        outline::tree(&layout.headings, &exported)
    } else {
        Vec::new()
    };
    let links: Vec<Vec<LinkSpec>> = {
        let mut builder = Links::new(layout, doc, fonts, exported.clone());
        layout.pages[exported.clone()]
            .iter()
            .map(|p| builder.page_links(p))
            .collect()
    };
    let blank = blank_page(doc);
    let pages: Vec<&Page> = if exported.is_empty() {
        // A layout without pages still exports one empty page of the document's size.
        vec![&blank]
    } else {
        layout.pages[exported].iter().collect()
    };
    let job = Job {
        pages: &pages,
        links: &links,
        bookmarks: &bookmarks,
        info: &info,
        settings: settings(opts.pdfa)?,
        pdfa: opts.pdfa,
    };

    let mut font_cache = FontCache::new(fonts);
    let mut image_cache = ImageCache::new(&doc.images, opts.pdfa);
    for _ in 0..MAX_ATTEMPTS {
        let attempt = catch_unwind(AssertUnwindSafe(|| {
            job.render(&mut font_cache, &mut image_cache)
        }));
        let error = match attempt {
            Ok(Ok(bytes)) => return Ok(bytes),
            Ok(Err(Failure::Krilla(error))) => error,
            Ok(Err(Failure::Panic(message))) => return Err(internal_error(&message)),
            Err(panic) => return Err(internal_error(&panic_message(&*panic))),
        };
        if !recover(&error, &mut font_cache, &mut image_cache) {
            return Err(PdfError(describe(&error)));
        }
    }
    Err(PdfError("too many unembeddable fonts or images".into()))
}

fn internal_error(message: &str) -> PdfError {
    PdfError(format!("internal error: {message}"))
}

/// Why one export attempt failed.
#[derive(Debug)]
enum Failure {
    /// krilla rejected the document (a resource or a PDF/A rule); maybe recoverable.
    Krilla(KrillaError),
    /// krilla panicked while a page was being drawn.
    Panic(String),
}

/// The absolute page indices to export. An empty layout gives an empty range (one blank
/// page is written). A range starting after the last page, or reversed, is an error; its
/// end is clamped to the last page.
pub(crate) fn select_pages(
    count: usize,
    range: Option<(usize, usize)>,
) -> Result<Range<usize>, PdfError> {
    match range {
        _ if count == 0 => Ok(0..0),
        None => Ok(0..count),
        Some((start, end)) if start > end => Err(PdfError(format!(
            "invalid page range {}-{}",
            start.saturating_add(1),
            end.saturating_add(1)
        ))),
        Some((start, _)) if start >= count => Err(PdfError(format!(
            "page {} does not exist (the document has {count} page{})",
            start.saturating_add(1),
            if count == 1 { "" } else { "s" }
        ))),
        Some((start, end)) => Ok(start..end.min(count - 1) + 1),
    }
}

struct Job<'a> {
    pages: &'a [&'a Page],
    links: &'a [Vec<LinkSpec>],
    bookmarks: &'a [outline::Node],
    info: &'a Info,
    settings: SerializeSettings,
    pdfa: bool,
}

impl Job<'_> {
    fn render(
        &self,
        fonts: &mut FontCache<'_>,
        images: &mut ImageCache<'_>,
    ) -> Result<Vec<u8>, Failure> {
        let mut document = KrillaDocument::new_with(self.settings.clone());
        let mut painter = Painter::new(fonts, images, self.pdfa);
        for (index, page) in self.pages.iter().enumerate() {
            let mut out =
                document.start_page_with(PageSettings::new(page_size(page.width, page.height)));
            {
                let mut surface = out.surface();
                let painted = catch_unwind(AssertUnwindSafe(|| {
                    for item in &page.items {
                        painter.paint(&mut surface, item);
                    }
                }));
                if let Err(panic) = painted {
                    // A panic inside krilla can leave a transform pushed or marked content
                    // open, and `Surface::drop` asserts on both: dropping it now (or during
                    // unwinding) would abort the process. Leak this page's surface instead;
                    // the page and document are dropped normally.
                    std::mem::forget(surface);
                    return Err(Failure::Panic(panic_message(&*panic)));
                }
                surface.finish();
            }
            for link in self.links.get(index).into_iter().flatten() {
                if let Some(annotation) = link.annotation() {
                    out.add_annotation(annotation);
                }
            }
            out.finish();
        }
        if let Some(outline) = outline::outline(self.bookmarks) {
            document.set_outline(outline);
        }
        document.set_metadata(self.info.metadata());
        document.finish().map_err(Failure::Krilla)
    }
}

fn settings(pdfa: bool) -> Result<SerializeSettings, PdfError> {
    let builder = if pdfa {
        ConfigurationBuilder::new().set_validator(Validator::A(Archival::A2_B))
    } else {
        ConfigurationBuilder::new().with_version(PdfVersion::Pdf17)
    };
    let configuration = builder
        .finish()
        .map_err(|e| PdfError(format!("PDF configuration: {e:?}")))?;
    Ok(SerializeSettings {
        configuration,
        // No structure tree is written (yet): do not claim a tagged PDF.
        enable_tagging: false,
        ..SerializeSettings::default()
    })
}

/// A usable page size: finite, between 3 pt and 200 in; garbage becomes Letter.
fn page_size(width: f32, height: f32) -> Size {
    let sane = |v: f32| v.is_finite() && v > 0.0;
    let (w, h) = if sane(width) && sane(height) {
        (
            width.clamp(MIN_PAGE_PT, MAX_PAGE_PT),
            height.clamp(MIN_PAGE_PT, MAX_PAGE_PT),
        )
    } else {
        LETTER
    };
    Size::from_wh(w, h)
        .unwrap_or_else(|| Size::from_wh(LETTER.0, LETTER.1).expect("Letter is a valid size"))
}

/// One empty page sized like the document's last section.
fn blank_page(doc: &Document) -> Page {
    let s = &doc.final_section;
    let (width, height) = (twips_to_pt(s.page_width), twips_to_pt(s.page_height));
    let size = page_size(width, height);
    Page {
        index: 0,
        width: size.width(),
        height: size.height(),
        section: 0,
        number: 1,
        number_text: "1".into(),
        body: Default::default(),
        header: Default::default(),
        footer: Default::default(),
        items: Vec::new(),
        lines: Vec::new(),
        objects: Vec::new(),
        cells: Vec::new(),
    }
}

/// Switch whatever krilla rejected to a fallback. Returns false when nothing could be
/// changed (the error is final).
fn recover(error: &KrillaError, fonts: &mut FontCache<'_>, images: &mut ImageCache<'_>) -> bool {
    match error {
        KrillaError::Font(font, _) => fonts.force_outline(font),
        KrillaError::Image(image, _, _) | KrillaError::SixteenBitImage(image, _) => {
            images.downgrade(image)
        }
        KrillaError::Validation(errors) => {
            let mut changed = false;
            for (error, _) in errors {
                changed |= match error {
                    ValidationError::RestrictedLicense(font)
                    | ValidationError::ContainsNotDefGlyph(font, _, _)
                    | ValidationError::NoCodepointMapping(font, _, _)
                    | ValidationError::InvalidCodepointMapping(font, _, _, _)
                    | ValidationError::UnicodePrivateArea(font, _, _, _) => {
                        fonts.force_outline(font)
                    }
                    ValidationError::MissingCMYKProfile => images.rasterize_jpegs(),
                    _ => false,
                };
            }
            changed
        }
        _ => false,
    }
}

fn describe(error: &KrillaError) -> String {
    match error {
        KrillaError::Validation(errors) => {
            let mut list: Vec<String> = errors.iter().map(|(e, _)| validation_name(e)).collect();
            list.sort();
            list.dedup();
            format!("PDF/A validation failed: {}", list.join(", "))
        }
        other => other.to_string(),
    }
}

fn validation_name(error: &ValidationError) -> String {
    let full = format!("{error:?}");
    // The variant name without its payload (fonts, locations).
    full.split(['(', ' ', '{'])
        .next()
        .unwrap_or(&full)
        .to_owned()
}

fn panic_message(payload: &(dyn Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown panic".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_selection() {
        assert_eq!(select_pages(3, None).unwrap(), 0..3);
        assert_eq!(select_pages(3, Some((1, 1))).unwrap(), 1..2);
        assert_eq!(select_pages(3, Some((1, 99))).unwrap(), 1..3);
        assert_eq!(select_pages(3, Some((0, usize::MAX))).unwrap(), 0..3);
        assert!(select_pages(3, Some((2, 1))).is_err());
        assert!(select_pages(3, Some((3, 5))).is_err());
        assert!(select_pages(3, Some((usize::MAX, usize::MAX))).is_err());
        assert_eq!(select_pages(0, Some((4, 9))).unwrap(), 0..0);
        assert_eq!(select_pages(0, None).unwrap(), 0..0);
        let msg = select_pages(1, Some((1, 1))).unwrap_err().to_string();
        assert!(
            msg.contains("page 2 does not exist (the document has 1 page)"),
            "{msg}"
        );
    }

    #[test]
    fn page_sizes_are_sanitised() {
        let s = page_size(612.0, 792.0);
        assert_eq!((s.width(), s.height()), (612.0, 792.0));
        let s = page_size(0.0, 792.0);
        assert_eq!((s.width(), s.height()), LETTER);
        let s = page_size(f32::NAN, f32::INFINITY);
        assert_eq!((s.width(), s.height()), LETTER);
        let s = page_size(1.0e9, 1.0);
        assert_eq!((s.width(), s.height()), (MAX_PAGE_PT, MIN_PAGE_PT));
    }

    #[test]
    fn blank_page_uses_the_section_size() {
        let doc = aw_model::testing::doc_with_paragraphs(&["x"]);
        let page = blank_page(&doc);
        let expect = twips_to_pt(doc.final_section.page_width);
        assert!((page.width - expect).abs() < 0.01);
    }

    #[test]
    fn validation_names_are_short() {
        assert_eq!(
            validation_name(&ValidationError::MissingDocumentDate),
            "MissingDocumentDate"
        );
        assert_eq!(
            validation_name(&ValidationError::ImageInterpolation(None)),
            "ImageInterpolation"
        );
        let e = KrillaError::Validation(vec![]);
        assert_eq!(describe(&e), "PDF/A validation failed: ");
    }

    #[test]
    fn font_errors_switch_the_font_to_outlines() {
        let fs = FontSystem::new();
        let face = fs.resolve("Carlito", false, false);
        if fs.face_info(face).family != "Carlito" {
            eprintln!("skipping: Carlito is not installed");
            return;
        }
        let doc = aw_model::testing::doc_with_paragraphs(&["x"]);
        let mut fonts = FontCache::new(&fs);
        let mut images = ImageCache::new(&doc.images, false);
        let font = fonts.get(face).unwrap().font.clone();
        let error = KrillaError::Font(font.clone(), "subsetting failed".into());
        assert!(recover(&error, &mut fonts, &mut images));
        assert!(fonts.get(face).unwrap().outlined);
        assert!(
            !recover(&error, &mut fonts, &mut images),
            "no progress the second time"
        );
        let validation = KrillaError::Validation(vec![]);
        assert!(!recover(&validation, &mut fonts, &mut images));

        // An outlined font is drawn as paths: no embedded font program.
        let shaped = fs.shape(face, 12.0, "Outlined", &aw_text::ShapeFeatures::default());
        let mut pen = 0.0;
        let glyphs = shaped
            .iter()
            .map(|g| {
                let p = aw_layout::PlacedGlyph {
                    gid: g.gid,
                    x: pen,
                    y: 0.0,
                    advance: g.x_advance,
                    text_start: g.cluster,
                    text_end: g.cluster + 1,
                };
                pen += g.x_advance;
                p
            })
            .collect();
        let mut run = aw_layout::GlyphRun {
            face,
            size: 12.0,
            color: 0x2E64E6,
            origin: (72.0, 72.0),
            glyphs,
            text: "Outlined".into(),
            synthetic_bold: true,
            synthetic_italic: true,
            link: None,
            story: aw_model::StoryId::Body,
        };
        let mut page = blank_page(&doc);
        page.items.push(aw_layout::Item::Glyphs(run.clone()));
        run.synthetic_bold = false;
        run.origin.1 = 100.0;
        page.items.push(aw_layout::Item::Glyphs(run));
        let pages = [&page];
        let info = Info::default();
        let job = Job {
            pages: &pages,
            links: &[],
            bookmarks: &[],
            info: &info,
            settings: settings(false).unwrap(),
            pdfa: false,
        };
        let bytes = job.render(&mut fonts, &mut images).expect("render");
        assert!(bytes.starts_with(b"%PDF-"));
        let has = |needle: &[u8]| bytes.windows(needle.len()).any(|w| w == needle);
        assert!(!has(b"/FontFile"), "outlined text embeds no font");
    }

    #[test]
    fn a_panic_while_painting_is_an_error_not_an_abort() {
        use std::io::Cursor;

        let mut doc = aw_model::testing::doc_with_paragraphs(&["x"]);
        let mut png = Vec::new();
        image::DynamicImage::ImageRgb8(image::RgbImage::new(4, 4))
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let id = std::sync::Arc::make_mut(&mut doc.images).add(png.into(), "png");
        let mut page = blank_page(&doc);
        page.items.push(aw_layout::Item::Image {
            rect: aw_layout::Rect::new(72.0, 72.0, 40.0, 40.0),
            image: id,
        });
        let layout = LayoutDoc {
            pages: vec![page],
            headings: Vec::new(),
        };
        let fonts = FontSystem::with_font_dirs(&[]);
        crate::paint::PANIC_WHILE_TRANSFORMED.with(|p| p.set(true));
        let result = export(&layout, &doc, &fonts, &PdfOptions::default());
        crate::paint::PANIC_WHILE_TRANSFORMED.with(|p| p.set(false));
        let message = result.expect_err("the panic is reported").to_string();
        assert!(
            message.contains("internal error: simulated krilla panic"),
            "{message}"
        );
        // The same export works once the fault is gone.
        let bytes = export(&layout, &doc, &fonts, &PdfOptions::default()).unwrap();
        assert!(bytes.starts_with(b"%PDF-"));
    }

    #[test]
    fn panic_messages() {
        let p: Box<dyn Any + Send> = Box::new("boom");
        assert_eq!(panic_message(&*p), "boom");
        let p: Box<dyn Any + Send> = Box::new(String::from("bang"));
        assert_eq!(panic_message(&*p), "bang");
        let p: Box<dyn Any + Send> = Box::new(5u8);
        assert_eq!(panic_message(&*p), "unknown panic");
    }
}
