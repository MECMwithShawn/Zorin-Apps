//! Per-layouter font lookups that are too hot to go through `FontSystem` locks per character.

use std::collections::HashMap;

use aw_text::{FaceId, FontSystem};

/// What layout needs to know about a face.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FaceMeta {
    /// Family actually used (for metrics of fallback faces).
    pub family: String,
    pub synthetic_bold: bool,
    pub synthetic_italic: bool,
}

/// Coverage and fallback caches. Valid for one `FontSystem`; the layouter clears it when
/// it is handed a different one.
#[derive(Debug, Default)]
pub(crate) struct TextCache {
    /// Printable-ASCII coverage per face (bit `c` set when the face maps `c`).
    ascii: HashMap<FaceId, u128>,
    meta: HashMap<FaceId, FaceMeta>,
    fallback: HashMap<(FaceId, char), FaceId>,
}

impl TextCache {
    pub(crate) fn clear(&mut self) {
        self.ascii.clear();
        self.meta.clear();
        self.fallback.clear();
    }

    /// The face maps `ch` to a real glyph.
    pub(crate) fn covers(&mut self, fonts: &FontSystem, face: FaceId, ch: char) -> bool {
        let c = ch as u32;
        if c < 128 {
            let bits = *self.ascii.entry(face).or_insert_with(|| {
                let mut bits = 0u128;
                for c in 0x20u32..0x7F {
                    if let Some(ch) = char::from_u32(c)
                        && fonts.has_glyph(face, ch)
                    {
                        bits |= 1 << c;
                    }
                }
                bits
            });
            return bits & (1 << c) != 0;
        }
        fonts.has_glyph(face, ch)
    }

    /// `base` when it has `ch`, else the best fallback face (or `base` when nothing
    /// covers it, so the character draws as `.notdef`).
    pub(crate) fn face_for(&mut self, fonts: &FontSystem, base: FaceId, ch: char) -> FaceId {
        if self.covers(fonts, base, ch) {
            return base;
        }
        if self.fallback.len() > 65_536 {
            self.fallback.clear();
        }
        *self
            .fallback
            .entry((base, ch))
            .or_insert_with(|| fonts.fallback(ch, base).unwrap_or(base))
    }

    /// Family and synthetic flags of a face.
    pub(crate) fn meta(&mut self, fonts: &FontSystem, face: FaceId) -> &FaceMeta {
        self.meta.entry(face).or_insert_with(|| {
            let info = fonts.face_info(face);
            FaceMeta {
                family: info.family,
                synthetic_bold: info.synthetic_bold,
                synthetic_italic: info.synthetic_italic,
            }
        })
    }
}
