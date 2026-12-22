//! krilla images for `ImageId`s.
//!
//! PNG, JPEG, GIF and WebP are handed to krilla as they are (JPEG stays DCT-compressed).
//! BMP — and anything krilla's own decoders reject — is decoded with the `image` crate and
//! embedded as RGBA. EMF/WMF/SVG/TIFF and undecodable data have no image: the caller draws
//! a placeholder box.

use std::collections::HashMap;
use std::io::Cursor;
use std::sync::Arc;

use aw_model::{ImageId, ImageStore};
use image::{ImageFormat, ImageReader};
use krilla::Data;
use krilla::image::Image;

/// Images larger than this many pixels are not decoded (placeholder instead): krilla
/// inflates PNG/GIF/WebP/BMP to raw samples in memory.
const MAX_PIXELS: u64 = 120_000_000;

#[derive(Clone, Debug)]
enum Embed {
    /// Passed through to krilla's decoder for its format.
    Native(Image, ImageFormat),
    /// Decoded here and embedded as raw RGBA.
    Raster(Image),
    /// Not embeddable: draw the placeholder.
    Placeholder,
}

/// Per-export cache; kept across retry attempts so fallbacks stick.
pub(crate) struct ImageCache<'a> {
    store: &'a ImageStore,
    pdfa: bool,
    entries: HashMap<ImageId, Embed>,
    /// The pass-through images were all decoded here once (after krilla rejected one).
    verified: bool,
}

impl<'a> ImageCache<'a> {
    pub(crate) fn new(store: &'a ImageStore, pdfa: bool) -> Self {
        Self {
            store,
            pdfa,
            entries: HashMap::new(),
            verified: false,
        }
    }

    /// The image to draw for `id`, or `None` for the placeholder box.
    pub(crate) fn get(&mut self, id: ImageId) -> Option<Image> {
        let (store, pdfa) = (self.store, self.pdfa);
        let entry = self
            .entries
            .entry(id)
            .or_insert_with(|| load(store, id, pdfa));
        match entry {
            Embed::Native(image, _) | Embed::Raster(image) => Some(image.clone()),
            Embed::Placeholder => None,
        }
    }

    /// krilla failed to process `image`: decode it here instead, or (when that already
    /// happened) use the placeholder. Returns false when the image is unknown.
    pub(crate) fn downgrade(&mut self, image: &Image) -> bool {
        let store = self.store;
        let mut changed = false;
        for (id, embed) in &mut self.entries {
            let next = match embed {
                Embed::Native(native, _) if native == image => Some(raster(store, *id)),
                Embed::Raster(raster) if raster == image => Some(Embed::Placeholder),
                _ => None,
            };
            if let Some(next) = next {
                log::warn!(
                    "PDF export: image {id:?} could not be embedded as is; using a fallback"
                );
                *embed = next;
                changed = true;
            }
        }
        if changed && !self.verified {
            self.verify_natives();
        }
        changed
    }

    /// krilla decodes PNG/GIF/WebP data only at `finish` and reports one failing image per
    /// export attempt. Once one has failed, decode every other pass-through image of those
    /// formats here, so a document with many damaged pictures (truncated media) is fixed in
    /// one retry instead of one full export per picture. JPEG data is embedded as it is and
    /// cannot fail this way.
    fn verify_natives(&mut self) {
        self.verified = true;
        let store = self.store;
        for (id, embed) in &mut self.entries {
            let Embed::Native(_, format) = embed else {
                continue;
            };
            if !matches!(
                format,
                ImageFormat::Png | ImageFormat::Gif | ImageFormat::WebP
            ) {
                continue;
            }
            let decodes = store
                .get(*id)
                .is_some_and(|e| image::load_from_memory_with_format(&e.bytes, *format).is_ok());
            if !decodes {
                log::warn!("PDF export: image {id:?} is damaged; drawing a placeholder");
                *embed = Embed::Placeholder;
            }
        }
    }

    /// Decode every pass-through JPEG here (PDF/A without a CMYK profile cannot embed
    /// CMYK JPEG data). Returns whether anything changed.
    pub(crate) fn rasterize_jpegs(&mut self) -> bool {
        let store = self.store;
        let mut changed = false;
        for (id, embed) in &mut self.entries {
            if matches!(embed, Embed::Native(_, ImageFormat::Jpeg)) {
                *embed = raster(store, *id);
                changed = true;
            }
        }
        changed
    }
}

fn load(store: &ImageStore, id: ImageId, pdfa: bool) -> Embed {
    let Some(entry) = store.get(id) else {
        log::warn!("PDF export: image {id:?} is not in the document");
        return Embed::Placeholder;
    };
    let bytes = &entry.bytes;
    let Some(format) = probe(bytes) else {
        return Embed::Placeholder;
    };
    let data = || Data::from(Arc::new(bytes.clone()) as Arc<dyn AsRef<[u8]> + Send + Sync>);
    // PDF/A forbids /Interpolate true.
    let interpolate = !pdfa;
    let native = match format {
        ImageFormat::Png => Image::from_png(data(), interpolate).ok(),
        // PDF/A has no output intent for CMYK here: decode CMYK/YCCK JPEGs to RGB.
        ImageFormat::Jpeg if pdfa && jpeg_components(bytes) == Some(4) => None,
        ImageFormat::Jpeg => Image::from_jpeg(data(), interpolate).ok(),
        ImageFormat::Gif => Image::from_gif(data(), interpolate).ok(),
        ImageFormat::WebP => Image::from_webp(data(), interpolate).ok(),
        _ => None,
    };
    match native {
        Some(image) => Embed::Native(image, format),
        None => raster(store, id),
    }
}

/// Format and a sanity check of the dimensions (cheap: reads the header only).
fn probe(bytes: &[u8]) -> Option<ImageFormat> {
    let reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let format = reader.format()?;
    let (w, h) = reader.into_dimensions().ok()?;
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > MAX_PIXELS {
        log::warn!("PDF export: image of {w}x{h} pixels is not embedded");
        return None;
    }
    Some(format)
}

/// Decode with the `image` crate and embed raw RGBA (placeholder when that fails too).
fn raster(store: &ImageStore, id: ImageId) -> Embed {
    let Some(entry) = store.get(id) else {
        return Embed::Placeholder;
    };
    if probe(&entry.bytes).is_none() {
        return Embed::Placeholder;
    }
    match image::load_from_memory(&entry.bytes) {
        Ok(decoded) => {
            let rgba = decoded.into_rgba8();
            let (w, h) = rgba.dimensions();
            Embed::Raster(Image::from_rgba8(rgba.into_raw(), w, h))
        }
        Err(e) => {
            log::warn!("PDF export: image {id:?} cannot be decoded: {e}");
            Embed::Placeholder
        }
    }
}

/// Number of colour components of a baseline/progressive JPEG (from its SOF segment).
fn jpeg_components(data: &[u8]) -> Option<u8> {
    if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 {
        return None;
    }
    let mut i = 2;
    while i + 4 <= data.len() {
        if data[i] != 0xFF {
            return None;
        }
        let marker = data[i + 1];
        match marker {
            // Fill byte before a marker.
            0xFF => {
                i += 1;
                continue;
            }
            // Markers without a length.
            0x01 | 0xD0..=0xD8 => {
                i += 2;
                continue;
            }
            // Start of scan before any frame header: malformed.
            0xDA | 0xD9 => return None,
            _ => {}
        }
        let len = usize::from(u16::from_be_bytes([data[i + 2], data[i + 3]]));
        if len < 2 {
            return None;
        }
        // SOF0..SOF15 except DHT (C4), JPG (C8) and DAC (CC):
        // FF Cn | length(2) | precision(1) | height(2) | width(2) | components(1)
        if (0xC0..=0xCF).contains(&marker) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
            return data.get(i + 9).copied();
        }
        i += 2 + len;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{DynamicImage, RgbImage};

    fn encoded(format: ImageFormat) -> Vec<u8> {
        let img = RgbImage::from_fn(8, 4, |x, y| image::Rgb([x as u8 * 30, y as u8 * 60, 200]));
        let mut out = Vec::new();
        DynamicImage::ImageRgb8(img)
            .write_to(&mut Cursor::new(&mut out), format)
            .expect("encode");
        out
    }

    fn store_with(images: &[Vec<u8>]) -> ImageStore {
        let mut store = ImageStore::default();
        for bytes in images {
            store.add(bytes.as_slice().into(), "bin");
        }
        store
    }

    #[test]
    fn formats_map_to_native_raster_or_placeholder() {
        let store = store_with(&[
            encoded(ImageFormat::Png),
            encoded(ImageFormat::Jpeg),
            encoded(ImageFormat::Gif),
            encoded(ImageFormat::Bmp),
            encoded(ImageFormat::WebP),
            // EMF header: not decodable here.
            vec![1, 0, 0, 0, 108, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            b"\x89PNG\r\n\x1a\ntruncated".to_vec(),
        ]);
        let mut cache = ImageCache::new(&store, false);
        for i in 0..5 {
            let image = cache.get(ImageId(i)).unwrap_or_else(|| panic!("image {i}"));
            assert_eq!(image.size(), (8, 4));
        }
        assert!(matches!(
            cache.entries[&ImageId(0)],
            Embed::Native(_, ImageFormat::Png)
        ));
        assert!(matches!(
            cache.entries[&ImageId(1)],
            Embed::Native(_, ImageFormat::Jpeg)
        ));
        assert!(matches!(cache.entries[&ImageId(3)], Embed::Raster(_)));
        assert!(cache.get(ImageId(5)).is_none());
        assert!(cache.get(ImageId(6)).is_none());
        assert!(cache.get(ImageId(99)).is_none());
    }

    #[test]
    fn downgrade_goes_native_then_raster_then_placeholder() {
        let store = store_with(&[encoded(ImageFormat::Png)]);
        let mut cache = ImageCache::new(&store, true);
        let native = cache.get(ImageId(0)).unwrap();
        assert!(cache.downgrade(&native));
        let raster = cache.get(ImageId(0)).unwrap();
        assert_ne!(raster, native);
        assert!(!cache.downgrade(&native));
        assert!(cache.downgrade(&raster));
        assert!(cache.get(ImageId(0)).is_none());
    }

    #[test]
    fn corrupt_pixel_data_passes_the_header_probes() {
        // The integration test `image_that_fails_late_decoding_falls_back_to_a_placeholder`
        // relies on this: the failure only shows when krilla decodes at `finish`.
        let mut png = encoded(ImageFormat::Png);
        let idat = png.windows(4).position(|w| w == b"IDAT").unwrap();
        let end = (idat + 24).min(png.len() - 4);
        for b in &mut png[idat + 4..end] {
            *b ^= 0x5A;
        }
        let store = store_with(&[png]);
        let mut cache = ImageCache::new(&store, false);
        let image = cache.get(ImageId(0)).expect("accepted up front");
        assert!(matches!(cache.entries[&ImageId(0)], Embed::Native(..)));
        // After krilla reports it, decoding here fails too: placeholder.
        assert!(cache.downgrade(&image));
        assert!(cache.get(ImageId(0)).is_none());
    }

    #[test]
    fn rasterize_jpegs_only_touches_jpegs() {
        let store = store_with(&[encoded(ImageFormat::Jpeg), encoded(ImageFormat::Png)]);
        let mut cache = ImageCache::new(&store, true);
        cache.get(ImageId(0));
        cache.get(ImageId(1));
        assert!(cache.rasterize_jpegs());
        assert!(matches!(cache.entries[&ImageId(0)], Embed::Raster(_)));
        assert!(matches!(cache.entries[&ImageId(1)], Embed::Native(..)));
        assert!(!cache.rasterize_jpegs());
    }

    #[test]
    fn jpeg_component_count() {
        assert_eq!(jpeg_components(&encoded(ImageFormat::Jpeg)), Some(3));
        let gray = DynamicImage::ImageLuma8(image::GrayImage::new(4, 4));
        let mut out = Vec::new();
        gray.write_to(&mut Cursor::new(&mut out), ImageFormat::Jpeg)
            .unwrap();
        assert_eq!(jpeg_components(&out), Some(1));
        // Hand-made CMYK frame header.
        let cmyk = [
            0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x14, 8, 0, 4, 0, 4, 4, 1, 0x11, 0,
        ];
        assert_eq!(jpeg_components(&cmyk), Some(4));
        assert_eq!(jpeg_components(&[0xFF, 0xD8, 0xFF, 0xDA, 0, 2]), None);
        assert_eq!(jpeg_components(&[0xFF, 0xD8, 0xFF, 0xE0, 0, 0]), None);
        assert_eq!(jpeg_components(b"not a jpeg"), None);
        assert_eq!(jpeg_components(&[0xFF, 0xD8, 0xFF, 0xE0, 0xFF, 0xFF]), None);
    }
}
