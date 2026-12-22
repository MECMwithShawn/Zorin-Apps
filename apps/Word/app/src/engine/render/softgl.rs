//! Test-only software rasteriser for egui output.
//!
//! Applies `TexturesDelta`s and draws tessellated `ClippedPrimitive`s the way egui_glow
//! does (premultiplied sRGB vertex colour × bilinear texture sample, blended with
//! `ONE, ONE_MINUS_SRC_ALPHA`, scissored to the clip rectangle), so the egui path of the
//! renderer — atlas uploads, UVs, snapping, paint order — can be checked pixel by pixel
//! without a GPU.

use std::collections::HashMap;

use eframe::egui::Color32;
use eframe::egui::epaint::{
    ClippedPrimitive, ImageData, Primitive, TextureId, textures::TexturesDelta,
};

struct Texture {
    w: usize,
    h: usize,
    px: Vec<Color32>,
}

#[derive(Default)]
pub(crate) struct SoftGl {
    textures: HashMap<TextureId, Texture>,
}

impl SoftGl {
    pub(crate) fn apply(&mut self, delta: &TexturesDelta) {
        for (id, deltas) in &delta.set {
            for d in deltas {
                let ImageData::Color(img) = &d.image;
                let [w, h] = img.size;
                match d.pos {
                    None => {
                        self.textures.insert(
                            *id,
                            Texture {
                                w,
                                h,
                                px: img.pixels.clone(),
                            },
                        );
                    }
                    Some([x, y]) => {
                        let Some(t) = self.textures.get_mut(id) else {
                            panic!("partial update of unknown texture {id:?}");
                        };
                        assert!(x + w <= t.w && y + h <= t.h, "partial update out of bounds");
                        for row in 0..h {
                            let dst = (y + row) * t.w + x;
                            t.px[dst..dst + w].copy_from_slice(&img.pixels[row * w..(row + 1) * w]);
                        }
                    }
                }
            }
        }
        for id in &delta.free {
            self.textures.remove(id);
        }
    }

    fn sample(&self, id: TextureId, u: f32, v: f32) -> [f32; 4] {
        let Some(t) = self.textures.get(&id) else {
            return [255.0; 4];
        };
        let x = (u * t.w as f32 - 0.5).clamp(0.0, t.w as f32 - 1.0);
        let y = (v * t.h as f32 - 0.5).clamp(0.0, t.h as f32 - 1.0);
        let (x0, y0) = (x.floor() as usize, y.floor() as usize);
        let (x1, y1) = ((x0 + 1).min(t.w - 1), (y0 + 1).min(t.h - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let p = |x: usize, y: usize| t.px[y * t.w + x].to_array().map(f32::from);
        let (a, b, c, d) = (p(x0, y0), p(x1, y0), p(x0, y1), p(x1, y1));
        let mut out = [0.0; 4];
        for k in 0..4 {
            let top = a[k] * (1.0 - fx) + b[k] * fx;
            let bottom = c[k] * (1.0 - fx) + d[k] * fx;
            out[k] = top * (1.0 - fy) + bottom * fy;
        }
        out
    }

    /// Render `prims` into a `w × h` device-pixel image over `bg`.
    pub(crate) fn render(
        &self,
        prims: &[ClippedPrimitive],
        ppp: f32,
        w: usize,
        h: usize,
        bg: Color32,
    ) -> Vec<Color32> {
        let mut fb = vec![bg; w * h];
        for cp in prims {
            let Primitive::Mesh(mesh) = &cp.primitive else {
                continue;
            };
            let clip = cp.clip_rect;
            let sx0 = (clip.min.x * ppp).round().max(0.0) as i64;
            let sy0 = (clip.min.y * ppp).round().max(0.0) as i64;
            let sx1 = ((clip.max.x * ppp).round() as i64).min(w as i64);
            let sy1 = ((clip.max.y * ppp).round() as i64).min(h as i64);
            for tri in mesh.indices.as_chunks::<3>().0 {
                let v = [
                    &mesh.vertices[tri[0] as usize],
                    &mesh.vertices[tri[1] as usize],
                    &mesh.vertices[tri[2] as usize],
                ];
                let p = v.map(|v| [v.pos.x * ppp, v.pos.y * ppp]);
                let area = (p[1][0] - p[0][0]) * (p[2][1] - p[0][1])
                    - (p[2][0] - p[0][0]) * (p[1][1] - p[0][1]);
                if area.abs() < 1e-9 {
                    continue;
                }
                let minx =
                    (p.iter().map(|q| q[0]).fold(f32::MAX, f32::min).floor() as i64).max(sx0);
                let maxx = (p.iter().map(|q| q[0]).fold(f32::MIN, f32::max).ceil() as i64).min(sx1);
                let miny =
                    (p.iter().map(|q| q[1]).fold(f32::MAX, f32::min).floor() as i64).max(sy0);
                let maxy = (p.iter().map(|q| q[1]).fold(f32::MIN, f32::max).ceil() as i64).min(sy1);
                for y in miny..maxy {
                    for x in minx..maxx {
                        // Sample slightly off the centre so a pixel centre never lies
                        // exactly on an edge shared by two triangles (drawn once).
                        let (cx, cy) = (x as f32 + 0.5 + 1.0e-4, y as f32 + 0.5 + 1.7e-4);
                        let e = |a: [f32; 2], b: [f32; 2]| {
                            (b[0] - a[0]) * (cy - a[1]) - (b[1] - a[1]) * (cx - a[0])
                        };
                        let w0 = e(p[1], p[2]) / area;
                        let w1 = e(p[2], p[0]) / area;
                        let w2 = e(p[0], p[1]) / area;
                        if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                            continue;
                        }
                        let u = w0 * v[0].uv.x + w1 * v[1].uv.x + w2 * v[2].uv.x;
                        let vv = w0 * v[0].uv.y + w1 * v[1].uv.y + w2 * v[2].uv.y;
                        let c = |k: usize| {
                            w0 * f32::from(v[0].color.to_array()[k])
                                + w1 * f32::from(v[1].color.to_array()[k])
                                + w2 * f32::from(v[2].color.to_array()[k])
                        };
                        let t = self.sample(mesh.texture_id, u, vv);
                        let src: [f32; 4] = std::array::from_fn(|k| c(k) * t[k] / 255.0);
                        let d = &mut fb[y as usize * w + x as usize];
                        let da = d.to_array().map(f32::from);
                        let inv = 1.0 - src[3] / 255.0;
                        let o: [u8; 4] = std::array::from_fn(|k| {
                            (src[k] + da[k] * inv).round().clamp(0.0, 255.0) as u8
                        });
                        *d = Color32::from_rgba_premultiplied(o[0], o[1], o[2], o[3]);
                    }
                }
            }
        }
        fb
    }
}
