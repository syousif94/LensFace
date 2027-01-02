//! A small anti-aliased polygon rasteriser over an RGB888 frame.
//!
//! Coverage is computed with 4 sub-scanlines per pixel row and exact horizontal span coverage,
//! using the non-zero winding rule (the same rule HTML canvas `fill()` uses). Shapes here are a
//! few dozen to a few hundred vertices, so this is fast enough to redraw the whole face each frame.

use alloc::vec;
use alloc::vec::Vec;

use crate::config::Rgb;

pub type Pt = (f32, f32);

/// Inclusive row range touched by a draw, or `None`.
pub type Rows = Option<(usize, usize)>;

#[inline]
pub fn union_rows(a: Rows, b: Rows) -> Rows {
    match (a, b) {
        (Some(a), Some(b)) => Some((a.0.min(b.0), a.1.max(b.1))),
        (a, None) => a,
        (None, b) => b,
    }
}

/// RGB888 working frame. The firmware converts rows to RGB565 while streaming them to the panel.
pub struct Frame {
    pub w: usize,
    pub h: usize,
    pub px: Vec<[u8; 3]>,
}

impl Frame {
    pub fn new(w: usize, h: usize) -> Self {
        Self { w, h, px: vec![[0; 3]; w * h] }
    }

    /// The picture for sending: `LFS1`, width and height (16 bits each, low byte first), then runs
    /// of one colour, each a length (16 bits, low byte first) and its red, green and blue.
    pub fn packed(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(32 * 1024);
        out.extend_from_slice(b"LFS1");
        out.extend_from_slice(&(self.w as u16).to_le_bytes());
        out.extend_from_slice(&(self.h as u16).to_le_bytes());
        let mut px = self.px.iter();
        let Some(mut run) = px.next().copied() else { return out };
        let mut n: u16 = 1;
        for &p in px {
            if p == run && n < u16::MAX {
                n += 1;
            } else {
                out.extend_from_slice(&n.to_le_bytes());
                out.extend_from_slice(&run);
                (run, n) = (p, 1);
            }
        }
        out.extend_from_slice(&n.to_le_bytes());
        out.extend_from_slice(&run);
        out
    }

    pub fn clear(&mut self, c: Rgb) {
        let v = [c.0, c.1, c.2];
        for p in self.px.iter_mut() {
            *p = v;
        }
    }

    #[inline]
    pub fn get(&self, x: usize, y: usize) -> [u8; 3] {
        self.px[y * self.w + x]
    }

    /// Write one row as big-endian RGB565 (the byte order the CO5300 expects over QSPI).
    pub fn row_rgb565_be(&self, y: usize, out: &mut [u8]) {
        let row = &self.px[y * self.w..(y + 1) * self.w];
        for (p, o) in row.iter().zip(out.chunks_exact_mut(2)) {
            let v: u16 = ((p[0] as u16 >> 3) << 11) | ((p[1] as u16 >> 2) << 5) | (p[2] as u16 >> 3);
            o[0] = (v >> 8) as u8;
            o[1] = v as u8;
        }
    }
}

/// How a covered pixel is painted. `a` is extra opacity multiplied with coverage.
#[derive(Clone, Copy, Debug)]
pub enum Paint {
    /// Normal "source-over" blend.
    Over(Rgb, f32),
    /// Additive ("lighter") blend.
    Add(Rgb, f32),
    /// Blend a single channel (0 = R, 1 = G, 2 = B) towards `value`. Used for the colour fringe:
    /// each channel is drawn at its own lens scale, so edges split into red/green/blue.
    Channel(u8, u8),
}

/// Full coverage in [`Raster::fill_with`]'s integer coverage units.
pub const COV_ONE: u32 = 256;

#[inline]
pub fn lerp_u8(a: u8, b: u8, t: f32) -> u8 {
    lerp_u8i(a, b, ((t * 256.0) as i32).clamp(0, 256) as u32)
}

/// Blend with `t` in 0..=256 (float->int conversions are expensive on the ESP32-S3).
#[inline]
pub fn lerp_u8i(a: u8, b: u8, t: u32) -> u8 {
    (a as i32 + (((b as i32 - a as i32) * t as i32 + 128) >> 8)) as u8
}

#[inline]
pub fn paint_px(p: &mut [u8; 3], paint: Paint, cov: f32) {
    match paint {
        Paint::Over(c, a) => {
            let t = cov * a;
            p[0] = lerp_u8(p[0], c.0, t);
            p[1] = lerp_u8(p[1], c.1, t);
            p[2] = lerp_u8(p[2], c.2, t);
        }
        Paint::Add(c, a) => {
            let t = cov * a;
            p[0] = (p[0] as f32 + c.0 as f32 * t + 0.5).min(255.0) as u8;
            p[1] = (p[1] as f32 + c.1 as f32 * t + 0.5).min(255.0) as u8;
            p[2] = (p[2] as f32 + c.2 as f32 * t + 0.5).min(255.0) as u8;
        }
        Paint::Channel(ch, v) => {
            let i = ch as usize;
            p[i] = lerp_u8(p[i], v, cov);
        }
    }
}

const SUB: usize = 4;
const SUBW: f32 = 1.0 / SUB as f32;
/// Coverage units one sub-scanline adds to a fully covered pixel.
const SUB_UNIT: f32 = (COV_ONE / SUB as u32) as f32;

#[inline]
fn floor_i(x: f32) -> i32 {
    let i = x as i32;
    if (i as f32) > x { i - 1 } else { i }
}

/// Polygon edge, top to bottom; covers sub-scanlines with `y0 <= sy < y1`.
#[derive(Clone, Copy)]
struct Edge {
    y0: f32,
    y1: f32,
    x0: f32,
    dxdy: f32,
    dir: i8,
}

/// Scan-conversion state for one polygon.
#[derive(Default)]
struct Scan {
    /// Partial coverage of span end pixels.
    acc: Vec<i32>,
    /// Difference array for fully covered span interiors.
    diff: Vec<i32>,
    edges: Vec<Edge>,
    active: Vec<Edge>,
    next: usize,
    /// The runs of columns the last row touched, first and last of each, in order and apart. A ring
    /// that spans the screen touches a few pixels at each side of a row, and only those are gone over.
    /// `acc` and `diff` are zero everywhere else, and [`Scan::wipe`] makes them zero here again.
    runs: Vec<(usize, usize)>,
}

impl Scan {
    /// Load `pts` for a frame `h` rows high; returns its pixel bounding box, or `None` if degenerate.
    /// Edges that lie wholly above or below the frame are left out: a strip of the screen drawn by
    /// itself meets a few edges of a large shape, not all of them.
    fn load(&mut self, pts: &[Pt], h: usize) -> Option<(f32, f32, f32, f32)> {
        let h = h as f32;
        if pts.len() < 3 {
            return None;
        }
        let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for &(x, y) in pts {
            if !x.is_finite() || !y.is_finite() {
                return None;
            }
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
        let n = pts.len();
        self.edges.clear();
        for i in 0..n {
            let a = pts[i];
            let b = pts[if i + 1 == n { 0 } else { i + 1 }];
            if a.1 == b.1 {
                continue;
            }
            let (t, btm, dir) = if a.1 < b.1 { (a, b, 1) } else { (b, a, -1) };
            if btm.1 <= 0.0 || t.1 >= h {
                continue;
            }
            self.edges.push(Edge { y0: t.1, y1: btm.1, x0: t.0, dxdy: (btm.0 - t.0) / (btm.1 - t.1), dir });
        }
        self.edges.sort_unstable_by(|a, b| a.y0.partial_cmp(&b.y0).unwrap_or(core::cmp::Ordering::Equal));
        self.active.clear();
        self.next = 0;
        Some((x0, y0, x1, y1))
    }

    /// Accumulate coverage for pixel row `y` over columns `bx0..=bx1`; false if nothing is covered.
    fn row(&mut self, xs: &mut Vec<(f32, i8)>, y: i32, bx0: i32, bx1: i32) -> bool {
        let bw = (bx1 - bx0 + 1) as usize;
        if self.acc.len() < bw + 1 {
            self.acc.resize(bw + 1, 0);
            self.diff.resize(bw + 1, 0);
        }
        self.runs.clear();
        for s in 0..SUB {
            let sy = y as f32 + (s as f32 + 0.5) * SUBW;
            while self.next < self.edges.len() && self.edges[self.next].y0 <= sy {
                self.active.push(self.edges[self.next]);
                self.next += 1;
            }
            self.active.retain(|e| e.y1 > sy);
            if self.active.len() < 2 {
                continue;
            }
            xs.clear();
            for e in &self.active {
                xs.push((e.x0 + (sy - e.y0) * e.dxdy, e.dir));
            }
            // insertion sort: only a handful of crossings per scanline
            for i in 1..xs.len() {
                let mut j = i;
                while j > 0 && xs[j - 1].0 > xs[j].0 {
                    xs.swap(j - 1, j);
                    j -= 1;
                }
            }
            let mut wind = 0i32;
            for j in 0..xs.len() - 1 {
                wind += xs[j].1 as i32;
                if wind != 0 {
                    let xa = xs[j].0.max(bx0 as f32);
                    let xb = xs[j + 1].0.min((bx1 + 1) as f32);
                    if xb > xa {
                        self.runs.push(add_span(&mut self.acc, &mut self.diff, bx0, xa, xb));
                    }
                }
            }
        }
        if self.runs.len() > 1 {
            // a handful, and nearly in order already
            for i in 1..self.runs.len() {
                let mut j = i;
                while j > 0 && self.runs[j - 1].0 > self.runs[j].0 {
                    self.runs.swap(j - 1, j);
                    j -= 1;
                }
            }
            let mut kept = 0;
            for i in 1..self.runs.len() {
                let r = self.runs[i];
                if r.0 <= self.runs[kept].1 + 1 {
                    self.runs[kept].1 = self.runs[kept].1.max(r.1);
                } else {
                    kept += 1;
                    self.runs[kept] = r;
                }
            }
            self.runs.truncate(kept + 1);
        }
        !self.runs.is_empty()
    }

    /// Forget the row: what it touched is zero again for the next one.
    fn wipe(&mut self) {
        for &(a, b) in &self.runs {
            self.acc[a..=b].fill(0);
            self.diff[a..=b].fill(0);
        }
        self.runs.clear();
    }
}

fn pixel_box(f: &Frame, (x0, y0, x1, y1): (f32, f32, f32, f32)) -> Option<(i32, i32, i32, i32)> {
    let bx0 = floor_i(x0).max(0);
    let by0 = floor_i(y0).max(0);
    let bx1 = floor_i(x1).min(f.w as i32 - 1);
    let by1 = floor_i(y1).min(f.h as i32 - 1);
    (bx1 >= bx0 && by1 >= by0).then_some((bx0, by0, bx1, by1))
}

/// Reusable scratch buffers for filling polygons.
#[derive(Default)]
pub struct Raster {
    scans: [Scan; 3],
    xs: Vec<(f32, i8)>,
}

impl Raster {
    pub fn new() -> Self {
        Self::default()
    }

    /// Fill a closed polygon (screen pixels) with the non-zero winding rule.
    /// Returns the range of rows touched, for dirty tracking.
    pub fn fill(&mut self, f: &mut Frame, pts: &[Pt], paint: Paint) -> Rows {
        match paint {
            Paint::Over(c, a) => {
                let a = ((a * 256.0) as i32).clamp(0, 256) as u32;
                self.fill_with(f, pts, |_, p, cov| {
                    let t = (cov * a) >> 8;
                    p[0] = lerp_u8i(p[0], c.0, t);
                    p[1] = lerp_u8i(p[1], c.1, t);
                    p[2] = lerp_u8i(p[2], c.2, t);
                })
            }
            Paint::Channel(ch, v) => self.fill_with(f, pts, |_, p, cov| {
                let i = ch as usize;
                p[i] = lerp_u8i(p[i], v, cov);
            }),
            Paint::Add(..) => self.fill_with(f, pts, |_, px, cov| paint_px(px, paint, cov as f32 / COV_ONE as f32)),
        }
    }

    /// Fill with a custom per-pixel painter `(pixel_index, pixel, coverage)`, coverage in 1..=[`COV_ONE`].
    pub fn fill_with<F: FnMut(usize, &mut [u8; 3], u32)>(&mut self, f: &mut Frame, pts: &[Pt], mut paint: F) -> Rows {
        let sc = &mut self.scans[0];
        let (bx0, by0, bx1, by1) = pixel_box(f, sc.load(pts, f.h)?)?;
        let bw = (bx1 - bx0 + 1) as usize;
        for y in by0..=by1 {
            if !sc.row(&mut self.xs, y, bx0, bx1) {
                continue;
            }
            let row = y as usize * f.w + bx0 as usize;
            for &(a, b) in &sc.runs {
                let mut run = 0i32;
                // a span that reaches the right edge ends one past the last column
                for i in a..=b.min(bw - 1) {
                    run += sc.diff[i];
                    let c = run + sc.acc[i];
                    if c > 0 {
                        let idx = row + i;
                        paint(idx, &mut f.px[idx], (c as u32).min(COV_ONE));
                    }
                }
            }
            sc.wipe();
        }
        Some((by0 as usize, by1 as usize))
    }

    /// Fill three polygons in one pixel pass; the painter gets each polygon's coverage (0..=[`COV_ONE`])
    /// for every pixel at least one of them touches. Used for the per-channel colour fringe.
    pub fn fill3_with<F: FnMut(usize, &mut [u8; 3], [u32; 3])>(&mut self, f: &mut Frame, polys: [&[Pt]; 3], mut paint: F) -> Rows {
        let mut bb: Option<(f32, f32, f32, f32)> = None;
        let mut live = [false; 3];
        for k in 0..3 {
            if let Some(b) = self.scans[k].load(polys[k], f.h) {
                live[k] = true;
                bb = Some(match bb {
                    Some(a) => (a.0.min(b.0), a.1.min(b.1), a.2.max(b.2), a.3.max(b.3)),
                    None => b,
                });
            }
        }
        let (bx0, by0, bx1, by1) = pixel_box(f, bb?)?;
        let bw = (bx1 - bx0 + 1) as usize;
        for y in by0..=by1 {
            let mut on = [false; 3];
            for k in 0..3 {
                on[k] = live[k] && self.scans[k].row(&mut self.xs, y, bx0, bx1);
            }
            if !(on[0] || on[1] || on[2]) {
                continue;
            }
            let row = y as usize * f.w + bx0 as usize;
            let mut run = [0i32; 3];
            // from the first column any of the three touched to the last
            let (mut first, mut last) = (bw, 0);
            for k in 0..3 {
                if let (true, Some(a), Some(b)) = (on[k], self.scans[k].runs.first(), self.scans[k].runs.last()) {
                    first = first.min(a.0);
                    last = last.max(b.1);
                }
            }
            for i in first..=last.min(bw - 1) {
                let mut cov = [0u32; 3];
                for k in 0..3 {
                    if on[k] {
                        let sc = &self.scans[k];
                        run[k] += sc.diff[i];
                        cov[k] = (run[k] + sc.acc[i]).clamp(0, COV_ONE as i32) as u32;
                    }
                }
                if cov[0] | cov[1] | cov[2] != 0 {
                    let idx = row + i;
                    paint(idx, &mut f.px[idx], cov);
                }
            }
            for sc in &mut self.scans {
                sc.wipe();
            }
        }
        Some((by0 as usize, by1 as usize))
    }
}

/// Add one sub-scanline span `[xa, xb)`, and return the first and last entry it changed. `xb <= bx1 + 1`,
/// so the slices need `bw + 1` entries.
#[inline]
fn add_span(acc: &mut [i32], diff: &mut [i32], bx0: i32, xa: f32, xb: f32) -> (usize, usize) {
    let ia = floor_i(xa);
    let ib = floor_i(xb);
    let (a, b) = ((ia - bx0) as usize, (ib - bx0) as usize);
    if ia == ib {
        acc[a] += ((xb - xa) * SUB_UNIT + 0.5) as i32;
        return (a, b);
    }
    acc[a] += (((ia + 1) as f32 - xa) * SUB_UNIT + 0.5) as i32;
    diff[a + 1] += SUB_UNIT as i32;
    diff[b] -= SUB_UNIT as i32;
    acc[b] += ((xb - ib as f32) * SUB_UNIT + 0.5) as i32;
    (a, b)
}

/// Intersect `subject` with a convex `clip` polygon (Sutherland–Hodgman). Works in screen space.
pub fn clip_convex(subject: &[Pt], clip: &[Pt]) -> Vec<Pt> {
    if subject.len() < 3 || clip.len() < 3 {
        return Vec::new();
    }
    // orientation of the clipper (signed area)
    let mut area = 0.0;
    for i in 0..clip.len() {
        let (ax, ay) = clip[i];
        let (bx, by) = clip[(i + 1) % clip.len()];
        area += ax * by - bx * ay;
    }
    let sign = if area >= 0.0 { 1.0 } else { -1.0 };
    let mut out: Vec<Pt> = subject.to_vec();
    for i in 0..clip.len() {
        let a = clip[i];
        let b = clip[(i + 1) % clip.len()];
        let inside = |p: Pt| ((b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0)) * sign >= 0.0;
        let input = core::mem::take(&mut out);
        if input.is_empty() {
            break;
        }
        let mut prev = input[input.len() - 1];
        for &cur in &input {
            let ci = inside(cur);
            let pi = inside(prev);
            if ci {
                if !pi {
                    out.push(intersect(prev, cur, a, b));
                }
                out.push(cur);
            } else if pi {
                out.push(intersect(prev, cur, a, b));
            }
            prev = cur;
        }
    }
    out
}

fn intersect(p: Pt, q: Pt, a: Pt, b: Pt) -> Pt {
    let (x1, y1, x2, y2) = (p.0, p.1, q.0, q.1);
    let (x3, y3, x4, y4) = (a.0, a.1, b.0, b.1);
    let den = (x1 - x2) * (y3 - y4) - (y1 - y2) * (x3 - x4);
    if libm::fabsf(den) < 1e-9 {
        return q;
    }
    let t = ((x1 - x3) * (y3 - y4) - (y1 - y3) * (x3 - x4)) / den;
    (x1 + t * (x2 - x1), y1 + t * (y2 - y1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn square_coverage_is_exact() {
        let mut f = Frame::new(10, 10);
        let mut r = Raster::new();
        r.fill(&mut f, &[(2.0, 2.0), (6.0, 2.0), (6.0, 6.0), (2.0, 6.0)], Paint::Over(Rgb::WHITE, 1.0));
        assert_eq!(f.get(3, 3), [255, 255, 255]);
        assert_eq!(f.get(1, 3), [0, 0, 0]);
        assert_eq!(f.get(6, 3), [0, 0, 0]);
        // half-covered column
        let mut f = Frame::new(10, 10);
        r.fill(&mut f, &[(2.5, 2.0), (6.0, 2.0), (6.0, 6.0), (2.5, 6.0)], Paint::Over(Rgb::WHITE, 1.0));
        let v = f.get(2, 3)[0];
        assert!((120..=135).contains(&v), "half coverage was {v}");
    }

    #[test]
    fn convex_clip_of_overlapping_squares() {
        let a = [(0.0, 0.0), (4.0, 0.0), (4.0, 4.0), (0.0, 4.0)];
        let b = [(2.0, 2.0), (6.0, 2.0), (6.0, 6.0), (2.0, 6.0)];
        let c = clip_convex(&a, &b);
        let mut area = 0.0;
        for i in 0..c.len() {
            let (ax, ay) = c[i];
            let (bx, by) = c[(i + 1) % c.len()];
            area += ax * by - bx * ay;
        }
        assert!((libm::fabsf(area) / 2.0 - 4.0).abs() < 1e-4);
    }

    #[test]
    fn packed_frame_unpacks_to_the_same_pixels() {
        let mut f = Frame::new(5, 3);
        f.px[2] = [255, 0, 0];
        f.px[3] = [255, 0, 0];
        f.px[14] = [1, 2, 3];
        let p = f.packed();
        assert_eq!(&p[..8], b"LFS1\x05\x00\x03\x00");
        let mut px = Vec::new();
        for run in p[8..].chunks_exact(5) {
            let n = u16::from_le_bytes([run[0], run[1]]) as usize;
            px.extend(std::iter::repeat([run[2], run[3], run[4]]).take(n));
        }
        assert_eq!((p.len() - 8) % 5, 0);
        assert_eq!(px, f.px);
        assert_eq!(p.len(), 8 + 4 * 5);
    }
}
