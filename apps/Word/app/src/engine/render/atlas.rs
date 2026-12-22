//! Glyph atlas: aw-text coverage masks packed into 2048² egui textures.
//!
//! * Key: face, glyph id, ppem quantised to 1/4 px, subpixel x bin of 1/4 px and the tone
//!   (dark ink on a light page or light ink on a dark page, which map coverage differently).
//! * Each page keeps a CPU mirror of its alpha so new glyphs are uploaded once per frame and
//!   shelf (`TextureHandle::set_partial` of the dirty x-range of each shelf), not once per
//!   glyph.
//! * Every page reserves a 4×4 white block at (0, 0) so fills and lines can share a mesh
//!   (and therefore paint order) with the glyphs.
//! * Eviction is LRU at page granularity: when every page is full, the page least recently
//!   used *before this frame* is cleared. Pages used this frame are never cleared, so
//!   meshes built this frame stay valid; clearing bumps [`GlyphAtlas::generation`] so cached
//!   meshes that may reference the cleared page are rebuilt.

use std::collections::HashMap;
use std::sync::OnceLock;

use aw_text::{FaceId, GlyphBitmap};
use eframe::egui::{self, Color32, ColorImage, TextureHandle, TextureId, TextureOptions};

/// Side of an atlas page in texels.
pub(crate) const ATLAS_SIZE: u32 = 2048;
/// Pages kept before LRU eviction starts.
pub(crate) const MAX_PAGES: usize = 4;
/// Pages allowed when every page is in use by the current frame.
pub(crate) const HARD_MAX_PAGES: usize = 6;
/// Transparent border around each mask (bilinear filtering never bleeds).
const PAD: u32 = 1;
/// White block at the top-left of each page.
const WHITE: u32 = 4;
/// Largest padded mask side; bigger glyphs are not drawn (the scene caps ppem first).
pub(crate) const MAX_SLOT: u32 = 1024;
/// Shelf heights are rounded up to this.
const SHELF_STEP: u32 = 4;
/// Pages (other than the first) unused this many frames are released.
const IDLE_PAGE_FRAMES: u64 = 3600;
/// Cached "empty glyph" entries (spaces) are forgotten above this count.
const MAX_EMPTY_ENTRIES: usize = 50_000;

/// How coverage becomes alpha.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Tone {
    /// Dark text on the white page.
    OnLight,
    /// Light text on the dark page (`PaintOptions::dark_page`).
    OnDark,
}

/// Identity of one rasterised glyph mask.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct GlyphKey {
    pub face: FaceId,
    pub gid: u16,
    /// Pixels per em × 4.
    pub ppem_q: u32,
    /// Subpixel x offset × 4 (0..=3).
    pub bin: u8,
    pub tone: Tone,
}

impl GlyphKey {
    pub(crate) fn ppem(&self) -> f32 {
        self.ppem_q as f32 / 4.0
    }

    pub(crate) fn subpixel(&self) -> f32 {
        f32::from(self.bin) / 4.0
    }
}

/// Coverage -> alpha table for a tone.
///
/// `OnLight` uses linear coverage with a mild DirectWrite-style contrast boost
/// (`a' = a (k + 1) / (a k + 1)`), which gives unhinted text about the stem darkness of
/// Word's hinted rendering; `OnDark` uses egui's dark-mode curve `2c - c²`.
pub(crate) fn tone_lut(tone: Tone) -> &'static [u8; 256] {
    static LUTS: OnceLock<[[u8; 256]; 2]> = OnceLock::new();
    let luts = LUTS.get_or_init(|| {
        let k = TEXT_CONTRAST;
        let light = |i: usize| {
            let c = i as f32 / 255.0;
            let a = c * (k + 1.0) / (c * k + 1.0);
            (a * 255.0).round().clamp(0.0, 255.0) as u8
        };
        let dark = |i: usize| {
            let c = i as f32 / 255.0;
            ((2.0 * c - c * c) * 255.0).round().clamp(0.0, 255.0) as u8
        };
        [std::array::from_fn(light), std::array::from_fn(dark)]
    });
    match tone {
        Tone::OnLight => &luts[0],
        Tone::OnDark => &luts[1],
    }
}

/// Contrast boost for dark-on-light text (0 = linear coverage, as egui's light mode).
pub(crate) const TEXT_CONTRAST: f32 = 0.35;

/// Where a glyph mask sits in the atlas. `x, y` is the mask's top-left texel (inside the
/// padding); `left`/`top` are the mask offsets from the pen position as aw-text returns them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Slot {
    pub page: u16,
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
    pub left: i32,
    pub top: i32,
}

impl Slot {
    /// Normalised texture rectangle of the mask.
    pub(crate) fn uv(&self) -> egui::Rect {
        let s = ATLAS_SIZE as f32;
        egui::Rect::from_min_max(
            egui::pos2(f32::from(self.x) / s, f32::from(self.y) / s),
            egui::pos2(
                f32::from(self.x + self.w) / s,
                f32::from(self.y + self.h) / s,
            ),
        )
    }
}

/// Texture coordinate of the white block (same on every page).
pub(crate) fn white_uv() -> egui::Pos2 {
    let c = (WHITE as f32 / 2.0) / ATLAS_SIZE as f32;
    egui::pos2(c, c)
}

// ---------------------------------------------------------------------------
// Shelf packer
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct Shelf {
    y: u32,
    h: u32,
    next_x: u32,
    /// Dirty x-range not yet uploaded.
    dirty: Option<(u32, u32)>,
}

/// Rows of fixed height ("shelves"); a rectangle goes on the lowest shelf that fits it
/// without wasting more than a quarter of its height, else on a new shelf.
#[derive(Clone, Debug)]
pub(crate) struct ShelfPacker {
    width: u32,
    height: u32,
    top: u32,
    next_y: u32,
    shelves: Vec<Shelf>,
}

impl ShelfPacker {
    /// A packer over `width × height` with rows `0..top` reserved.
    pub(crate) fn new(width: u32, height: u32, top: u32) -> Self {
        Self {
            width,
            height,
            top: top.min(height),
            next_y: top.min(height),
            shelves: Vec::new(),
        }
    }

    pub(crate) fn clear(&mut self) {
        self.next_y = self.top;
        self.shelves.clear();
    }

    /// Top-left of a free `w × h` rectangle, or `None` when it does not fit.
    pub(crate) fn alloc(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        if w == 0 || h == 0 || w > self.width || h > self.height {
            return None;
        }
        let tolerance = h / 4 + SHELF_STEP;
        let best = self
            .shelves
            .iter()
            .enumerate()
            .filter(|(_, s)| s.h >= h && s.h <= h + tolerance && s.next_x + w <= self.width)
            .min_by_key(|(_, s)| (s.h, s.y))
            .map(|(i, _)| i);
        let index = match best {
            Some(i) => i,
            None => {
                let sh = h.div_ceil(SHELF_STEP) * SHELF_STEP;
                let sh = sh.min(self.height - self.top);
                if self.next_y + sh <= self.height {
                    self.shelves.push(Shelf {
                        y: self.next_y,
                        h: sh,
                        next_x: 0,
                        dirty: None,
                    });
                    self.next_y += sh;
                    self.shelves.len() - 1
                } else {
                    // Out of rows: accept any shelf tall enough, wasting height.
                    self.shelves
                        .iter()
                        .enumerate()
                        .filter(|(_, s)| s.h >= h && s.next_x + w <= self.width)
                        .min_by_key(|(_, s)| s.h)
                        .map(|(i, _)| i)?
                }
            }
        };
        let s = &mut self.shelves[index];
        let x = s.next_x;
        s.next_x += w;
        s.dirty = Some(match s.dirty {
            Some((a, b)) => (a.min(x), b.max(x + w)),
            None => (x, x + w),
        });
        Some((x, s.y))
    }

    /// Dirty rectangles `[x, y, w, h]` since the last call (one per shelf).
    pub(crate) fn take_dirty(&mut self) -> Vec<[u32; 4]> {
        self.shelves
            .iter_mut()
            .filter_map(|s| {
                s.dirty
                    .take()
                    .map(|(a, b)| [a, s.y, b.saturating_sub(a), s.h])
            })
            .filter(|r| r[2] > 0 && r[3] > 0)
            .collect()
    }
}

// ---------------------------------------------------------------------------
// Atlas
// ---------------------------------------------------------------------------

struct AtlasPage {
    texture: Option<TextureHandle>,
    packer: ShelfPacker,
    /// Toned alpha, `ATLAS_SIZE²` (empty while released).
    mirror: Vec<u8>,
    keys: Vec<GlyphKey>,
    last_used: u64,
    /// The whole mirror must be uploaded (the texture was recreated for a new context after
    /// its dirty ranges had been taken).
    full_upload: bool,
}

impl AtlasPage {
    fn new() -> Self {
        let mut page = Self {
            texture: None,
            packer: ShelfPacker::new(ATLAS_SIZE, ATLAS_SIZE, WHITE),
            mirror: Vec::new(),
            keys: Vec::new(),
            last_used: 0,
            full_upload: false,
        };
        page.reset_mirror();
        page
    }

    fn reset_mirror(&mut self) {
        let n = (ATLAS_SIZE * ATLAS_SIZE) as usize;
        if self.mirror.len() == n {
            self.mirror.fill(0);
        } else {
            self.mirror = vec![0; n];
        }
        for y in 0..WHITE {
            let row = (y * ATLAS_SIZE) as usize;
            self.mirror[row..row + WHITE as usize].fill(255);
        }
    }

    fn region_image(&self, x: u32, y: u32, w: u32, h: u32) -> ColorImage {
        let mut pixels = Vec::with_capacity((w * h) as usize);
        for row in y..y + h {
            let start = (row * ATLAS_SIZE + x) as usize;
            pixels.extend(
                self.mirror[start..start + w as usize]
                    .iter()
                    .map(|&a| Color32::from_white_alpha(a)),
            );
        }
        ColorImage::new([w as usize, h as usize], pixels)
    }
}

enum Entry {
    /// No visible pixels (space) or too large to draw.
    Empty,
    Placed(Slot),
}

/// Counters for diagnostics and tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AtlasStats {
    /// Atlas pages allocated.
    pub pages: usize,
    /// Glyph masks resident.
    pub glyphs: usize,
    /// Lookups served from the atlas.
    pub hits: u64,
    /// Masks rasterised and packed.
    pub rasterized: u64,
    /// Pages cleared by LRU eviction or released when idle.
    pub evictions: u64,
    /// Texels uploaded (partial and full uploads).
    pub uploaded_texels: u64,
}

/// The glyph cache. Works without an egui context (tests); textures are created when a
/// context is set.
pub(crate) struct GlyphAtlas {
    ctx: Option<egui::Context>,
    pages: Vec<AtlasPage>,
    map: HashMap<GlyphKey, Entry>,
    empties: usize,
    generation: u64,
    frame: u64,
    overflowed: bool,
    overflow_streak: u32,
    stats: AtlasStats,
}

impl GlyphAtlas {
    pub(crate) fn new() -> Self {
        Self {
            ctx: None,
            pages: Vec::new(),
            map: HashMap::new(),
            empties: 0,
            generation: 0,
            frame: 1,
            overflowed: false,
            overflow_streak: 0,
            stats: AtlasStats::default(),
        }
    }

    /// Use `ctx` for textures from now on (textures of a previous context are recreated).
    pub(crate) fn set_context(&mut self, ctx: &egui::Context) {
        let same = self.ctx.as_ref().is_some_and(|c| c == ctx);
        if !same {
            self.ctx = Some(ctx.clone());
            for p in &mut self.pages {
                p.texture = None;
                p.full_upload = true;
            }
        }
    }

    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }

    pub(crate) fn frame(&self) -> u64 {
        self.frame
    }

    /// Some glyph could not be placed this frame (every page in use).
    pub(crate) fn overflowed(&self) -> bool {
        self.overflowed
    }

    pub(crate) fn stats(&self) -> AtlasStats {
        AtlasStats {
            pages: self.pages.len(),
            glyphs: self.map.len() - self.empties,
            ..self.stats
        }
    }

    /// Texture of atlas page `page` (created on demand when a context is set).
    pub(crate) fn texture_id(&mut self, page: u16) -> Option<TextureId> {
        self.ensure_texture(page as usize);
        self.pages
            .get(page as usize)
            .and_then(|p| p.texture.as_ref())
            .map(TextureHandle::id)
    }

    /// Make sure page 0 exists (for meshes holding only fills).
    pub(crate) fn ensure_page(&mut self) {
        if self.pages.is_empty() {
            self.pages.push(AtlasPage::new());
        }
        self.pages[0].last_used = self.frame;
    }

    /// Mark pages (bit i = page i) as used this frame.
    pub(crate) fn touch(&mut self, mask: u64) {
        for (i, p) in self.pages.iter_mut().enumerate() {
            if i < 64 && mask & (1 << i) != 0 {
                p.last_used = self.frame;
            }
        }
    }

    /// Look up a glyph, rasterising it with `raster` on a miss. `None` for empty glyphs,
    /// glyphs too large for the atlas, and (temporarily) when the atlas is exhausted.
    pub(crate) fn get(
        &mut self,
        key: GlyphKey,
        raster: impl FnOnce(&GlyphKey) -> Option<GlyphBitmap>,
    ) -> Option<Slot> {
        if let Some(e) = self.map.get(&key) {
            return match e {
                Entry::Empty => None,
                Entry::Placed(s) => {
                    let s = *s;
                    self.stats.hits += 1;
                    if let Some(p) = self.pages.get_mut(s.page as usize) {
                        p.last_used = self.frame;
                    }
                    Some(s)
                }
            };
        }
        let bitmap = raster(&key).filter(|b| {
            b.width > 0
                && b.height > 0
                && b.alpha.len() == (b.width as usize).saturating_mul(b.height as usize)
        });
        let Some(bm) = bitmap else {
            self.insert_empty(key);
            return None;
        };
        let (pw, ph) = (bm.width + 2 * PAD, bm.height + 2 * PAD);
        if pw > MAX_SLOT || ph > MAX_SLOT {
            self.insert_empty(key);
            return None;
        }
        let Some((page, x, y)) = self.alloc(pw, ph) else {
            self.overflowed = true;
            return None;
        };
        self.stats.rasterized += 1;
        let lut = tone_lut(key.tone);
        let p = &mut self.pages[page];
        let (mx, my) = (x + PAD, y + PAD);
        for row in 0..bm.height {
            let src = (row * bm.width) as usize;
            let dst = ((my + row) * ATLAS_SIZE + mx) as usize;
            for (d, &s) in p.mirror[dst..dst + bm.width as usize]
                .iter_mut()
                .zip(&bm.alpha[src..src + bm.width as usize])
            {
                *d = lut[s as usize];
            }
        }
        p.keys.push(key);
        p.last_used = self.frame;
        let slot = Slot {
            page: page as u16,
            x: mx as u16,
            y: my as u16,
            w: bm.width as u16,
            h: bm.height as u16,
            left: bm.left,
            top: bm.top,
        };
        self.map.insert(key, Entry::Placed(slot));
        Some(slot)
    }

    fn insert_empty(&mut self, key: GlyphKey) {
        if self.empties >= MAX_EMPTY_ENTRIES {
            self.map.retain(|_, e| matches!(e, Entry::Placed(_)));
            self.empties = 0;
        }
        self.map.insert(key, Entry::Empty);
        self.empties += 1;
    }

    fn alloc(&mut self, w: u32, h: u32) -> Option<(usize, u32, u32)> {
        // Most recently used pages first: they are the ones being filled.
        let mut order: Vec<usize> = (0..self.pages.len()).collect();
        order.sort_by_key(|&i| std::cmp::Reverse(self.pages[i].last_used));
        for i in order {
            if self.pages[i].mirror.is_empty() {
                continue;
            }
            if let Some((x, y)) = self.pages[i].packer.alloc(w, h) {
                return Some((i, x, y));
            }
        }
        // A released page comes back first.
        if let Some(i) = self.pages.iter().position(|p| p.mirror.is_empty()) {
            self.pages[i].reset_mirror();
            return self.pages[i].packer.alloc(w, h).map(|(x, y)| (i, x, y));
        }
        if self.pages.len() < MAX_PAGES {
            return self.new_page_alloc(w, h);
        }
        let victim = self
            .pages
            .iter()
            .enumerate()
            .filter(|(_, p)| p.last_used < self.frame)
            .min_by_key(|(_, p)| p.last_used)
            .map(|(i, _)| i);
        if let Some(i) = victim {
            self.clear_page(i);
            return self.pages[i].packer.alloc(w, h).map(|(x, y)| (i, x, y));
        }
        if self.pages.len() < HARD_MAX_PAGES {
            return self.new_page_alloc(w, h);
        }
        None
    }

    fn new_page_alloc(&mut self, w: u32, h: u32) -> Option<(usize, u32, u32)> {
        self.pages.push(AtlasPage::new());
        let i = self.pages.len() - 1;
        self.pages[i].last_used = self.frame;
        self.pages[i].packer.alloc(w, h).map(|(x, y)| (i, x, y))
    }

    fn clear_page(&mut self, i: usize) {
        let keys = std::mem::take(&mut self.pages[i].keys);
        for k in keys {
            self.map.remove(&k);
        }
        let p = &mut self.pages[i];
        p.packer.clear();
        p.reset_mirror();
        // The texture keeps stale texels, but every new slot is uploaded with its padding.
        p.last_used = self.frame;
        self.generation += 1;
        self.stats.evictions += 1;
    }

    fn ensure_texture(&mut self, i: usize) {
        let Some(ctx) = self.ctx.clone() else {
            return;
        };
        let Some(p) = self.pages.get_mut(i) else {
            return;
        };
        if p.texture.is_none() && !p.mirror.is_empty() {
            // Transparent page with the white block; glyphs already packed are still marked
            // dirty and go up with the next `sync` (a full conversion of the mirror would
            // cost 4M pixel conversions).
            let side = ATLAS_SIZE as usize;
            let mut pixels = vec![Color32::TRANSPARENT; side * side];
            for y in 0..WHITE as usize {
                pixels[y * side..y * side + WHITE as usize].fill(Color32::WHITE);
            }
            p.texture = Some(ctx.load_texture(
                format!("axentra-glyph-atlas-{i}"),
                ColorImage::new([side, side], pixels),
                TextureOptions::LINEAR,
            ));
            self.stats.uploaded_texels += u64::from(ATLAS_SIZE * ATLAS_SIZE);
        }
    }

    /// Upload new glyphs (call after building meshes, before the frame ends).
    pub(crate) fn sync(&mut self) {
        if self.ctx.is_none() {
            return;
        }
        for i in 0..self.pages.len() {
            if self.pages[i].mirror.is_empty() {
                continue;
            }
            if self.pages[i].texture.is_none() {
                self.ensure_texture(i);
            }
            let p = &mut self.pages[i];
            if p.full_upload {
                let image = p.region_image(0, 0, ATLAS_SIZE, ATLAS_SIZE);
                if let Some(t) = p.texture.as_mut() {
                    t.set(image, TextureOptions::LINEAR);
                }
                p.full_upload = false;
                p.packer.take_dirty();
                self.stats.uploaded_texels += u64::from(ATLAS_SIZE * ATLAS_SIZE);
                continue;
            }
            for [x, y, w, h] in p.packer.take_dirty() {
                let image = p.region_image(x, y, w, h);
                if let Some(t) = p.texture.as_mut() {
                    t.set_partial([x as usize, y as usize], image, TextureOptions::LINEAR);
                }
                self.stats.uploaded_texels += u64::from(w * h);
            }
        }
    }

    /// End of frame: release long-idle pages and recover from an overflow. Returns true
    /// when a repaint is needed (some glyphs could not be drawn this frame).
    pub(crate) fn end_frame(&mut self) -> bool {
        let mut repaint = false;
        if self.overflowed {
            self.overflowed = false;
            self.overflow_streak += 1;
            // Make room for next frame: clear the least recently used page.
            if let Some(i) = (0..self.pages.len()).min_by_key(|&i| self.pages[i].last_used) {
                self.clear_page(i);
            }
            repaint = self.overflow_streak <= 3;
        } else {
            self.overflow_streak = 0;
        }
        for i in 1..self.pages.len() {
            let idle = self.frame.saturating_sub(self.pages[i].last_used);
            if idle > IDLE_PAGE_FRAMES && !self.pages[i].mirror.is_empty() {
                self.clear_page(i);
                let p = &mut self.pages[i];
                p.mirror = Vec::new();
                p.texture = None;
                p.full_upload = false;
            }
        }
        self.frame += 1;
        repaint
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(gid: u16) -> GlyphKey {
        GlyphKey {
            face: FaceId(1),
            gid,
            ppem_q: 60,
            bin: 0,
            tone: Tone::OnLight,
        }
    }

    fn bitmap(w: u32, h: u32) -> GlyphBitmap {
        GlyphBitmap {
            width: w,
            height: h,
            left: 1,
            top: h as i32,
            alpha: vec![200; (w * h) as usize],
        }
    }

    #[test]
    fn packer_fills_shelves_and_reuses_heights() {
        let mut p = ShelfPacker::new(64, 64, 4);
        let a = p.alloc(10, 10).unwrap();
        let b = p.alloc(10, 9).unwrap();
        assert_eq!(a, (0, 4));
        assert_eq!(b, (10, 4), "similar height shares the shelf");
        let c = p.alloc(10, 30).unwrap();
        assert_eq!(
            c.1, 16,
            "taller rect opens a new shelf below (12 rounded rows)"
        );
        // Fill the first shelf's row.
        let mut n = 0;
        while p.alloc(10, 10).is_some_and(|r| r.1 == 4) {
            n += 1;
        }
        assert!(n >= 3);
        assert!(p.alloc(65, 1).is_none());
        assert!(p.alloc(0, 1).is_none());
        let dirty = p.take_dirty();
        assert!(!dirty.is_empty());
        assert!(p.take_dirty().is_empty(), "dirty ranges are taken once");
        p.clear();
        assert_eq!(p.alloc(10, 10), Some((0, 4)));
    }

    #[test]
    fn packer_never_overlaps() {
        let mut p = ShelfPacker::new(256, 256, 4);
        let mut rects = Vec::new();
        let mut seed = 12345u32;
        for _ in 0..2000 {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            let w = 2 + (seed >> 16) % 20;
            let h = 2 + (seed >> 8) % 24;
            if let Some((x, y)) = p.alloc(w, h) {
                assert!(x + w <= 256 && y + h <= 256 && y >= 4);
                rects.push((x, y, w, h));
            }
        }
        for (i, a) in rects.iter().enumerate() {
            for b in &rects[i + 1..] {
                let overlap =
                    a.0 < b.0 + b.2 && b.0 < a.0 + a.2 && a.1 < b.1 + b.3 && b.1 < a.1 + a.3;
                assert!(!overlap, "{a:?} overlaps {b:?}");
            }
        }
        assert!(rects.len() > 100);
    }

    #[test]
    fn glyphs_are_cached_by_key() {
        let mut atlas = GlyphAtlas::new();
        let mut calls = 0;
        let s1 = atlas
            .get(key(1), |_| {
                calls += 1;
                Some(bitmap(8, 10))
            })
            .unwrap();
        let s2 = atlas
            .get(key(1), |_| {
                calls += 1;
                Some(bitmap(8, 10))
            })
            .unwrap();
        assert_eq!(s1, s2);
        assert_eq!(calls, 1);
        // Different bin / ppem / tone are different masks.
        let mut k = key(1);
        k.bin = 2;
        let s3 = atlas.get(k, |_| Some(bitmap(8, 10))).unwrap();
        assert_ne!((s3.x, s3.y), (s1.x, s1.y));
        k.tone = Tone::OnDark;
        assert!(atlas.get(k, |_| Some(bitmap(8, 10))).is_some());
        assert_eq!(atlas.stats().glyphs, 3);
        // Empty glyphs are remembered too.
        let mut empty_calls = 0;
        assert!(
            atlas
                .get(key(2), |_| {
                    empty_calls += 1;
                    None
                })
                .is_none()
        );
        assert!(
            atlas
                .get(key(2), |_| {
                    empty_calls += 1;
                    None
                })
                .is_none()
        );
        assert_eq!(empty_calls, 1);
    }

    #[test]
    fn mask_is_written_with_padding_and_tone() {
        let mut atlas = GlyphAtlas::new();
        let s = atlas.get(key(3), |_| Some(bitmap(3, 2))).unwrap();
        let p = &atlas.pages[0];
        let at = |x: u32, y: u32| p.mirror[(y * ATLAS_SIZE + x) as usize];
        let x = u32::from(s.x);
        let y = u32::from(s.y);
        assert_eq!(at(x, y), tone_lut(Tone::OnLight)[200]);
        assert_eq!(at(x - 1, y), 0, "left padding");
        assert_eq!(at(x + 3, y), 0, "right padding");
        assert_eq!(at(x, y + 2), 0, "bottom padding");
        assert_eq!(at(1, 1), 255, "white block");
        // UVs address the mask exactly.
        let uv = s.uv();
        assert!((uv.min.x * ATLAS_SIZE as f32 - x as f32).abs() < 1e-3);
        assert!((uv.width() * ATLAS_SIZE as f32 - 3.0).abs() < 1e-3);
    }

    #[test]
    fn huge_and_invalid_masks_are_not_drawn() {
        let mut atlas = GlyphAtlas::new();
        assert!(atlas.get(key(4), |_| Some(bitmap(MAX_SLOT, 4))).is_none());
        let bad = GlyphBitmap {
            width: 4,
            height: 4,
            left: 0,
            top: 0,
            alpha: vec![1; 3],
        };
        assert!(atlas.get(key(5), |_| Some(bad)).is_none());
    }

    #[test]
    fn lru_evicts_pages_not_used_this_frame() {
        let mut atlas = GlyphAtlas::new();
        // 1022 px masks (1024 padded): one shelf of two per page.
        let big = |_: &GlyphKey| Some(bitmap(1022, 1022));
        let mut gid = 0u16;
        let mut fill_page = |atlas: &mut GlyphAtlas| {
            for _ in 0..2 {
                gid += 1;
                assert!(atlas.get(key(gid), big).is_some());
            }
            atlas.end_frame();
        };
        for _ in 0..MAX_PAGES {
            fill_page(&mut atlas);
        }
        assert_eq!(atlas.stats().pages, MAX_PAGES);
        let gen0 = atlas.generation();
        // Page 0 was used longest ago: touching page 1..3 and then needing room evicts 0.
        atlas.touch(0b1110);
        gid += 1;
        let s = atlas.get(key(gid), big).unwrap();
        assert_eq!(s.page, 0);
        assert_eq!(atlas.generation(), gen0 + 1);
        assert_eq!(atlas.stats().evictions, 1);
        // The evicted glyphs are gone; the others stay.
        let mut called = false;
        atlas.get(key(1), |_| {
            called = true;
            Some(bitmap(1022, 1022))
        });
        assert!(called, "glyph 1 lived on the evicted page");
    }

    #[test]
    fn pages_used_this_frame_are_never_evicted() {
        let mut atlas = GlyphAtlas::new();
        let big = |_: &GlyphKey| Some(bitmap(1022, 1022));
        let mut placed = 0;
        for gid in 1..=(2 * HARD_MAX_PAGES as u16 + 3) {
            if atlas.get(key(gid), big).is_some() {
                placed += 1;
            }
        }
        // All in one frame: grows to the hard maximum, then refuses instead of evicting.
        assert_eq!(placed, 2 * HARD_MAX_PAGES);
        assert_eq!(atlas.stats().evictions, 0);
        assert!(atlas.end_frame(), "overflow asks for a repaint");
        assert_eq!(atlas.stats().evictions, 1);
        // Next frame there is room again.
        assert!(atlas.get(key(999), big).is_some());
    }

    #[test]
    fn tone_luts_are_monotonic_and_end_exactly() {
        for tone in [Tone::OnLight, Tone::OnDark] {
            let lut = tone_lut(tone);
            assert_eq!(lut[0], 0);
            assert_eq!(lut[255], 255);
            assert!(lut.windows(2).all(|w| w[0] <= w[1]));
        }
        assert!(tone_lut(Tone::OnDark)[128] > tone_lut(Tone::OnLight)[128]);
    }
}
