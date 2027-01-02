//! What a script draws: a list of shapes and text for one frame, and the screen that shows it.
//!
//! A script builds the list on its own thread and hands it over whole, so the render thread never
//! shows half a frame. Only the rows that differ from the frame before are sent to the panel.

use alloc::string::String;
use alloc::vec::Vec;
use libm::{cosf, sinf};
use u8g2_fonts::types::{HorizontalAlignment as Ha, VerticalPosition as Vp};
use u8g2_fonts::{fonts, FontRenderer};

use crate::anim::PI;
use crate::config::Rgb;
use crate::raster::{Frame, Paint, Pt, Raster, Rows};
use crate::ui::{text, text_width};

/// A colour and how opaque it is, 0 to 1.
pub type Ink = (Rgb, f32);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Draw {
    Clear(Rgb),
    Poly(Vec<Pt>, Ink),
    /// Text centred on `y`, and placed at `x` as `align` says. `size` is its height in pixels.
    Text { s: String, x: f32, y: f32, size: u32, bold: bool, align: Align, ink: Ink },
}

/// A colour by name or as `#rgb`, `#rrggbb` or `#rrggbbaa`. Anything else is white.
pub fn ink(s: &str) -> Ink {
    let s = s.trim();
    // this runs for every shape of every frame, so nothing is copied to compare
    const NAMED: [(&str, Rgb); 14] = [
        ("black", Rgb(0, 0, 0)),
        ("white", Rgb(255, 255, 255)),
        ("red", Rgb(255, 69, 58)),
        ("orange", Rgb(255, 159, 10)),
        ("yellow", Rgb(255, 214, 10)),
        ("green", Rgb(48, 209, 88)),
        ("teal", Rgb(100, 210, 255)),
        ("cyan", Rgb(100, 210, 255)),
        ("blue", Rgb(10, 132, 255)),
        ("purple", Rgb(191, 90, 242)),
        ("pink", Rgb(255, 55, 95)),
        ("gray", Rgb(142, 142, 147)),
        ("grey", Rgb(142, 142, 147)),
        ("dark", Rgb(36, 36, 38)),
    ];
    if let Some(hex) = s.strip_prefix('#') {
        return hex_ink(hex);
    }
    match NAMED.iter().find(|(name, _)| s.eq_ignore_ascii_case(name)) {
        Some((_, c)) => (*c, 1.0),
        None => hex_ink(s),
    }
}

fn hex_ink(hex: &str) -> Ink {
    let digit = |i: usize| hex.as_bytes().get(i).and_then(|b| (*b as char).to_digit(16)).map(|d| d as u8);
    let pair = |i: usize| Some(digit(i)? * 16 + digit(i + 1)?);
    let parsed = match hex.len() {
        3 => (|| Some((Rgb(digit(0)? * 17, digit(1)? * 17, digit(2)? * 17), 255)))(),
        6 => (|| Some((Rgb(pair(0)?, pair(2)?, pair(4)?), 255)))(),
        8 => (|| Some((Rgb(pair(0)?, pair(2)?, pair(4)?), pair(6)?)))(),
        _ => None,
    };
    parsed.map_or((Rgb::WHITE, 1.0), |(c, a)| (c, a as f32 / 255.0))
}

pub fn rect(x: f32, y: f32, w: f32, h: f32) -> Vec<Pt> {
    alloc::vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h)]
}

/// Cosine and sine at each sixteenth of a half turn, up to a quarter turn. The chip has no fast
/// sine, and a rounded corner is always these same angles.
const QUARTER: [(f32, f32); 9] = [
    (1.0, 0.0),
    (0.980_785_3, 0.195_090_32),
    (0.923_879_5, 0.382_683_43),
    (0.831_469_6, 0.555_570_24),
    (0.707_106_77, 0.707_106_77),
    (0.555_570_24, 0.831_469_6),
    (0.382_683_43, 0.923_879_5),
    (0.195_090_32, 0.980_785_3),
    (0.0, 1.0),
];

pub fn round_rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Vec<Pt> {
    let r = r.clamp(0.0, w.min(h) / 2.0);
    if r < 0.5 {
        return rect(x, y, w, h);
    }
    let mut v = Vec::with_capacity(36);
    // clockwise from the top of the right-hand top corner, each corner a quarter turn on
    let corners = [(x + w - r, y + r), (x + w - r, y + h - r), (x + r, y + h - r), (x + r, y + r)];
    for (i, (cx, cy)) in corners.into_iter().enumerate() {
        for (c, s) in QUARTER {
            let (ux, uy) = match i {
                0 => (s, -c),
                1 => (c, s),
                2 => (-s, c),
                _ => (-c, -s),
            };
            v.push((cx + ux * r, cy + uy * r));
        }
    }
    v
}

fn sides(r: f32) -> usize {
    ((r * 0.9) as usize).clamp(12, 96)
}

/// Call `f` with the cosine and sine of `n + 1` angles, from `a0` in steps of `step` radians. Each
/// is turned from the one before, which costs two sines for the lot.
fn sweep(a0: f32, step: f32, n: usize, mut f: impl FnMut(f32, f32)) {
    let (mut c, mut s) = if a0 == 0.0 { (1.0, 0.0) } else { (cosf(a0), sinf(a0)) };
    let (dc, ds) = (cosf(step), sinf(step));
    for _ in 0..=n {
        f(c, s);
        (c, s) = (c * dc - s * ds, s * dc + c * ds);
    }
}

pub fn circle(cx: f32, cy: f32, r: f32) -> Vec<Pt> {
    let n = sides(r);
    let mut v = Vec::with_capacity(n);
    sweep(0.0, 2.0 * PI / n as f32, n - 1, |c, s| v.push((cx + c * r, cy + s * r)));
    v
}

/// A circle's outline `w` wide, or the part of it from angle `a0` to `a1` in degrees, clockwise from
/// the top. A whole ring is drawn as an outer circle with the inner one wound the other way.
pub fn arc(cx: f32, cy: f32, r: f32, w: f32, a0: f32, a1: f32) -> Vec<Pt> {
    let (ro, ri) = (r + w / 2.0, (r - w / 2.0).max(0.0));
    let span = (a1 - a0).clamp(-360.0, 360.0);
    let n = ((sides(ro) as f32 * span.abs() / 360.0) as usize).max(2);
    let mut unit: Vec<Pt> = Vec::with_capacity(n + 1);
    sweep((a0 - 90.0) * PI / 180.0, span / n as f32 * PI / 180.0, n, |c, s| unit.push((c, s)));
    let mut v: Vec<Pt> = unit.iter().map(|(c, s)| (cx + c * ro, cy + s * ro)).collect();
    v.extend(unit.iter().rev().map(|(c, s)| (cx + c * ri, cy + s * ri)));
    v
}

/// A line `w` wide with round ends.
pub fn line(x0: f32, y0: f32, x1: f32, y1: f32, w: f32) -> Vec<Pt> {
    let r = w.max(1.0) / 2.0;
    let (dx, dy) = (x1 - x0, y1 - y0);
    let len = libm::sqrtf(dx * dx + dy * dy);
    // along the line, and across it
    let (ux, uy) = if len > 1e-4 { (dx / len, dy / len) } else { (1.0, 0.0) };
    let (nx, ny) = (-uy, ux);
    // half a turn in eight steps, from the quarter's table
    let half = |k: usize| if k <= 4 { QUARTER[2 * k] } else { (-QUARTER[2 * (8 - k)].0, QUARTER[2 * (8 - k)].1) };
    let mut v = Vec::with_capacity(18);
    for k in 0..=8 {
        let (c, s) = half(k);
        v.push((x0 + (nx * c - ux * s) * r, y0 + (ny * c - uy * s) * r));
    }
    for k in 0..=8 {
        let (c, s) = half(k);
        v.push((x1 + (-nx * c + ux * s) * r, y1 + (-ny * c + uy * s) * r));
    }
    v
}

/// The font nearest to `size` pixels: Helvetica up to 24, then a wide bold face for large figures.
fn font(size: u32, bold: bool) -> FontRenderer {
    let f = match (size, bold) {
        (0..=11, false) => FontRenderer::new::<fonts::u8g2_font_helvR10_tf>(),
        (0..=11, true) => FontRenderer::new::<fonts::u8g2_font_helvB10_tf>(),
        (12..=13, false) => FontRenderer::new::<fonts::u8g2_font_helvR12_tf>(),
        (12..=13, true) => FontRenderer::new::<fonts::u8g2_font_helvB12_tf>(),
        (14..=16, false) => FontRenderer::new::<fonts::u8g2_font_helvR14_tf>(),
        (14..=16, true) => FontRenderer::new::<fonts::u8g2_font_helvB14_tf>(),
        (17..=21, false) => FontRenderer::new::<fonts::u8g2_font_helvR18_tf>(),
        (17..=21, true) => FontRenderer::new::<fonts::u8g2_font_helvB18_tf>(),
        (22..=27, false) => FontRenderer::new::<fonts::u8g2_font_helvR24_tf>(),
        (22..=27, true) => FontRenderer::new::<fonts::u8g2_font_helvB24_tf>(),
        (28..=33, _) => FontRenderer::new::<fonts::u8g2_font_fub30_tf>(),
        (34..=45, _) => FontRenderer::new::<fonts::u8g2_font_fub42_tf>(),
        _ => FontRenderer::new::<fonts::u8g2_font_logisoso62_tn>(),
    };
    f.with_ignore_unknown_chars(true)
}

/// How wide `s` is at `size`, in pixels.
pub fn measure(s: &str, size: u32, bold: bool) -> f32 {
    text_width(&font(size, bold), s) as f32
}

/// Shows the latest list. Keeps the list it drew last, and draws again only the rows where the two
/// differ: a game that moves a ball and a paddle repaints a few dozen rows, not the screen.
#[derive(Default)]
pub struct Canvas {
    /// The list on the screen, a number that stands for each shape, and the rows each covers.
    prev: Vec<Draw>,
    prev_keys: Vec<u64>,
    prev_rows: Vec<Option<(usize, usize)>>,
    /// Nothing of this canvas is on the screen: another screen was shown since.
    stale: bool,
    dirty: Vec<bool>,
    band: Frame,
}

impl Default for Frame {
    fn default() -> Self {
        Frame { w: 0, h: 0, px: Vec::new() }
    }
}

/// A number that is the same for two shapes only if they draw the same (as good as always).
fn key(d: &Draw) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut add = |v: u32| {
        for b in v.to_le_bytes() {
            h = (h ^ b as u64).wrapping_mul(0x100_0000_01b3);
        }
    };
    let ink = |add: &mut dyn FnMut(u32), (c, a): Ink| {
        add(u32::from_le_bytes([c.0, c.1, c.2, 0]));
        add(a.to_bits());
    };
    match d {
        Draw::Clear(c) => {
            add(1);
            add(u32::from_le_bytes([c.0, c.1, c.2, 0]));
        }
        Draw::Poly(pts, i) => {
            add(2);
            for p in pts {
                add(p.0.to_bits());
                add(p.1.to_bits());
            }
            ink(&mut add, *i);
        }
        Draw::Text { s, x, y, size, bold, align, ink: i } => {
            add(3);
            for b in s.bytes() {
                add(b as u32);
            }
            add(x.to_bits());
            add(y.to_bits());
            add(*size);
            add(*bold as u32 * 4 + *align as u32);
            ink(&mut add, *i);
        }
    }
    h
}

fn halign(a: Align) -> Ha {
    match a {
        Align::Left => Ha::Left,
        Align::Center => Ha::Center,
        Align::Right => Ha::Right,
    }
}

/// The rows a shape can touch on a screen `h` rows high.
fn rows_of(d: &Draw, h: usize) -> Option<(usize, usize)> {
    let (top, bottom) = match d {
        Draw::Clear(_) => return Some((0, h - 1)),
        Draw::Poly(pts, _) if pts.len() >= 3 => {
            let ys = pts.iter().map(|p| p.1);
            (libm::floorf(ys.clone().fold(f32::INFINITY, f32::min)), libm::floorf(ys.fold(f32::NEG_INFINITY, f32::max)))
        }
        Draw::Poly(..) => return None,
        Draw::Text { s, x, y, size, bold, align, .. } => {
            let at = embedded_graphics_core::prelude::Point::new(libm::floorf(*x) as i32, libm::floorf(*y) as i32);
            let b = font(*size, *bold).get_rendered_dimensions_aligned(s.as_str(), at, Vp::Center, halign(*align)).ok()??;
            ((b.top_left.y - 1) as f32, (b.top_left.y + b.size.height as i32) as f32)
        }
    };
    if !(top.is_finite() && bottom.is_finite()) || bottom < 0.0 || top > (h - 1) as f32 {
        return None;
    }
    Some((top.max(0.0) as usize, (bottom as usize).min(h - 1)))
}

impl Canvas {
    pub fn new() -> Self {
        Self { stale: true, ..Default::default() }
    }

    /// The next frame is drawn whole, as after another screen was shown.
    pub fn invalidate(&mut self) {
        self.stale = true;
    }

    /// Mark the rows where `list` differs from the list on the screen.
    fn compare(&mut self, keys: &[u64], rows: &[Option<(usize, usize)>], h: usize) {
        self.dirty.clear();
        self.dirty.resize(h, false);
        let mut old: Vec<u64> = self.prev_keys.clone();
        let mut new: Vec<u64> = keys.to_vec();
        old.sort_unstable();
        new.sort_unstable();
        // the shapes that only one of the two lists has, counting repeats
        let mut only: Vec<u64> = Vec::new();
        let (mut i, mut j) = (0, 0);
        while i < old.len() || j < new.len() {
            if j == new.len() || (i < old.len() && old[i] < new[j]) {
                only.push(old[i]);
                i += 1;
            } else if i == old.len() || new[j] < old[i] {
                only.push(new[j]);
                j += 1;
            } else {
                i += 1;
                j += 1;
            }
        }
        only.dedup();
        let lone = |k: &u64| only.binary_search(k).is_ok();
        // what both have must also come in the same order, or what covers what has changed
        let same_order = self.prev_keys.iter().filter(|k| !lone(k)).eq(keys.iter().filter(|k| !lone(k)));
        if !same_order {
            self.dirty.fill(true);
            return;
        }
        let marks = self.prev_keys.iter().zip(&self.prev_rows).chain(keys.iter().zip(rows));
        for (_, span) in marks.filter(|(k, _)| lone(k)) {
            if let Some((a, b)) = *span {
                self.dirty[a..=b].fill(true);
            }
        }
    }

    /// The runs of rows the last [`render`](Canvas::render) changed, first and last of each. Runs less
    /// than `gap` rows apart come as one: sending a few rows that didn't change costs less than
    /// starting again.
    pub fn changed(&self, gap: usize) -> Vec<(usize, usize)> {
        let mut runs: Vec<(usize, usize)> = Vec::new();
        for (y, _) in self.dirty.iter().enumerate().filter(|(_, d)| **d) {
            match runs.last_mut() {
                Some(r) if y <= r.1 + gap => r.1 = y,
                _ => runs.push((y, y)),
            }
        }
        runs
    }

    /// Show the list on the screen again without its last `n` shapes.
    pub fn drop_last(&mut self, n: usize, f: &mut Frame, ras: &mut Raster) -> Rows {
        let mut list = self.prev.clone();
        list.truncate(list.len().saturating_sub(n));
        self.render(list, f, ras)
    }

    /// Show `list`, and return the rows of the frame that changed.
    pub fn render(&mut self, list: Vec<Draw>, f: &mut Frame, ras: &mut Raster) -> Rows {
        let keys: Vec<u64> = list.iter().map(key).collect();
        let rows: Vec<Option<(usize, usize)>> = list.iter().map(|d| rows_of(d, f.h)).collect();
        // a list that never clears draws over what is there, so every row counts as changed
        let whole = self.stale || self.dirty.len() != f.h || !list.iter().any(|d| matches!(d, Draw::Clear(_)));
        if whole {
            self.dirty.clear();
            self.dirty.resize(f.h, true);
        } else {
            self.compare(&keys, &rows, f.h);
        }
        self.stale = false;
        let first = self.dirty.iter().position(|d| *d);
        let last = self.dirty.iter().rposition(|d| *d);
        let mut y = 0;
        while y < f.h {
            if !self.dirty[y] {
                y += 1;
                continue;
            }
            let (top, mut bottom) = (y, y);
            while bottom + 1 < f.h && self.dirty[bottom + 1] {
                bottom += 1;
            }
            y = bottom + 1;
            if top == 0 && bottom == f.h - 1 {
                paint(&list, &rows, f, ras, 0, f.h - 1);
                continue;
            }
            // this band alone, drawn apart and put in place
            let mut band = core::mem::take(&mut self.band);
            (band.w, band.h) = (f.w, bottom - top + 1);
            band.px.resize(band.w * band.h, [0; 3]);
            // a list that begins by clearing paints every pixel of the band, so what is there needn't come along
            if !matches!(list.first(), Some(Draw::Clear(_))) {
                band.px.copy_from_slice(&f.px[top * f.w..(bottom + 1) * f.w]);
            }
            paint(&list, &rows, &mut band, ras, top, bottom);
            f.px[top * f.w..(bottom + 1) * f.w].copy_from_slice(&band.px);
            self.band = band;
        }
        (self.prev, self.prev_keys, self.prev_rows) = (list, keys, rows);
        Some((first?, last?))
    }
}

/// Draw the shapes of `list` that reach rows `top` to `bottom` into `f`, whose first row is `top`.
fn paint(list: &[Draw], rows: &[Option<(usize, usize)>], f: &mut Frame, ras: &mut Raster, top: usize, bottom: usize) {
    let dy = top as f32;
    let mut moved: Vec<Pt> = Vec::new();
    for (d, span) in list.iter().zip(rows) {
        if !span.is_some_and(|(a, b)| a <= bottom && b >= top) {
            continue;
        }
        match d {
            Draw::Clear(c) => f.clear(*c),
            Draw::Poly(pts, (c, a)) => {
                let pts = if top == 0 {
                    &pts[..]
                } else {
                    moved.clear();
                    moved.extend(pts.iter().map(|p| (p.0, p.1 - dy)));
                    &moved[..]
                };
                ras.fill(f, pts, Paint::Over(*c, *a));
            }
            Draw::Text { s, x, y, size, bold, align, ink: (c, a) } => {
                // whole pixels, as the text itself is placed
                text(f, &font(*size, *bold), s, *x, libm::floorf(*y) - dy, Vp::Center, halign(*align), *c, *a);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_parse_by_name_and_hex() {
        assert_eq!(ink("#ff0000"), (Rgb(255, 0, 0), 1.0));
        assert_eq!(ink("#0f0"), (Rgb(0, 255, 0), 1.0));
        assert_eq!(ink("0000ff80").0, Rgb(0, 0, 255));
        assert!((ink("#0000ff80").1 - 0.5).abs() < 0.01);
        assert_eq!(ink("Blue").0, Rgb(10, 132, 255));
        assert_eq!(ink("nonsense"), (Rgb::WHITE, 1.0));
    }

    #[test]
    fn only_changed_rows_are_sent() {
        let (mut c, mut f, mut ras) = (Canvas::new(), Frame::new(466, 466), Raster::new());
        let frame = |y: f32| alloc::vec![Draw::Clear(Rgb::BLACK), Draw::Poly(rect(100.0, y, 50.0, 10.0), (Rgb::WHITE, 1.0))];
        assert_eq!(c.render(frame(100.0), &mut f, &mut ras), Some((0, 465)));
        assert_eq!(c.render(frame(100.0), &mut f, &mut ras), None);
        assert_eq!(c.render(frame(120.0), &mut f, &mut ras), Some((100, 130)));
        assert_eq!(f.get(120, 125), [255; 3]);
        assert_eq!(f.get(120, 105), [0; 3]);
    }

    #[test]
    fn rows_that_changed_come_as_runs() {
        let (mut c, mut f, mut ras) = (Canvas::new(), Frame::new(466, 466), Raster::new());
        let frame = |a: f32, b: f32| {
            alloc::vec![Draw::Clear(Rgb::BLACK), Draw::Poly(rect(100.0, a, 50.0, 10.0), (Rgb::WHITE, 1.0)), Draw::Poly(rect(100.0, b, 50.0, 10.0), (Rgb::WHITE, 1.0))]
        };
        c.render(frame(100.0, 300.0), &mut f, &mut ras);
        assert_eq!(c.changed(16), [(0, 465)]);
        assert_eq!(c.render(frame(104.0, 302.0), &mut f, &mut ras), Some((100, 312)));
        assert_eq!(c.changed(16), [(100, 114), (300, 312)]);
        assert_eq!(c.changed(400), [(100, 312)]);
    }

    /// A frame drawn by its changed rows must be the frame drawn whole.
    #[test]
    fn a_frame_drawn_in_parts_equals_one_drawn_whole() {
        let scene = |t: f32, score: u32| {
            let mut v = alloc::vec![Draw::Clear(Rgb(6, 10, 22)), Draw::Poly(arc(233.0, 233.0, 219.0, 2.0, 0.0, 360.0), ink("#1a2748"))];
            for i in 0..20 {
                if i != 7 || score == 0 {
                    v.push(Draw::Poly(round_rect(96.0 + (i % 5) as f32 * 56.0, 110.0 + (i / 5) as f32 * 30.0, 50.0, 22.0, 5.0), ink("#f472b6")));
                }
            }
            v.push(Draw::Poly(round_rect(200.0 + t * 3.0, 360.0, 80.0, 12.0, 6.0), ink("#38bdf8")));
            v.push(Draw::Poly(circle(150.0 + t * 5.5, 300.0 - t * 4.25, 6.0), ink("white")));
            v.push(Draw::Poly(round_rect(93.0, 246.0, 280.0, 82.0, 16.0), ink("#0a1020ee")));
            v.push(Draw::Text { s: alloc::format!("SCORE {score}"), x: 120.0, y: 86.0, size: 16, bold: false, align: Align::Left, ink: ink("white") });
            v.push(Draw::Text { s: "TILT TO STEER".into(), x: 233.0, y: 270.5, size: 20, bold: false, align: Align::Center, ink: ink("#67e8f9") });
            v
        };
        let (mut c, mut f, mut ras) = (Canvas::new(), Frame::new(466, 466), Raster::new());
        for step in 0..12 {
            let list = scene(step as f32, if step > 6 { 30 } else { 0 });
            let rows = c.render(list.clone(), &mut f, &mut ras);
            let (mut whole, mut g) = (Canvas::new(), Frame::new(466, 466));
            whole.render(list, &mut g, &mut ras);
            assert!(f.px == g.px, "step {step} differs");
            if step > 0 {
                let (a, b) = rows.unwrap();
                assert!(a > 50 && b < 400, "step {step} redrew rows {a} to {b}");
            }
        }
    }

    #[test]
    fn shapes_and_text_land_where_asked() {
        let (mut c, mut f, mut ras) = (Canvas::new(), Frame::new(466, 466), Raster::new());
        let list = alloc::vec![
            Draw::Clear(Rgb::BLACK),
            Draw::Poly(circle(233.0, 233.0, 50.0), ink("red")),
            Draw::Poly(arc(233.0, 233.0, 100.0, 10.0, 0.0, 360.0), ink("green")),
            Draw::Poly(arc(233.0, 233.0, 150.0, 10.0, 0.0, 90.0), ink("blue")),
            Draw::Poly(line(20.0, 400.0, 120.0, 400.0, 6.0), ink("white")),
            Draw::Text { s: "12:34".into(), x: 233.0, y: 60.0, size: 40, bold: true, align: Align::Center, ink: ink("white") },
        ];
        c.render(list, &mut f, &mut ras);
        assert_eq!(f.get(233, 233), [255, 69, 58]);
        // the ring is hollow
        assert_eq!(f.get(233, 133), [48, 209, 88]);
        assert_eq!(f.get(233, 160), [0; 3]);
        // a quarter arc: the top right has it, the bottom left doesn't
        assert_eq!(f.get(233 + 106, 233 - 106), [10, 132, 255]);
        assert_eq!(f.get(233 - 106, 233 + 106), [0; 3]);
        assert_eq!(f.get(70, 400), [255; 3]);
        assert!((190..276).any(|x| f.get(x, 60) != [0; 3]));
        assert!(measure("12:34", 40, true) > measure("12:34", 14, false));
    }

    /// The quick shape builders give the shapes the slow, exact ones do.
    #[test]
    fn quick_shapes_match_exact_ones() {
        let near = |a: &[Pt], b: &[Pt]| a.len() == b.len() && a.iter().zip(b).all(|(p, q)| (p.0 - q.0).abs() < 0.01 && (p.1 - q.1).abs() < 0.01);
        assert!(near(&round_rect(10.0, 20.0, 80.0, 30.0, 9.0), &crate::ui::rrect(10.0, 20.0, 80.0, 30.0, 9.0)));
        assert!(near(&line(10.0, 20.0, 80.5, 33.0, 7.0), &crate::ui::capsule((10.0, 20.0), (80.5, 33.0), 7.0)));
        assert!(near(&line(50.0, 90.0, 50.0, 20.0, 3.0), &crate::ui::capsule((50.0, 90.0), (50.0, 20.0), 3.0)));
        let exact: Vec<Pt> = (0..96).map(|i| i as f32 / 96.0 * 2.0 * PI).map(|a| (233.0 + cosf(a) * 219.0, 233.0 + sinf(a) * 219.0)).collect();
        assert!(near(&circle(233.0, 233.0, 219.0), &exact));
    }
}
