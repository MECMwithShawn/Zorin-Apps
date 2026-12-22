//! egui back end: display lists -> cached meshes.
//!
//! A page's display list becomes chunks of up to [`CHUNK_PRIMS`] primitives. Each chunk
//! holds meshes (glyphs, fills and lines share an atlas texture through its white block,
//! so one mesh keeps their paint order) and picture slots (drawn each frame from the
//! image cache, which may still be decoding). Chunks carry their bounds so the parts of a
//! page outside the visible area are culled without rebuilding anything.
//!
//! Meshes are built in page-local logical points with the page origin snapped to the
//! device pixel grid, so scrolling only translates them (a copy, cached per origin) and
//! never re-snaps glyphs.

use std::collections::HashMap;
use std::sync::Arc;

use aw_model::ImageId;
use aw_text::FontSystem;
use eframe::egui::epaint::{PathShape, TessellationOptions, Tessellator, Vertex};
use eframe::egui::{Color32, Mesh, Pos2, Rect, Shape, Stroke, pos2};

use super::atlas::{ATLAS_SIZE, GlyphAtlas, white_uv};
use super::scene::{GlyphPrim, Prim};

/// Primitives per chunk (culling granularity).
pub(crate) const CHUNK_PRIMS: usize = 384;
/// Cached pages kept at most.
const MAX_CACHED_PAGES: usize = 48;
/// Cached pages unused this many frames are dropped.
const IDLE_FRAMES: u64 = 90;

pub(crate) enum Op {
    Mesh {
        base: Arc<Mesh>,
        placed: Option<(Pos2, Arc<Mesh>)>,
    },
    Image {
        /// Page-local logical points.
        rect: Rect,
        image: ImageId,
        fade: Option<Color32>,
        /// Visible part (page-local logical points), for cropped pictures.
        clip: Option<Rect>,
    },
}

pub(crate) struct Chunk {
    /// Page-local logical points.
    pub bounds: Rect,
    pub ops: Vec<Op>,
}

/// One page's meshes for one set of paint parameters.
pub(crate) struct CachedPage {
    pub under: Vec<Chunk>,
    pub ink: Vec<Chunk>,
    atlas_generation: u64,
    atlas_pages: u64,
    /// Some glyph could not be placed (atlas exhausted): rebuild next frame.
    complete: bool,
    last_used: u64,
}

/// Counters for diagnostics and tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MeshStats {
    /// Pages whose meshes were built.
    pub pages_built: u64,
    /// Pages drawn from cached meshes.
    pub pages_reused: u64,
    /// Mesh chunks skipped because they were outside the clip rectangle.
    pub chunks_culled: u64,
    /// Pages currently cached.
    pub cached_pages: usize,
}

pub(crate) struct MeshCache {
    pages: HashMap<u64, CachedPage>,
    stats: MeshStats,
}

impl MeshCache {
    pub(crate) fn new() -> Self {
        Self {
            pages: HashMap::new(),
            stats: MeshStats::default(),
        }
    }

    pub(crate) fn stats(&self) -> MeshStats {
        MeshStats {
            cached_pages: self.pages.len(),
            ..self.stats
        }
    }

    pub(crate) fn clear(&mut self) {
        self.pages.clear();
    }

    /// The cached page for `key`, rebuilt with `build` when missing or stale.
    pub(crate) fn get(
        &mut self,
        key: u64,
        atlas: &mut GlyphAtlas,
        build: impl FnOnce(&mut GlyphAtlas) -> CachedPage,
    ) -> &mut CachedPage {
        let frame = atlas.frame();
        let valid = self
            .pages
            .get(&key)
            .is_some_and(|p| p.complete && p.atlas_generation == atlas.generation());
        if valid {
            self.stats.pages_reused += 1;
        } else {
            self.stats.pages_built += 1;
            let page = build(atlas);
            self.pages.insert(key, page);
        }
        let page = self.pages.get_mut(&key).expect("inserted above");
        atlas.touch(page.atlas_pages);
        page.last_used = frame;
        page
    }

    pub(crate) fn count_culled(&mut self, n: u64) {
        self.stats.chunks_culled += n;
    }

    pub(crate) fn end_frame(&mut self, frame: u64) {
        self.pages
            .retain(|_, p| frame.saturating_sub(p.last_used) <= IDLE_FRAMES);
        if self.pages.len() > MAX_CACHED_PAGES {
            let mut ages: Vec<(u64, u64)> =
                self.pages.iter().map(|(k, p)| (p.last_used, *k)).collect();
            ages.sort_unstable();
            for (_, k) in ages.iter().take(self.pages.len() - MAX_CACHED_PAGES) {
                self.pages.remove(k);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Building
// ---------------------------------------------------------------------------

enum BuildOp {
    Mesh {
        page: u16,
        mesh: Mesh,
    },
    Image {
        rect: Rect,
        image: ImageId,
        fade: Option<Color32>,
        clip: Option<Rect>,
    },
}

/// Ops of one chunk being built. Glyphs may go into any mesh of their atlas page since
/// `seg_start` (glyphs never overlap one another in a way that order matters), fills and
/// strokes go into the last mesh (any page has the white block), and pictures split the
/// sequence.
struct Ops {
    ops: Vec<BuildOp>,
    seg_start: usize,
}

impl Ops {
    fn any_mesh(&mut self, atlas: &mut GlyphAtlas, used: &mut u64) -> &mut Mesh {
        if !matches!(self.ops.last(), Some(BuildOp::Mesh { .. })) {
            atlas.ensure_page();
            self.ops.push(BuildOp::Mesh {
                page: 0,
                mesh: Mesh::default(),
            });
            *used |= 1;
        }
        self.seg_start = self.ops.len() - 1;
        match self.ops.last_mut() {
            Some(BuildOp::Mesh { mesh, .. }) => mesh,
            _ => unreachable!("a mesh was pushed above"),
        }
    }

    fn page_mesh(&mut self, page: u16) -> &mut Mesh {
        let found = self.ops[self.seg_start.min(self.ops.len())..]
            .iter()
            .position(|op| matches!(op, BuildOp::Mesh { page: p, .. } if *p == page))
            .map(|i| i + self.seg_start);
        let index = match found {
            Some(i) => i,
            None => {
                self.ops.push(BuildOp::Mesh {
                    page,
                    mesh: Mesh::default(),
                });
                self.ops.len() - 1
            }
        };
        match &mut self.ops[index] {
            BuildOp::Mesh { mesh, .. } => mesh,
            BuildOp::Image { .. } => unreachable!("index points at a mesh"),
        }
    }
}

/// Build one layer's chunks. `ppp` = device pixels per logical point.
pub(crate) fn build_chunks(
    prims: &[Prim],
    atlas: &mut GlyphAtlas,
    fonts: &FontSystem,
    ppp: f32,
    used_pages: &mut u64,
    complete: &mut bool,
) -> Vec<Chunk> {
    let inv = 1.0 / ppp;
    let white = Rect::from_min_max(white_uv(), white_uv());
    let mut tess = Tessellator::new(
        ppp,
        TessellationOptions::default(),
        [ATLAS_SIZE as usize; 2],
        Vec::new(),
    );
    let mut chunks = Vec::with_capacity(prims.len() / CHUNK_PRIMS + 1);
    for group in prims.chunks(CHUNK_PRIMS) {
        let mut ops = Ops {
            ops: Vec::new(),
            seg_start: 0,
        };
        for prim in group {
            match prim {
                Prim::Rect { rect, color } => {
                    let r = Rect::from_min_max(
                        pos2(rect.min.x * inv, rect.min.y * inv),
                        pos2(rect.max.x * inv, rect.max.y * inv),
                    );
                    ops.any_mesh(atlas, used_pages)
                        .add_rect_with_uv(r, white, *color);
                }
                Prim::Path {
                    points,
                    width,
                    color,
                } => {
                    if points.len() < 2 {
                        continue;
                    }
                    let pts: Vec<Pos2> = points
                        .iter()
                        .map(|p| pos2(p[0] * inv, p[1] * inv))
                        .collect();
                    let mut tmp = Mesh::default();
                    tess.tessellate_path(
                        &PathShape::line(pts, Stroke::new(width * inv, *color)),
                        &mut tmp,
                    );
                    let uv = white_uv();
                    for v in &mut tmp.vertices {
                        v.uv = uv;
                    }
                    ops.any_mesh(atlas, used_pages).append(tmp);
                }
                Prim::Glyph(g) => {
                    let slot = atlas.get(g.key, |k| {
                        fonts.rasterize(k.face, k.gid, k.ppem(), k.subpixel())
                    });
                    let Some(slot) = slot else {
                        if atlas.overflowed() {
                            *complete = false;
                        }
                        continue;
                    };
                    if slot.page < 64 {
                        *used_pages |= 1 << slot.page;
                    }
                    glyph_quad(ops.page_mesh(slot.page), g, &slot, inv);
                }
                Prim::Image {
                    rect,
                    image,
                    fade,
                    clip,
                } => {
                    let logical = |r: &Rect| {
                        Rect::from_min_max(
                            pos2(r.min.x * inv, r.min.y * inv),
                            pos2(r.max.x * inv, r.max.y * inv),
                        )
                    };
                    ops.ops.push(BuildOp::Image {
                        rect: logical(rect),
                        image: *image,
                        fade: *fade,
                        clip: clip.as_ref().map(logical),
                    });
                    ops.seg_start = ops.ops.len();
                }
                Prim::Shape(shape) => {
                    let mesh = ops.any_mesh(atlas, used_pages);
                    super::shapes::tessellate(shape, &mut tess, inv, white_uv(), mesh);
                }
            }
        }
        let mut bounds = Rect::NOTHING;
        let mut out = Vec::with_capacity(ops.ops.len());
        for op in ops.ops {
            match op {
                BuildOp::Mesh { page, mut mesh } => {
                    if mesh.is_empty() {
                        continue;
                    }
                    let Some(tex) = atlas.texture_id(page) else {
                        continue;
                    };
                    mesh.texture_id = tex;
                    bounds = bounds.union(mesh.calc_bounds());
                    out.push(Op::Mesh {
                        base: Arc::new(mesh),
                        placed: None,
                    });
                }
                BuildOp::Image {
                    rect,
                    image,
                    fade,
                    clip,
                } => {
                    bounds = bounds.union(clip.unwrap_or(rect));
                    out.push(Op::Image {
                        rect,
                        image,
                        fade,
                        clip,
                    });
                }
            }
        }
        if !out.is_empty() {
            chunks.push(Chunk { bounds, ops: out });
        }
    }
    chunks
}

/// Add one glyph quad (device px prim, logical output).
pub(crate) fn glyph_quad(mesh: &mut Mesh, g: &GlyphPrim, slot: &super::atlas::Slot, inv: f32) {
    let sc = g.scale;
    let x0 = g.x + slot.left as f32 * sc;
    let y0 = g.baseline - slot.top as f32 * sc;
    let x1 = x0 + f32::from(slot.w) * sc;
    let y1 = y0 + f32::from(slot.h) * sc;
    let uv = slot.uv();
    if g.skew == 0.0 {
        mesh.add_rect_with_uv(
            Rect::from_min_max(pos2(x0 * inv, y0 * inv), pos2(x1 * inv, y1 * inv)),
            uv,
            g.color,
        );
        return;
    }
    // Synthetic italic the rasteriser did not apply: shear about the baseline.
    let dx_top = g.skew * (g.baseline - y0);
    let dx_bottom = g.skew * (g.baseline - y1);
    let idx = mesh.vertices.len() as u32;
    let v = |x: f32, y: f32, u: Pos2| Vertex {
        pos: pos2(x * inv, y * inv),
        uv: u,
        color: g.color,
    };
    mesh.vertices.extend_from_slice(&[
        v(x0 + dx_top, y0, uv.left_top()),
        v(x1 + dx_top, y0, uv.right_top()),
        v(x0 + dx_bottom, y1, uv.left_bottom()),
        v(x1 + dx_bottom, y1, uv.right_bottom()),
    ]);
    mesh.indices
        .extend_from_slice(&[idx, idx + 1, idx + 2, idx + 2, idx + 1, idx + 3]);
}

/// Build a whole page (both layers).
pub(crate) fn build_page(
    scene: &super::scene::Scene,
    atlas: &mut GlyphAtlas,
    fonts: &FontSystem,
    ppp: f32,
) -> CachedPage {
    let mut used = 0u64;
    let mut complete = true;
    let under = build_chunks(&scene.under, atlas, fonts, ppp, &mut used, &mut complete);
    let ink = build_chunks(&scene.ink, atlas, fonts, ppp, &mut used, &mut complete);
    CachedPage {
        under,
        ink,
        atlas_generation: atlas.generation(),
        atlas_pages: used,
        complete,
        last_used: atlas.frame(),
    }
}

/// Draws one picture: `(rect in logical points, image, fade, clip, output)`.
pub(crate) type ImageDraw<'a> =
    &'a mut dyn FnMut(Rect, ImageId, Option<Color32>, Option<Rect>, &mut Vec<Shape>);

/// Emit the visible chunks of one layer at `origin` (logical points, device-aligned).
/// Pictures are handed to `image`, which appends their shapes.
pub(crate) fn emit(
    chunks: &mut [Chunk],
    origin: Pos2,
    clip: Rect,
    out: &mut Vec<Shape>,
    image: ImageDraw<'_>,
) -> u64 {
    let offset = origin.to_vec2();
    let mut culled = 0;
    for chunk in chunks {
        if !chunk.bounds.translate(offset).intersects(clip) {
            culled += 1;
            continue;
        }
        for op in &mut chunk.ops {
            match op {
                Op::Mesh { base, placed } => {
                    let mesh = match placed {
                        Some((o, m)) if *o == origin => m.clone(),
                        _ => {
                            let mut m = (**base).clone();
                            m.translate(offset);
                            let m = Arc::new(m);
                            *placed = Some((origin, m.clone()));
                            m
                        }
                    };
                    out.push(Shape::Mesh(mesh));
                }
                Op::Image {
                    rect,
                    image: id,
                    fade,
                    clip,
                } => {
                    let clip = clip.map(|c| c.translate(offset));
                    image(rect.translate(offset), *id, *fade, clip, out);
                }
            }
        }
    }
    culled
}

/// Convert device-pixel primitives (picture placeholders, absolute device px) into egui
/// shapes; `inv` = logical points per device pixel.
pub(crate) fn prims_to_shapes(prims: &[Prim], inv: f32, out: &mut Vec<Shape>) {
    for p in prims {
        match p {
            Prim::Rect { rect, color } => out.push(Shape::rect_filled(
                Rect::from_min_max(
                    pos2(rect.min.x * inv, rect.min.y * inv),
                    pos2(rect.max.x * inv, rect.max.y * inv),
                ),
                0.0,
                *color,
            )),
            Prim::Path {
                points,
                width,
                color,
            } if points.len() >= 2 => out.push(Shape::line(
                points
                    .iter()
                    .map(|p| pos2(p[0] * inv, p[1] * inv))
                    .collect(),
                Stroke::new(width * inv, *color),
            )),
            _ => {}
        }
    }
}
