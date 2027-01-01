//! Flat, iOS-style overlays drawn on top of the lens: an activity spinner with a caption and a
//! notification banner. Text uses the U8g2 Helvetica bitmap fonts.

use alloc::string::String;
use alloc::vec::Vec;
use embedded_graphics_core::draw_target::DrawTarget;
use embedded_graphics_core::geometry::{OriginDimensions, Point, Size};
use embedded_graphics_core::pixelcolor::{Rgb888, RgbColor};
use embedded_graphics_core::Pixel;
use libm::{cosf, fabsf, floorf, sinf};
use u8g2_fonts::types::{FontColor, HorizontalAlignment, VerticalPosition};
use u8g2_fonts::{fonts, FontRenderer};

use crate::anim::PI;
use crate::clock::{am_pm, countdown};
use crate::config::Rgb;
use crate::raster::{lerp_u8, paint_px, Frame, Paint, Pt, Raster};

const LABEL: Rgb = Rgb(235, 235, 245);

/// embedded-graphics target that alpha-blends glyph pixels into the frame.
struct Ink<'a> {
    f: &'a mut Frame,
    a: f32,
}

impl OriginDimensions for Ink<'_> {
    fn size(&self) -> Size {
        Size::new(self.f.w as u32, self.f.h as u32)
    }
}

impl DrawTarget for Ink<'_> {
    type Color = Rgb888;
    type Error = core::convert::Infallible;
    fn draw_iter<I: IntoIterator<Item = Pixel<Rgb888>>>(&mut self, pixels: I) -> Result<(), Self::Error> {
        for Pixel(p, c) in pixels {
            if p.x < 0 || p.y < 0 || p.x as usize >= self.f.w || p.y as usize >= self.f.h {
                continue;
            }
            let i = p.y as usize * self.f.w + p.x as usize;
            paint_px(&mut self.f.px[i], Paint::Over(Rgb(c.r(), c.g(), c.b()), self.a), 1.0);
        }
        Ok(())
    }
}

pub(crate) fn text_width(font: &FontRenderer, s: &str) -> i32 {
    font.get_rendered_dimensions(s, Point::zero(), VerticalPosition::Baseline)
        .map(|d| d.advance.x)
        .unwrap_or(0)
}

/// Truncate with "..." to fit `max_w` pixels.
pub(crate) fn fit(font: &FontRenderer, s: &str, max_w: f32) -> String {
    if text_width(font, s) as f32 <= max_w {
        return String::from(s);
    }
    let mut chars: Vec<char> = s.chars().collect();
    while !chars.is_empty() {
        chars.pop();
        let mut t: String = chars.iter().collect();
        t.push_str("...");
        if text_width(font, &t) as f32 <= max_w {
            return t;
        }
    }
    String::from("...")
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn text(
    f: &mut Frame,
    font: &FontRenderer,
    s: &str,
    x: f32,
    y: f32,
    v: VerticalPosition,
    h: HorizontalAlignment,
    col: Rgb,
    a: f32,
) {
    if s.is_empty() || a <= 0.01 {
        return;
    }
    let mut ink = Ink { f, a };
    let _ = font.render_aligned(
        s,
        Point::new(floorf(x) as i32, floorf(y) as i32),
        v,
        h,
        FontColor::Transparent(Rgb888::new(col.0, col.1, col.2)),
        &mut ink,
    );
}

/// Capsule (line with round caps) polygon.
pub(crate) fn capsule(p0: Pt, p1: Pt, w: f32) -> Vec<Pt> {
    let (dx, dy) = (p1.0 - p0.0, p1.1 - p0.1);
    let ang = libm::atan2f(dy, dx);
    let r = w / 2.0;
    let mut v = Vec::with_capacity(20);
    for k in 0..=8 {
        let a = ang + PI / 2.0 + k as f32 / 8.0 * PI;
        v.push((p0.0 + cosf(a) * r, p0.1 + sinf(a) * r));
    }
    for k in 0..=8 {
        let a = ang - PI / 2.0 + k as f32 / 8.0 * PI;
        v.push((p1.0 + cosf(a) * r, p1.1 + sinf(a) * r));
    }
    v
}

/// Stadium / pill polygon.
fn pill(x: f32, y: f32, w: f32, h: f32) -> Vec<Pt> {
    let r = h / 2.0;
    let mut v = Vec::with_capacity(34);
    for k in 0..=16 {
        let a = -PI / 2.0 + k as f32 / 16.0 * PI;
        v.push((x + w - r + cosf(a) * r, y + r + sinf(a) * r));
    }
    for k in 0..=16 {
        let a = PI / 2.0 + k as f32 / 16.0 * PI;
        v.push((x + r + cosf(a) * r, y + r + sinf(a) * r));
    }
    v
}

pub(crate) fn disc(cx: f32, cy: f32, r: f32) -> Vec<Pt> {
    (0..32).map(|i| {
        let a = i as f32 / 32.0 * 2.0 * PI;
        (cx + cosf(a) * r, cy + sinf(a) * r)
    }).collect()
}

fn spinner(f: &mut Frame, ras: &mut Raster, c: f32, cy: f32, r: f32, a: f32, spin_a: f32) {
    let step = floorf(spin_a / (2.0 * PI) * 12.0) as i32;
    let (ro, ri) = (r * 0.075, r * 0.038);
    let lw = (r * 0.022).max(2.0);
    for i in 0..12 {
        let ang = i as f32 / 12.0 * 2.0 * PI - PI / 2.0;
        let age = (step - i).rem_euclid(12) as f32;
        let alpha = a * (1.0 - age / 9.0).max(0.18);
        let p0 = (c + cosf(ang) * ri, cy + sinf(ang) * ri);
        let p1 = (c + cosf(ang) * ro, cy + sinf(ang) * ro);
        ras.fill(f, &capsule(p0, p1, lw), Paint::Over(LABEL, alpha));
    }
}

/// UIActivityIndicator-style spinner and/or caption under a face that has slid up.
#[allow(clippy::too_many_arguments)]
pub fn draw_loading(f: &mut Frame, ras: &mut Raster, c: f32, r: f32, a: f32, spin_a: f32, spin: bool, caption: &str) {
    let has_text = !caption.is_empty();
    let cy = c + r * if spin && has_text { 0.36 } else { 0.44 };
    let ty = c + r * if spin && has_text { 0.58 } else { 0.44 };
    if spin {
        spinner(f, ras, c, cy, r, a, spin_a);
    }
    if has_text {
        let font = FontRenderer::new::<fonts::u8g2_font_helvR14_tf>().with_ignore_unknown_chars(true);
        let s = fit(&font, caption, r * 1.1);
        text(f, &font, &s, c, ty, VerticalPosition::Center, HorizontalAlignment::Center, LABEL, 0.62 * a);
    }
}

const CAPTION_LINES: usize = 3;
const CAPTION_LH: f32 = 27.0;

fn caption_font() -> FontRenderer {
    FontRenderer::new::<fonts::u8g2_font_helvR18_tf>().with_ignore_unknown_chars(true)
}

/// Word-wrap a transcript and keep its last lines, so the newest words stay visible.
pub(crate) fn wrap_caption(s: &str, r: f32) -> Vec<String> {
    let mut lines = wrap(&caption_font(), s, r * 1.36);
    lines.split_off(lines.len().saturating_sub(CAPTION_LINES))
}

fn working_font() -> FontRenderer {
    FontRenderer::new::<fonts::u8g2_font_helvR14_tf>().with_ignore_unknown_chars(true)
}

/// Word-wrap what the assistant is doing onto at most two lines.
pub(crate) fn wrap_working(s: &str, r: f32) -> Vec<String> {
    let font = working_font();
    let mut lines = wrap(&font, s, r * 1.25);
    if lines.len() > 2 {
        let rest = lines.split_off(1).join(" ");
        lines.push(fit(&font, &rest, r * 1.25));
    }
    lines
}

/// Spinner with what the assistant is doing below it.
pub(crate) fn draw_working(f: &mut Frame, ras: &mut Raster, c: f32, r: f32, a: f32, spin_a: f32, lines: &[String]) {
    spinner(f, ras, c, c + r * if lines.is_empty() { 0.44 } else { 0.36 }, r, a, spin_a);
    let font = working_font();
    for (i, l) in lines.iter().enumerate() {
        let y = c + r * (0.54 + 0.1 * i as f32);
        text(f, &font, l, c, y, VerticalPosition::Center, HorizontalAlignment::Center, LABEL, 0.75 * a);
    }
}

pub(crate) fn wrap(font: &FontRenderer, s: &str, max_w: f32) -> Vec<String> {
    // the font only has Latin-1, so typographic punctuation would vanish
    let s: String = s
        .chars()
        .map(|c| match c {
            '\u{2018}' | '\u{2019}' => '\'',
            '\u{201c}' | '\u{201d}' => '"',
            '\u{2013}' | '\u{2014}' => '-',
            c => c,
        })
        .collect();
    let mut lines: Vec<String> = Vec::new();
    for word in s.split_whitespace() {
        if let Some(last) = lines.last_mut() {
            let len = last.len();
            last.push(' ');
            last.push_str(word);
            if text_width(font, last) as f32 <= max_w {
                continue;
            }
            last.truncate(len);
        }
        lines.push(fit(font, word, max_w));
    }
    lines
}

/// Centred transcript lines under a face that has slid up. Returns the rows it covers.
pub(crate) fn draw_caption(f: &mut Frame, c: f32, r: f32, a: f32, lines: &[String]) -> Option<(usize, usize)> {
    let font = caption_font();
    let h = CAPTION_LINES as f32 * CAPTION_LH;
    let top = c + r * 0.48 - h / 2.0;
    let y0 = top + (h - lines.len() as f32 * CAPTION_LH) / 2.0;
    for (i, l) in lines.iter().enumerate() {
        let y = y0 + CAPTION_LH * (i as f32 + 0.5);
        text(f, &font, l, c, y, VerticalPosition::Center, HorizontalAlignment::Center, LABEL, 0.9 * a);
    }
    Some((floorf(top) as usize, ((top + h) as usize + 1).min(f.h - 1)))
}

pub(crate) fn rrect(x: f32, y: f32, w: f32, h: f32, rad: f32) -> Vec<Pt> {
    let mut v = Vec::with_capacity(40);
    for (cx, cy, a0) in [(x + w - rad, y + rad, -PI / 2.0), (x + w - rad, y + h - rad, 0.0), (x + rad, y + h - rad, PI / 2.0), (x + rad, y + rad, PI)] {
        for k in 0..=8 {
            let a = a0 + k as f32 / 8.0 * PI / 2.0;
            v.push((cx + cosf(a) * rad, cy + sinf(a) * rad));
        }
    }
    v
}

/// Battery and Wi-Fi state shown in the pill at the bottom of the face.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeviceStatus {
    /// Charge in percent, `None` when it can't be read.
    pub battery: Option<u8>,
    /// Signal bars 0..=3, 0 when offline.
    pub wifi_bars: u8,
    /// Joining a network: all bars pulse instead of showing `wifi_bars`.
    pub connecting: bool,
}

const STATUS_W: f32 = 80.0;
const STATUS_H: f32 = 26.0;

fn status_top(c: f32, r: f32) -> f32 {
    c + r * 0.86 - STATUS_H / 2.0
}

/// Rows covered by [`draw_status`].
pub(crate) fn status_rows(c: f32, r: f32, h: usize) -> (usize, usize) {
    let y = status_top(c, r);
    (y as usize, ((y + STATUS_H) as usize).min(h - 1))
}

const CLOCK_H: f32 = 26.0;

/// Rows covered by [`draw_clock`].
pub(crate) fn clock_rows(c: f32, r: f32) -> (usize, usize) {
    let y = c - r * 0.84 - CLOCK_H / 2.0;
    (y as usize, (y + CLOCK_H) as usize)
}

/// Time of day at the top of the screen, in minutes since midnight.
pub(crate) fn draw_clock(f: &mut Frame, c: f32, r: f32, minutes: u16) {
    let font = FontRenderer::new::<fonts::u8g2_font_helvB18_tf>();
    text(f, &font, &am_pm(minutes), c, c - r * 0.84, VerticalPosition::Center, HorizontalAlignment::Center, LABEL, 0.85);
}

const TIMER_H: f32 = 36.0;

fn timer_y(c: f32, r: f32) -> f32 {
    c - r * 0.67
}

/// Rows covered by [`draw_timer`].
pub(crate) fn timer_rows(c: f32, r: f32) -> (usize, usize) {
    let y = timer_y(c, r) - TIMER_H / 2.0;
    (y as usize, (y + TIMER_H) as usize)
}

/// Whether a tap is meant for the timer pill; the area is larger than the pill, for fingers.
pub(crate) fn timer_hit(c: f32, r: f32, x: f32, y: f32) -> bool {
    fabsf(x - c) < 95.0 && fabsf(y - timer_y(c, r)) < 42.0
}

/// Orange pill under the clock with the time left on a timer.
pub(crate) fn draw_timer(f: &mut Frame, ras: &mut Raster, c: f32, r: f32, secs: u32) {
    let font = FontRenderer::new::<fonts::u8g2_font_helvB18_tf>();
    let s = countdown(secs as i64);
    let w = (text_width(&font, &s) as f32 + 36.0).max(96.0);
    let y = timer_y(c, r);
    ras.fill(f, &pill(c - w / 2.0, y - TIMER_H / 2.0, w, TIMER_H), Paint::Over(Rgb(255, 149, 0), 1.0));
    text(f, &font, &s, c, y, VerticalPosition::Center, HorizontalAlignment::Center, Rgb::BLACK, 1.0);
}

/// Brightness steps in the connecting pulse; each step redraws and pushes the pill's rows.
pub(crate) const PULSE_STEPS: u8 = 8;

/// Gray pill with a horizontal battery and vertical signal bars. `pulse` is 0..=[`PULSE_STEPS`].
pub(crate) fn draw_status(f: &mut Frame, ras: &mut Raster, c: f32, r: f32, s: DeviceStatus, pulse: u8) {
    const GRAY: Rgb = Rgb(58, 58, 60);
    const DIM: Rgb = Rgb(108, 108, 112);
    let (x, y) = (c - STATUS_W / 2.0, status_top(c, r));
    let cy = y + STATUS_H / 2.0;
    ras.fill(f, &pill(x, y, STATUS_W, STATUS_H), Paint::Over(GRAY, 1.0));

    let (bx, bw, bh) = (x + 11.0, 28.0, 14.0);
    ras.fill(f, &rrect(bx, cy - bh / 2.0, bw, bh, 4.0), Paint::Over(LABEL, 1.0));
    ras.fill(f, &rrect(bx + 1.5, cy - bh / 2.0 + 1.5, bw - 3.0, bh - 3.0, 2.8), Paint::Over(GRAY, 1.0));
    ras.fill(f, &rrect(bx + bw + 1.0, cy - 2.5, 2.5, 5.0, 1.2), Paint::Over(LABEL, 1.0));
    if let Some(pct) = s.battery {
        let col = match pct {
            0..=20 => Rgb(255, 69, 58),
            21..=50 => Rgb(255, 214, 10),
            _ => Rgb(48, 209, 88),
        };
        let w = ((bw - 6.0) * pct.min(100) as f32 / 100.0).max(2.0);
        ras.fill(f, &rrect(bx + 3.0, cy - bh / 2.0 + 3.0, w, bh - 6.0, (w / 2.0).min(1.8)), Paint::Over(col, 1.0));
    }

    let (sx, base) = (bx + bw + 12.5, cy + 7.0);
    let glow = pulse as f32 / PULSE_STEPS as f32;
    for i in 0..3u8 {
        let h = 5.0 + 4.5 * i as f32;
        let col = if s.connecting {
            Rgb(lerp_u8(DIM.0, LABEL.0, glow), lerp_u8(DIM.1, LABEL.1, glow), lerp_u8(DIM.2, LABEL.2, glow))
        } else if i < s.wifi_bars {
            LABEL
        } else {
            DIM
        };
        ras.fill(f, &rrect(sx + i as f32 * 6.5, base - h, 4.0, h, 1.5), Paint::Over(col, 1.0));
    }
}

/// Debug read-out: monospace lines on a dark panel in the lower half. Returns the rows it covers.
pub fn draw_hud(f: &mut Frame, ras: &mut Raster, c: f32, r: f32, lines: &[String]) -> Option<(usize, usize)> {
    if lines.is_empty() {
        return None;
    }
    let lh = 14.0;
    let (w, h) = (r * 1.12, lines.len() as f32 * lh + 12.0);
    let (x, y) = (c - w / 2.0, c + r * 0.26);
    ras.fill(f, &rrect(x, y, w, h, 10.0), Paint::Over(Rgb(28, 28, 30), 0.88));
    let font = FontRenderer::new::<fonts::u8g2_font_7x13_tf>().with_ignore_unknown_chars(true);
    for (i, l) in lines.iter().enumerate() {
        let ty = y + 6.0 + lh * (i as f32 + 0.5);
        text(f, &font, l, x + 10.0, ty, VerticalPosition::Center, HorizontalAlignment::Left, LABEL, 1.0);
    }
    Some((floorf(y).max(0.0) as usize, ((y + h) as usize + 1).min(f.h - 1)))
}

/// The glyph in an alert banner's badge.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AlertIcon {
    /// Exclamation mark.
    #[default]
    Bang,
    /// Wi-Fi fan, for anything about the network.
    Wifi,
}

/// Part of a ring between angles `a0` and `a1`, with round ends.
fn arc(cx: f32, cy: f32, rad: f32, w: f32, a0: f32, a1: f32) -> Vec<Pt> {
    const N: usize = 12;
    let (ro, ri) = (rad + w / 2.0, rad - w / 2.0);
    let at = |a: f32, r: f32| (cx + cosf(a) * r, cy + sinf(a) * r);
    let mut v = Vec::with_capacity(2 * N + 16);
    v.extend((0..=N).map(|k| at(a0 + (a1 - a0) * k as f32 / N as f32, ro)));
    let cap = |v: &mut Vec<Pt>, a: f32, from: f32| {
        let (ex, ey) = at(a, rad);
        v.extend((1..6).map(|k| {
            let t = from + k as f32 / 6.0 * PI;
            (ex + cosf(t) * w / 2.0, ey + sinf(t) * w / 2.0)
        }));
    };
    cap(&mut v, a1, a1);
    v.extend((0..=N).map(|k| at(a1 + (a0 - a1) * k as f32 / N as f32, ri)));
    cap(&mut v, a0, a0 + PI);
    v
}

/// Wi-Fi fan filling a badge of radius `r` centred on (`cx`, `cy`): a dot with two arcs above it.
fn wifi_glyph(f: &mut Frame, ras: &mut Raster, cx: f32, cy: f32, r: f32, a: f32) {
    let by = cy + r * 0.4;
    ras.fill(f, &disc(cx, by, r * 0.16), Paint::Over(Rgb::WHITE, a));
    for rad in [0.5, 0.88] {
        ras.fill(f, &arc(cx, by, r * rad, r * 0.2, -PI * 0.75, -PI * 0.25), Paint::Over(Rgb::WHITE, a));
    }
}

/// iOS-style notification banner that drops in from the top.
#[allow(clippy::too_many_arguments)]
pub fn draw_alert(f: &mut Frame, ras: &mut Raster, c: f32, r: f32, a: f32, badge: Rgb, icon: AlertIcon, title: &str, body: &str) {
    let (w, h) = (r * 1.24, r * 0.27);
    let x = c - w / 2.0;
    let y = c - r * 0.66 - (1.0 - a) * r * 0.18;
    let s = 0.92 + 0.08 * a;
    let cy0 = y + h / 2.0;
    let xf = |p: Pt| (c + (p.0 - c) * s, cy0 + (p.1 - cy0) * s);
    let tr = |v: Vec<Pt>| v.into_iter().map(xf).collect::<Vec<Pt>>();

    // soft shadow
    for i in 0..3 {
        let g = r * 0.02 * (i + 1) as f32;
        ras.fill(f, &tr(pill(x - g, y - g + r * 0.015, w + 2.0 * g, h + 2.0 * g)), Paint::Over(Rgb::BLACK, 0.14 * a));
    }
    ras.fill(f, &tr(pill(x, y, w, h)), Paint::Over(Rgb(44, 44, 46), 0.96 * a));

    let ir = h * 0.33;
    let (ix, iy) = xf((x + h * 0.5, y + h / 2.0));
    ras.fill(f, &disc(ix, iy, ir * s), Paint::Over(badge, a));
    match icon {
        AlertIcon::Bang => {
            let bang = FontRenderer::new::<fonts::u8g2_font_helvB24_tf>();
            text(f, &bang, "!", ix, iy + ir * 0.04, VerticalPosition::Center, HorizontalAlignment::Center, Rgb::WHITE, a);
        }
        AlertIcon::Wifi => wifi_glyph(f, ras, ix, iy, ir * s, a),
    }

    let tx0 = x + h * 0.5 + ir + h * 0.2;
    let max_w = (x + w - h * 0.42 - tx0) * s;
    let (tx, ty_title) = xf((tx0, y + h / 2.0 - h * 0.04));
    let (_, ty_body) = xf((tx0, y + h / 2.0 + h * 0.26));
    let tf = FontRenderer::new::<fonts::u8g2_font_helvB14_tf>().with_ignore_unknown_chars(true);
    let bf = FontRenderer::new::<fonts::u8g2_font_helvR12_tf>().with_ignore_unknown_chars(true);
    let t = fit(&tf, title, max_w);
    let b = fit(&bf, body, max_w);
    text(f, &tf, &t, tx, ty_title, VerticalPosition::Baseline, HorizontalAlignment::Left, Rgb::WHITE, a);
    text(f, &bf, &b, tx, ty_body, VerticalPosition::Baseline, HorizontalAlignment::Left, LABEL, 0.6 * a);
}
