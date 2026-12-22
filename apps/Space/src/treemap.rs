//! Squarified treemap layout and cushion shading (van Wijk & van de Wetering).

use crate::scan::Tree;

#[derive(Clone, Copy, Default, Debug)]
pub struct R {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// Lays out every node; `rects[i]` is node i's rectangle (zero if not visible).
pub fn layout(tree: &Tree, w: f64, h: f64) -> Vec<R> {
    let mut rects = vec![R::default(); tree.nodes.len()];
    rects[0] = R {
        x: 0.0,
        y: 0.0,
        w,
        h,
    };
    let mut stack = vec![0u32];
    let mut kids: Vec<(u32, f64)> = Vec::new();
    while let Some(i) = stack.pop() {
        let r = rects[i as usize];
        if r.w < 0.5 || r.h < 0.5 {
            continue;
        }
        kids.clear();
        kids.extend(
            tree.children(i)
                .map(|c| (c, tree.nodes[c as usize].size as f64))
                .filter(|k| k.1 > 0.0),
        );
        if kids.is_empty() {
            continue;
        }
        // Deletions can leave siblings slightly unsorted.
        kids.sort_by(|a, b| b.1.total_cmp(&a.1));
        squarify(&kids, r, &mut rects);
        stack.extend(
            kids.iter()
                .filter(|k| tree.nodes[k.0 as usize].is_dir())
                .map(|k| k.0),
        );
    }
    rects
}

fn worst(sum: f64, max: f64, min: f64, side: f64) -> f64 {
    let s2 = sum * sum;
    let w2 = side * side;
    (w2 * max / s2).max(s2 / (w2 * min))
}

fn squarify(kids: &[(u32, f64)], r: R, rects: &mut [R]) {
    let total: f64 = kids.iter().map(|k| k.1).sum();
    let scale = r.w * r.h / total;
    let mut rect = r;
    let mut i = 0;
    while i < kids.len() {
        let side = rect.w.min(rect.h);
        let max = kids[i].1 * scale;
        let mut sum = max;
        let mut best = worst(sum, max, max, side);
        let mut j = i + 1;
        while j < kids.len() {
            let a = kids[j].1 * scale;
            let wr = worst(sum + a, max, a, side);
            if wr > best {
                break;
            }
            best = wr;
            sum += a;
            j += 1;
        }
        // Row i..j along the short side.
        if rect.w >= rect.h {
            let col = if j == kids.len() {
                rect.w
            } else {
                sum / rect.h
            };
            let mut y = rect.y;
            for k in &kids[i..j] {
                let hh = k.1 * scale / sum * rect.h;
                rects[k.0 as usize] = R {
                    x: rect.x,
                    y,
                    w: col,
                    h: hh,
                };
                y += hh;
            }
            rect.x += col;
            rect.w -= col;
        } else {
            let row = if j == kids.len() {
                rect.h
            } else {
                sum / rect.w
            };
            let mut x = rect.x;
            for k in &kids[i..j] {
                let ww = k.1 * scale / sum * rect.w;
                rects[k.0 as usize] = R {
                    x,
                    y: rect.y,
                    w: ww,
                    h: row,
                };
                x += ww;
            }
            rect.y += row;
            rect.h -= row;
        }
        i = j;
    }
}

const H0: f64 = 0.40;
const F: f64 = 0.86;
const IA: f64 = 0.32;
const IS: f64 = 0.68;

fn ridge(x1: f64, x2: f64, h: f64, s1: &mut f64, s2: &mut f64) {
    let d = x2 - x1;
    if d > 0.0 {
        *s1 += 4.0 * h * (x2 + x1) / d;
        *s2 -= 4.0 * h / d;
    }
}

/// RGBA texture pixels and the node painted at each pixel for O(1) picking.
pub fn render(
    tree: &Tree,
    rects: &[R],
    w: usize,
    h: usize,
    dir_color: [u8; 3],
) -> (Vec<u8>, Vec<u32>) {
    let mut ids = vec![0u32; w * h];
    let mut px = vec![0u8; w * h * 4];
    for p in px.chunks_exact_mut(4) {
        p.copy_from_slice(&[15, 23, 33, 255]);
    }
    // Light from the upper left.
    let (lx, ly, lz) = {
        let (x, y, z) = (-1.6f64, -2.4, 8.0);
        let n = (x * x + y * y + z * z).sqrt();
        (x / n, y / n, z / n)
    };
    // (node, surface [s1x, s2x, s1y, s2y], height)
    let mut stack = vec![(0u32, [0.0f64; 4], H0)];
    while let Some((i, mut s, hgt)) = stack.pop() {
        let r = rects[i as usize];
        if r.w <= 0.0 || r.h <= 0.0 {
            continue;
        }
        let [s0, s1, s2, s3] = &mut s;
        ridge(r.x, r.x + r.w, hgt, s0, s1);
        ridge(r.y, r.y + r.h, hgt, s2, s3);
        let node = &tree.nodes[i as usize];
        let leaf = !node.is_dir()
            || r.w < 2.0
            || r.h < 2.0
            || tree.children(i).all(|c| rects[c as usize].w <= 0.0);
        if !leaf {
            for c in tree.children(i) {
                stack.push((c, s, hgt * F));
            }
            continue;
        }
        let col = if node.is_dir() {
            dir_color
        } else {
            tree.exts[node.ext as usize].color
        };
        let x0 = (r.x - 0.5).ceil().clamp(0.0, w as f64) as usize;
        let x1 = (((r.x + r.w - 0.5).ceil()).min(w as f64)).max(0.0) as usize;
        let y0 = ((r.y - 0.5).ceil().max(0.0)) as usize;
        let y1 = (((r.y + r.h - 0.5).ceil()).min(h as f64)).max(0.0) as usize;
        for y in y0..y1 {
            let fy = y as f64 + 0.5;
            let ny = -(2.0 * s[3] * fy + s[2]);
            let row = y * w;
            ids[row + x0..row + x1].fill(i);
            for x in x0..x1 {
                let fx = x as f64 + 0.5;
                let nx = -(2.0 * s[1] * fx + s[0]);
                let cos = (nx * lx + ny * ly + lz) / (nx * nx + ny * ny + 1.0).sqrt();
                let it = IA + IS * cos.max(0.0);
                let o = (row + x) * 4;
                for c in 0..3 {
                    px[o + c] = (col[c] as f64 * it).min(255.0) as u8;
                }
            }
        }
    }
    (px, ids)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn squarify_fills_area() {
        let kids: Vec<(u32, f64)> = [6.0, 6.0, 4.0, 3.0, 2.0, 2.0, 1.0]
            .iter()
            .enumerate()
            .map(|(i, &s)| (i as u32, s))
            .collect();
        let mut rects = vec![R::default(); 7];
        squarify(
            &kids,
            R {
                x: 0.0,
                y: 0.0,
                w: 6.0,
                h: 4.0,
            },
            &mut rects,
        );
        let area: f64 = rects.iter().map(|r| r.w * r.h).sum();
        assert!((area - 24.0).abs() < 1e-9);
        for (k, r) in kids.iter().zip(&rects) {
            assert!((r.w * r.h - k.1).abs() < 1e-9);
            assert!(
                r.x >= -1e-9 && r.y >= -1e-9 && r.x + r.w <= 6.0 + 1e-9 && r.y + r.h <= 4.0 + 1e-9
            );
        }
    }
}
