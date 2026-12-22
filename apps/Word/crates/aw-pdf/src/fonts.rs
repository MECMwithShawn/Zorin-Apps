//! krilla fonts for `FaceId`s: one embedded font per font file + collection index.

use std::collections::HashMap;
use std::sync::Arc;

use aw_text::{FaceId, FontData, FontSystem};
use krilla::Data;
use krilla::text::Font;
use skrifa::raw::TableProvider;

/// Identity of the font program behind a face: the shared data buffer and the face index.
/// Faces that differ only in synthetic bold/italic map to the same key (and PDF font).
pub(crate) type FontKey = (usize, u32);

/// A font ready for `Surface::draw_glyphs`.
#[derive(Clone, Debug)]
pub(crate) struct EmbeddedFont {
    pub font: Font,
    /// Glyph ids at or above this are not in the font (drawn as `.notdef`).
    pub num_glyphs: u32,
    /// Draw glyphs as filled paths instead of embedding the font: the font has no outline
    /// table krilla can subset, its licence forbids embedding (OS/2 `fsType` "Restricted
    /// License"), or krilla failed to embed it on an earlier attempt. Such text is not
    /// extractable.
    pub outlined: bool,
    key: FontKey,
}

/// Per-export cache. Kept across retry attempts so fallbacks stick.
pub(crate) struct FontCache<'a> {
    system: &'a FontSystem,
    entries: Vec<EmbeddedFont>,
    by_face: HashMap<FaceId, Option<usize>>,
    by_key: HashMap<FontKey, Option<usize>>,
}

impl<'a> FontCache<'a> {
    /// Font choices are the same with and without PDF/A (restricted fonts are never
    /// embedded), so the cache needs no mode.
    pub(crate) fn new(system: &'a FontSystem) -> Self {
        Self {
            system,
            entries: Vec::new(),
            by_face: HashMap::new(),
            by_key: HashMap::new(),
        }
    }

    /// The font for `face`, or `None` when its data cannot be used (the built-in empty
    /// face, unparsable data): runs in it are skipped.
    pub(crate) fn get(&mut self, face: FaceId) -> Option<&EmbeddedFont> {
        let slot = match self.by_face.get(&face) {
            Some(slot) => *slot,
            None => {
                let slot = self.load(face);
                self.by_face.insert(face, slot);
                slot
            }
        };
        slot.map(|i| &self.entries[i])
    }

    fn load(&mut self, face: FaceId) -> Option<usize> {
        let (data, index) = self.system.face_data(face);
        if data.is_empty() {
            return None;
        }
        let key: FontKey = (Arc::as_ptr(&data) as usize, index);
        if let Some(slot) = self.by_key.get(&key) {
            return *slot;
        }
        let slot = inspect(data, index).map(|(font, num_glyphs, outlined)| {
            self.entries.push(EmbeddedFont {
                font,
                num_glyphs,
                outlined,
                key,
            });
            self.entries.len() - 1
        });
        if slot.is_none() {
            log::warn!("PDF export: face {face:?} cannot be used; its text is skipped");
        }
        self.by_key.insert(key, slot);
        slot
    }

    /// Switch the font krilla reported as unusable to outline drawing. Returns false when
    /// the font is unknown or already outlined (no progress possible).
    pub(crate) fn force_outline(&mut self, font: &Font) -> bool {
        let mut changed = false;
        for entry in self.entries.iter_mut().filter(|e| e.font == *font) {
            if !entry.outlined {
                log::warn!(
                    "PDF export: font {:?} cannot be embedded; drawing it as outlines",
                    entry.key
                );
                entry.outlined = true;
                changed = true;
            }
        }
        changed
    }

    /// Number of distinct font programs loaded (diagnostics/tests).
    #[cfg(test)]
    pub(crate) fn font_count(&self) -> usize {
        self.entries.len()
    }
}

/// Check the tables krilla relies on, then create the krilla font.
/// Returns `(font, num_glyphs, outlined)`.
///
/// A font whose licence is "Restricted License embedding" (only bit 1 of the `fsType`
/// permission nibble, as krilla checks it) is drawn as outlines in every mode: PDF/A
/// forbids embedding it, and Word's default "Bitmap text when fonts may not be embedded"
/// does the same for ordinary PDFs (outlines here, which stay sharp).
fn inspect(data: FontData, index: u32) -> Option<(Font, u32, bool)> {
    let (num_glyphs, has_outlines, restricted) = {
        let font = skrifa::FontRef::from_index(&data, index).ok()?;
        let num_glyphs = u32::from(font.maxp().ok()?.num_glyphs());
        let has_outlines = font.glyf().is_ok() || font.cff().is_ok() || font.cff2().is_ok();
        let restricted = font.os2().is_ok_and(|os2| os2.fs_type() & 0xF == 2);
        (num_glyphs, has_outlines, restricted)
    };
    if num_glyphs == 0 {
        return None;
    }
    let font = Font::new(Data::from(data), index)?;
    let outlined = !has_outlines || restricted;
    if restricted {
        log::info!("PDF export: a font's licence forbids embedding; drawing it as outlines");
    }
    Some((font, num_glyphs, outlined))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_and_unknown_faces_are_skipped() {
        let fs = FontSystem::with_font_dirs(&[]);
        let mut cache = FontCache::new(&fs);
        assert!(cache.get(FaceId(0)).is_none());
        assert!(cache.get(FaceId(987_654)).is_none());
        assert_eq!(cache.font_count(), 0);
    }

    #[test]
    fn synthetic_variants_share_one_font() {
        let fs = FontSystem::new();
        let regular = fs.resolve("Carlito", false, false);
        let info = fs.face_info(regular);
        if info.family != "Carlito" {
            eprintln!("skipping: Carlito is not installed (got {})", info.family);
            return;
        }
        // "Calibri Light" selects one weight; bold on it is synthetic, a different FaceId
        // over the same file.
        let light = fs.resolve("Calibri Light", false, false);
        let light_bold = fs.resolve("Calibri Light", true, false);
        let mut cache = FontCache::new(&fs);
        let a = cache.get(regular).map(|f| f.key);
        assert!(a.is_some());
        assert!(!cache.get(regular).unwrap().outlined);
        assert!(cache.get(regular).unwrap().num_glyphs > 100);
        let count = cache.font_count();
        if light != light_bold
            && fs.face_data(light).0.as_ptr() == fs.face_data(light_bold).0.as_ptr()
        {
            let b = cache.get(light).map(|f| f.key);
            let c = cache.get(light_bold).map(|f| f.key);
            assert_eq!(b, c);
            assert_eq!(cache.font_count(), count + 1);
        }
        let font = cache.get(regular).unwrap().font.clone();
        assert!(cache.force_outline(&font));
        assert!(!cache.force_outline(&font));
        assert!(cache.get(regular).unwrap().outlined);
    }

    #[test]
    fn garbage_font_data_is_rejected() {
        let data: FontData = Arc::new(b"definitely not a font".to_vec());
        assert!(inspect(data, 0).is_none());
        let empty: FontData = Arc::new(Vec::new());
        assert!(inspect(empty, 0).is_none());
    }

    /// A copy of `data` with the OS/2 `fsType` set to `fs_type`.
    fn with_fs_type(data: &[u8], fs_type: u16) -> Option<Vec<u8>> {
        let font = skrifa::FontRef::new(data).ok()?;
        let os2 = font
            .table_directory
            .table_records()
            .iter()
            .find(|r| r.tag() == skrifa::raw::types::Tag::new(b"OS/2"))?;
        // OS/2: version, xAvgCharWidth, usWeightClass, usWidthClass, then fsType.
        let at = os2.offset() as usize + 8;
        let mut out = data.to_vec();
        out.get_mut(at..at + 2)?
            .copy_from_slice(&fs_type.to_be_bytes());
        Some(out)
    }

    #[test]
    fn restricted_licence_fonts_are_outlined_in_every_mode() {
        let fs = FontSystem::new();
        let face = fs.resolve("Carlito", false, false);
        if fs.face_info(face).family != "Carlito" {
            eprintln!("skipping: Carlito is not installed");
            return;
        }
        let (data, index) = fs.face_data(face);
        assert_eq!(index, 0);
        let check = |fs_type: u16| {
            let patched = with_fs_type(&data, fs_type).expect("OS/2 table");
            inspect(Arc::new(patched), 0).expect("usable font").2
        };
        assert!(check(0x0002), "restricted licence: outlines");
        assert!(!check(0x0000), "installable: embedded");
        assert!(!check(0x0004), "preview & print: embedded");
        assert!(!check(0x0008), "editable: embedded");
        // Only the exact value 2 in the permission nibble is restrictive (OpenType 1.8).
        assert!(!check(0x0006));
        assert!(
            check(0x0102),
            "subsetting/bitmap bits do not lift the restriction"
        );
    }
}
