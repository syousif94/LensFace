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
use crate::ui::{capsule, rrect, text, text_width};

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
    let named = match s.to_ascii_lowercase().as_str() {
        "black" => Some(Rgb(0, 0, 0)),
        "white" => Some(Rgb(255, 255, 255)),
        "red" => Some(Rgb(255, 69, 58)),
        "orange" => Some(Rgb(255, 159, 10)),
        "yellow" => Some(Rgb(255, 214, 10)),
        "green" => Some(Rgb(48, 209, 88)),
        "teal" | "cyan" => Some(Rgb(100, 210, 255)),
        "blue" => Some(Rgb(10, 132, 255)),
        "purple" => Some(Rgb(191, 90, 242)),
        "pink" => Some(Rgb(255, 55, 95)),
        "gray" | "grey" => Some(Rgb(142, 142, 147)),
        "dark" => Some(Rgb(36, 36, 38)),
        _ => None,
    };
    if let Some(c) = named {
        return (c, 1.0);
    }
    let hex = s.strip_prefix('#').unwrap_or(s);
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

pub fn round_rect(x: f32, y: f32, w: f32, h: f32, r: f32) -> Vec<Pt> {
    let r = r.clamp(0.0, w.min(h) / 2.0);
    if r < 0.5 {
        rect(x, y, w, h)
    } else {
        rrect(x, y, w, h, r)
    }
}

fn sides(r: f32) -> usize {
    ((r * 0.9) as usize).clamp(12, 96)
}

pub fn circle(cx: f32, cy: f32, r: f32) -> Vec<Pt> {
    let n = sides(r);
    (0..n).map(|i| i as f32 / n as f32 * 2.0 * PI).map(|a| (cx + cosf(a) * r, cy + sinf(a) * r)).collect()
}

/// A circle's outline `w` wide, or the part of it from angle `a0` to `a1` in degrees, clockwise from
/// the top. A whole ring is drawn as an outer circle with the inner one wound the other way.
pub fn arc(cx: f32, cy: f32, r: f32, w: f32, a0: f32, a1: f32) -> Vec<Pt> {
    let (ro, ri) = (r + w / 2.0, (r - w / 2.0).max(0.0));
    let span = (a1 - a0).clamp(-360.0, 360.0);
    let n = ((sides(ro) as f32 * span.abs() / 360.0) as usize).max(2);
    let at = |i: usize, rad: f32| {
        let a = (a0 + span * i as f32 / n as f32 - 90.0) * PI / 180.0;
        (cx + cosf(a) * rad, cy + sinf(a) * rad)
    };
    let mut v: Vec<Pt> = (0..=n).map(|i| at(i, ro)).collect();
    v.extend((0..=n).rev().map(|i| at(i, ri)));
    v
}

pub fn line(x0: f32, y0: f32, x1: f32, y1: f32, w: f32) -> Vec<Pt> {
    capsule((x0, y0), (x1, y1), w.max(1.0))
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

/// Shows the latest list. Keeps the frame it drew last to tell which rows changed.
#[derive(Default)]
pub struct Canvas {
    shown: Vec<[u8; 3]>,
}

impl Canvas {
    pub fn new() -> Self {
        Self::default()
    }

    /// The next frame is sent whole, as after another screen was shown.
    pub fn invalidate(&mut self) {
        self.shown.clear();
    }

    /// Draw `list` over the frame before it and return the rows that changed.
    pub fn render(&mut self, list: &[Draw], f: &mut Frame, ras: &mut Raster) -> Rows {
        for d in list {
            match d {
                Draw::Clear(c) => f.clear(*c),
                Draw::Poly(pts, (c, a)) if pts.len() >= 3 => {
                    ras.fill(f, pts, Paint::Over(*c, *a));
                }
                Draw::Poly(..) => {}
                Draw::Text { s, x, y, size, bold, align, ink: (c, a) } => {
                    let h = match align {
                        Align::Left => Ha::Left,
                        Align::Center => Ha::Center,
                        Align::Right => Ha::Right,
                    };
                    text(f, &font(*size, *bold), s, *x, *y, Vp::Center, h, *c, *a);
                }
            }
        }
        if self.shown.len() != f.px.len() {
            self.shown = f.px.clone();
            return Some((0, f.h - 1));
        }
        let differs = |y: &usize| f.px[y * f.w..(y + 1) * f.w] != self.shown[y * f.w..(y + 1) * f.w];
        let first = (0..f.h).find(differs)?;
        let last = (first..f.h).rev().find(differs).unwrap_or(first);
        self.shown[first * f.w..(last + 1) * f.w].copy_from_slice(&f.px[first * f.w..(last + 1) * f.w]);
        Some((first, last))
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
        assert_eq!(c.render(&frame(100.0), &mut f, &mut ras), Some((0, 465)));
        assert_eq!(c.render(&frame(100.0), &mut f, &mut ras), None);
        assert_eq!(c.render(&frame(120.0), &mut f, &mut ras), Some((100, 129)));
        assert_eq!(f.get(120, 125), [255; 3]);
        assert_eq!(f.get(120, 105), [0; 3]);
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
        c.render(&list, &mut f, &mut ras);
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
}
