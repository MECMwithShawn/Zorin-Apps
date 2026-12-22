//! Fast, non-cryptographic hashing of page content for the mesh cache.
//!
//! The renderer hashes every painted page every frame (the layout hands us `&Page`, and an
//! allocation address is not a safe identity: a freed page's `Vec` can be reused by the next
//! layout). A dense page is ~10k words of input, so this must be a few nanoseconds per word.
//!
//! Each step `s' = (rotl(s) ^ w) * K` is a bijection of the state for a fixed input word,
//! so two inputs that differ in a single word can never collide; the length of every
//! variable-size list is hashed first, so lists of different lengths cannot alias.

use aw_layout::{Item, Page, Rect as LRect};
use aw_model::StoryId;

const K: u64 = 0x9E37_79B9_7F4A_7C15;

/// FxHash-style word hasher with a strong finaliser.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Fx(u64);

impl Fx {
    pub(crate) fn new(seed: u64) -> Self {
        Self(seed ^ 0x243F_6A88_85A3_08D3)
    }

    #[inline(always)]
    pub(crate) fn u64(&mut self, w: u64) {
        self.0 = (self.0.rotate_left(26) ^ w).wrapping_mul(K);
    }

    #[inline(always)]
    pub(crate) fn u32(&mut self, w: u32) {
        self.u64(u64::from(w));
    }

    #[inline(always)]
    pub(crate) fn f32x2(&mut self, a: f32, b: f32) {
        self.u64((u64::from(a.to_bits()) << 32) | u64::from(b.to_bits()));
    }

    /// splitmix64 finaliser (good avalanche for use as a map key).
    pub(crate) fn finish(&self) -> u64 {
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

fn rect(h: &mut Fx, r: &LRect) {
    h.f32x2(r.x, r.y);
    h.f32x2(r.w, r.h);
}

/// 0 = body, 1 = header/footer, 2 = footnote, 3 = endnote (dimming depends on the kind only).
pub(crate) fn story_kind(s: &StoryId) -> u32 {
    match s {
        StoryId::Body => 0,
        StoryId::HeaderFooter(_) => 1,
        StoryId::Footnote(_) => 2,
        StoryId::Endnote(_) => 3,
    }
}

/// Hash of everything on `page` that changes what the renderer draws, mixed with `salt`
/// (zoom, scale and paint options).
pub(crate) fn page_hash(page: &Page, salt: u64) -> u64 {
    let mut h = Fx::new(salt);
    h.f32x2(page.width, page.height);
    h.u64(page.section as u64);
    rect(&mut h, &page.body);
    rect(&mut h, &page.header);
    rect(&mut h, &page.footer);
    h.u64(page.items.len() as u64);
    for item in &page.items {
        match item {
            Item::Glyphs(run) => {
                h.u32(1);
                h.u32(run.face.0);
                h.u64((u64::from(run.size.to_bits()) << 32) | u64::from(run.color));
                h.f32x2(run.origin.0, run.origin.1);
                h.u32(
                    u32::from(run.synthetic_bold)
                        | (u32::from(run.synthetic_italic) << 1)
                        | (story_kind(&run.story) << 2),
                );
                h.u64(run.glyphs.len() as u64);
                for g in &run.glyphs {
                    h.f32x2(g.x, g.y);
                    h.u32(u32::from(g.gid));
                }
            }
            Item::Fill { rect: r, color } => {
                h.u32(2);
                rect(&mut h, r);
                h.u32(*color);
            }
            Item::Line {
                x0,
                y0,
                x1,
                y1,
                width,
                color,
                style,
            } => {
                h.u32(3);
                h.f32x2(*x0, *y0);
                h.f32x2(*x1, *y1);
                h.u64((u64::from(width.to_bits()) << 32) | u64::from(*color));
                h.u32(*style as u32);
            }
            Item::Image { rect: r, image } => {
                h.u32(4);
                rect(&mut h, r);
                h.u32(image.0);
            }
            Item::Mark {
                kind,
                rect: r,
                baseline,
                size,
                story,
            } => {
                h.u32(5);
                h.u32(*kind as u32);
                rect(&mut h, r);
                h.f32x2(*baseline, *size);
                h.u32(story_kind(story));
            }
            Item::Picture {
                rect: r,
                clip,
                image,
                story,
                behind,
            } => {
                h.u32(6);
                rect(&mut h, r);
                rect(&mut h, clip);
                h.u32(image.0);
                h.u32(story_kind(story) | (u32::from(*behind) << 3));
            }
            Item::Path(p) => {
                h.u32(7);
                path(&mut h, p);
            }
        }
    }
    h.finish()
}

fn path(h: &mut Fx, p: &aw_layout::ShapePath) {
    use aw_layout::PathSeg as S;
    h.u64(p.segs.len() as u64);
    for s in &p.segs {
        match *s {
            S::MoveTo(x, y) => {
                h.u32(1);
                h.f32x2(x, y);
            }
            S::LineTo(x, y) => {
                h.u32(2);
                h.f32x2(x, y);
            }
            S::QuadTo(a, b, x, y) => {
                h.u32(3);
                h.f32x2(a, b);
                h.f32x2(x, y);
            }
            S::CubicTo(a, b, c, d, x, y) => {
                h.u32(4);
                h.f32x2(a, b);
                h.f32x2(c, d);
                h.f32x2(x, y);
            }
            S::Close => h.u32(5),
        }
    }
    let paint = |p: &aw_layout::ShapePaint| (u64::from(p.color) << 8) | u64::from(p.alpha);
    h.u64(p.fill.as_ref().map_or(u64::MAX, paint));
    h.u32(u32::from(p.even_odd) | (u32::from(p.behind) << 1) | (story_kind(&p.story) << 2));
    match &p.stroke {
        None => h.u32(0),
        Some(st) => {
            h.u32(1 | ((st.cap as u32) << 1) | ((st.join as u32) << 3));
            h.u64(paint(&st.paint));
            h.f32x2(st.width, st.dash.len() as f32);
            for d in &st.dash {
                h.f32x2(*d, 0.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_word_changes_never_collide() {
        let base: Vec<u64> = (0..64).collect();
        let hash = |ws: &[u64]| {
            let mut h = Fx::new(7);
            for w in ws {
                h.u64(*w);
            }
            h.finish()
        };
        let h0 = hash(&base);
        for i in 0..base.len() {
            let mut v = base.clone();
            v[i] ^= 1 << (i % 64);
            assert_ne!(hash(&v), h0, "word {i}");
        }
    }
}
