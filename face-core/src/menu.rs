//! Full-screen menu drawn without the face: pages that follow the finger sideways, two large buttons
//! on each, with the device read-outs on the last one. One page has the brightness and the volume
//! as wide sliders, filled from the left, that follow a finger dragged along them; *Background*
//! opens a colour wheel.

use alloc::string::String;
use alloc::vec::Vec;
use libm::{atan2f, cosf, expf, fabsf, floorf, roundf, sinf, sqrtf};
use u8g2_fonts::types::{HorizontalAlignment as Ha, VerticalPosition as Vp};
use u8g2_fonts::{fonts, FontRenderer};

use crate::config::{FaceConfig, Rgb};
use crate::face::circ;
use crate::gesture::Ev;
use crate::raster::{clip_convex, lerp_u8i, Frame, Paint, Raster, Rows};
use crate::ui::{rrect, text};

const DIM: Rgb = Rgb(142, 142, 147);
const TILE: Rgb = Rgb(36, 36, 38);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MenuItem {
    Scripts,
    History,
    Brightness,
    Volume,
    Wifi,
    Background,
    Hud,
    Update,
    Restart,
}

/// What a touch on the menu asks for. A level or a colour comes with whether the finger has
/// lifted, which is the moment to save it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Act {
    /// A button was tapped.
    Open(MenuItem),
    /// The panel's brightness, as [`FaceConfig::brightness`].
    Brightness(f32, bool),
    /// The speaker's volume, 0..1.
    Volume(f32, bool),
    Background(Rgb, bool),
}

const BUTTONS: [&[MenuItem]; 5] = [
    &[MenuItem::Scripts, MenuItem::History],
    &[MenuItem::Brightness, MenuItem::Volume],
    &[MenuItem::Wifi, MenuItem::Background],
    &[MenuItem::Hud, MenuItem::Update],
    &[MenuItem::Restart],
];
/// The dimmest the brightness slider goes, so the screen can't be turned off with it.
const DIMMEST: f32 = 0.05;
const LAST: usize = BUTTONS.len();
const PAGE_W: f32 = 466.0;
const TOP: f32 = 98.0;
const TILE_W: f32 = 330.0;
const TILE_H: f32 = 126.0;
const PITCH: f32 = TILE_H + 12.0;
const DOTS_Y: f32 = 388.0;
/// Rows that move with the pages.
const BAND: (usize, usize) = (TOP as usize - 2, DOTS_Y as usize + 8);
/// Finger speed (px/s) that turns the page however far it was dragged.
const FLICK: f32 = 250.0;

/// Read-outs on the menu, already formatted: the last page's, and the line under *Update*.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MenuInfo {
    pub battery: String,
    pub power: String,
    pub ip: String,
    pub update: String,
    /// The lines under *Scripts* and *History*.
    pub scripts: String,
    pub history: String,
}

pub struct Menu {
    hud_on: bool,
    bg: Rgb,
    /// How full the brightness and volume sliders are, 0..1.
    levels: [f32; 2],
    /// The slider under the finger that is dragging.
    grab: Option<usize>,
    picker: Option<Picker>,
    info: MenuInfo,
    /// The page being shown or settled on, and how far the pages are scrolled in pixels.
    page: usize,
    x: f32,
    drag: bool,
    dirty: bool,
    /// The title and footer need drawing too.
    full: bool,
}

impl Default for Menu {
    fn default() -> Self {
        Self::new()
    }
}

impl Menu {
    pub fn new() -> Self {
        Self { hud_on: false, bg: Rgb::BLACK, levels: [0.8; 2], grab: None, picker: None, info: MenuInfo::default(), page: 0, x: 0.0, drag: false, dirty: true, full: true }
    }

    /// Start at the first page.
    pub fn open(&mut self, hud_on: bool, cfg: &FaceConfig) {
        self.page = 0;
        self.x = 0.0;
        self.refresh(hud_on, cfg);
    }

    /// Redraw with these settings, staying on the current page.
    pub fn refresh(&mut self, hud_on: bool, cfg: &FaceConfig) {
        self.hud_on = hud_on;
        self.bg = cfg.palette().bg;
        self.levels = [((cfg.brightness - DIMMEST) / (1.0 - DIMMEST)).clamp(0.0, 1.0), cfg.volume.clamp(0.0, 1.0)];
        self.grab = None;
        self.picker = None;
        self.drag = false;
        self.dirty = true;
        self.full = true;
    }

    pub fn set_info(&mut self, info: MenuInfo) {
        if info != self.info {
            self.info = info;
            self.dirty = true;
        }
    }

    /// The left button: leaves the colour wheel for the menu. False when there was nothing to leave.
    pub fn back(&mut self) -> bool {
        let open = self.picker.take().is_some();
        if open {
            self.dirty = true;
            self.full = true;
        }
        open
    }

    fn slider(item: MenuItem) -> Option<usize> {
        match item {
            MenuItem::Brightness => Some(0),
            MenuItem::Volume => Some(1),
            _ => None,
        }
    }

    /// The button at this point of the page that is showing.
    fn button_at(&self, x: f32, y: f32) -> Option<MenuItem> {
        let row = (y - TOP) / PITCH;
        let inside = y >= TOP && row - floorf(row) <= TILE_H / PITCH && fabsf(x - PAGE_W / 2.0) <= TILE_W / 2.0;
        BUTTONS.get(self.page)?.get(row as usize).copied().filter(|_| inside)
    }

    fn level(&self, slider: usize, done: bool) -> Act {
        let v = self.levels[slider];
        if slider == 0 {
            Act::Brightness(DIMMEST + v * (1.0 - DIMMEST), done)
        } else {
            Act::Volume(v, done)
        }
    }

    /// Follows swipes and the sliders, and returns what was asked for.
    pub fn on_event(&mut self, ev: Ev) -> Option<Act> {
        if let Some(p) = self.picker.as_mut() {
            let (rgb, done) = p.on_event(ev)?;
            self.bg = rgb;
            return Some(Act::Background(rgb, done));
        }
        match ev {
            Ev::Drag { x0, y0, dx, .. } => {
                if !self.drag {
                    // a finger that starts on a slider moves it; anywhere else it turns the page
                    let settled = self.x == self.page as f32 * PAGE_W;
                    self.grab = self.button_at(x0, y0).and_then(Self::slider).filter(|_| settled);
                }
                self.drag = true;
                self.dirty = true;
                if let Some(i) = self.grab {
                    self.levels[i] = (self.levels[i] + dx / TILE_W).clamp(0.0, 1.0);
                    return Some(self.level(i, false));
                }
                let past_end = self.x < 0.0 || self.x > LAST as f32 * PAGE_W;
                self.x -= dx * if past_end { 0.35 } else { 1.0 };
            }
            Ev::Release { vx, .. } => {
                self.drag = false;
                if let Some(i) = self.grab.take() {
                    return Some(self.level(i, true));
                }
                let to = if vx < -FLICK {
                    self.page + 1
                } else if vx > FLICK {
                    self.page.saturating_sub(1)
                } else {
                    roundf(self.x / PAGE_W).max(0.0) as usize
                };
                self.page = to.min(LAST);
            }
            Ev::Tap { x, y } => {
                let item = self.button_at(x, y)?;
                if let Some(i) = Self::slider(item) {
                    // a tap fills the slider up to the finger
                    self.levels[i] = ((x - (PAGE_W - TILE_W) / 2.0) / TILE_W).clamp(0.0, 1.0);
                    self.dirty = true;
                    return Some(self.level(i, true));
                }
                if item == MenuItem::Background {
                    self.picker = Some(Picker::new(self.bg));
                    return None;
                }
                return Some(Act::Open(item));
            }
            _ => {}
        }
        None
    }

    /// Settle on the page after a swipe.
    pub fn update(&mut self, dt: f32) {
        let to = self.page as f32 * PAGE_W;
        if self.drag || self.x == to {
            return;
        }
        self.x += (to - self.x) * (1.0 - expf(-dt.clamp(0.0, 0.1) * 14.0));
        if fabsf(to - self.x) < 1.0 {
            self.x = to;
        }
        self.dirty = true;
    }

    pub fn render(&mut self, f: &mut Frame, ras: &mut Raster) -> Rows {
        if let Some(p) = self.picker.as_mut() {
            return p.render(f, ras);
        }
        if !self.dirty {
            return None;
        }
        self.dirty = false;
        let full = core::mem::take(&mut self.full);
        let c = f.w as f32 / 2.0;
        if full {
            f.clear(Rgb::BLACK);
            let title = FontRenderer::new::<fonts::u8g2_font_helvB18_tf>();
            let small = FontRenderer::new::<fonts::u8g2_font_helvR10_tf>();
            text(f, &title, "Menu", c, 62.0, Vp::Center, Ha::Center, Rgb::WHITE, 1.0);
            text(f, &small, "< back", c, 424.0, Vp::Center, Ha::Center, DIM, 1.0);
        } else {
            f.px[BAND.0 * f.w..(BAND.1 + 1) * f.w].fill([0; 3]);
        }
        for page in 0..=LAST {
            let pc = c + roundf(page as f32 * PAGE_W - self.x);
            if fabsf(pc - c) >= PAGE_W {
                continue;
            }
            match BUTTONS.get(page) {
                Some(items) => {
                    for (i, item) in items.iter().enumerate() {
                        self.draw_button(f, ras, *item, pc, TOP + PITCH * i as f32);
                    }
                }
                None => self.draw_info(f, ras, pc),
            }
        }
        let shown = roundf(self.x / PAGE_W);
        for i in 0..=LAST {
            let x = c + (i as f32 - LAST as f32 / 2.0) * 20.0;
            let col = if i as f32 == shown { Rgb::WHITE } else { Rgb(72, 72, 74) };
            ras.fill(f, &circ(x, DOTS_Y, 4.5, 24), Paint::Over(col, 1.0));
        }
        Some(if full { (0, f.h - 1) } else { BAND })
    }

    /// A slider as wide and as tall as a button: the part left of the level is light, and what is
    /// written on it turns dark there.
    fn draw_slider(&self, f: &mut Frame, ras: &mut Raster, slider: usize, c: f32, top: f32) {
        let label_font = FontRenderer::new::<fonts::u8g2_font_helvB24_tf>();
        let value_font = FontRenderer::new::<fonts::u8g2_font_helvR18_tf>();
        let (left, cy, level) = (c - TILE_W / 2.0, top + TILE_H / 2.0, self.levels[slider]);
        let tile = rrect(left, top, TILE_W, TILE_H, 28.0);
        ras.fill(f, &tile, Paint::Over(TILE, 1.0));
        text(f, &label_font, ["Brightness", "Volume"][slider], left + 28.0, cy, Vp::Center, Ha::Left, Rgb::WHITE, 1.0);
        let percent = alloc::format!("{}%", roundf(level * 100.0) as u32);
        text(f, &value_font, &percent, left + TILE_W - 28.0, cy, Vp::Center, Ha::Right, Rgb::WHITE, 1.0);
        let filled = clip_convex(&tile, &crate::canvas::rect(left - 1.0, top - 1.0, TILE_W * level + 1.0, TILE_H + 2.0));
        // the tile's grey becomes white and white becomes black, so the words stay readable
        ras.fill_with(f, &filled, |_, p, cov| {
            for v in p.iter_mut() {
                let light = 255u32.saturating_sub((v.saturating_sub(TILE.0) as u32 * 298) >> 8) as u8;
                *v = lerp_u8i(*v, light, cov);
            }
        });
    }

    fn draw_button(&self, f: &mut Frame, ras: &mut Raster, item: MenuItem, c: f32, top: f32) {
        if let Some(slider) = Self::slider(item) {
            return self.draw_slider(f, ras, slider, c, top);
        }
        let hex = alloc::format!("#{:02X}{:02X}{:02X}", self.bg.0, self.bg.1, self.bg.2);
        let label_font = FontRenderer::new::<fonts::u8g2_font_helvB24_tf>();
        let value_font = FontRenderer::new::<fonts::u8g2_font_helvR14_tf>().with_ignore_unknown_chars(true);
        ras.fill(f, &rrect(c - TILE_W / 2.0, top, TILE_W, TILE_H, 28.0), Paint::Over(TILE, 1.0));
        let (label, value) = match item {
            MenuItem::Scripts => ("Scripts", self.info.scripts.as_str()),
            MenuItem::History => ("History", self.info.history.as_str()),
            MenuItem::Wifi => ("Wi-Fi", self.info.ip.as_str()),
            MenuItem::Background => ("Background", hex.as_str()),
            MenuItem::Brightness | MenuItem::Volume => ("", ""),
            MenuItem::Hud => ("Debug HUD", if self.hud_on { "On" } else { "Off" }),
            MenuItem::Update => ("Update", self.info.update.as_str()),
            MenuItem::Restart => ("Restart", ""),
        };
        let (x, cy) = (c - TILE_W / 2.0 + 28.0, top + TILE_H / 2.0);
        let col = if item == MenuItem::Restart { Rgb(255, 69, 58) } else { Rgb::WHITE };
        text(f, &label_font, label, x, if value.is_empty() { cy } else { cy - 15.0 }, Vp::Center, Ha::Left, col, 1.0);
        text(f, &value_font, value, x, cy + 20.0, Vp::Center, Ha::Left, DIM, 1.0);
        if item == MenuItem::Background {
            let x = c + TILE_W / 2.0 - 50.0;
            ras.fill(f, &circ(x, cy, 22.0, 40), Paint::Over(DIM, 1.0));
            ras.fill(f, &circ(x, cy, 20.0, 40), Paint::Over(self.bg, 1.0));
        }
    }

    fn draw_info(&self, f: &mut Frame, ras: &mut Raster, c: f32) {
        let label_font = FontRenderer::new::<fonts::u8g2_font_helvR14_tf>();
        let value_font = FontRenderer::new::<fonts::u8g2_font_helvR18_tf>().with_ignore_unknown_chars(true);
        let h = PITCH + TILE_H;
        ras.fill(f, &rrect(c - TILE_W / 2.0, TOP, TILE_W, h, 28.0), Paint::Over(TILE, 1.0));
        let info = [("Battery", &self.info.battery), ("Power", &self.info.power), ("Wi-Fi IP", &self.info.ip)];
        for (i, (label, value)) in info.into_iter().enumerate() {
            let cy = TOP + 14.0 + (h - 28.0) * (i as f32 + 0.5) / 3.0;
            text(f, &label_font, label, c - TILE_W / 2.0 + 28.0, cy - 14.0, Vp::Center, Ha::Left, DIM, 1.0);
            text(f, &value_font, value, c - TILE_W / 2.0 + 28.0, cy + 13.0, Vp::Center, Ha::Left, Rgb::WHITE, 1.0);
        }
    }
}

/// Hue and saturation 0..1 to a colour at full value.
fn hue_sat(h: f32, s: f32) -> [f32; 3] {
    let h6 = (h - floorf(h)) * 6.0;
    let ch = |shift: f32| {
        let k = (h6 + shift) % 6.0;
        1.0 - s * (1.0 - (fabsf(k - 3.0) - 1.0).clamp(0.0, 1.0))
    };
    [ch(0.0), ch(4.0), ch(2.0)]
}

fn hsv(h: f32, s: f32, v: f32) -> Rgb {
    let c = hue_sat(h, s);
    Rgb((c[0] * v * 255.0 + 0.5) as u8, (c[1] * v * 255.0 + 0.5) as u8, (c[2] * v * 255.0 + 0.5) as u8)
}

fn to_hsv(c: Rgb) -> (f32, f32, f32) {
    let (r, g, b) = (c.0 as f32 / 255.0, c.1 as f32 / 255.0, c.2 as f32 / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let d = max - min;
    if d <= 0.0 {
        return (0.0, 0.0, max);
    }
    let h = if max == r {
        ((g - b) / d + 6.0) % 6.0
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h / 6.0, d / max, max)
}

/// The colour wheel's centre and radius.
const WHEEL: (f32, f32, f32) = (233.0, 208.0, 118.0);
/// The slider under it, from black to the wheel's colour: left, top, width, height.
const SHADE: (f32, f32, f32, f32) = (108.0, 346.0, 250.0, 58.0);
/// Rows redrawn when the colour changes.
const PICK_BAND: (usize, usize) = (68, 414);
/// Below this the shade is as good as black, and a touch on the wheel brings it back up.
const DARK: f32 = 0.08;

/// Picks the background: a wheel of every hue, paler towards the middle, and a slider for how
/// dark it is.
struct Picker {
    h: f32,
    s: f32,
    v: f32,
    /// The wheel at full value, drawn once: a square of `2 * radius + 1` pixels a side.
    wheel: Vec<[u8; 3]>,
    /// The finger is on the wheel (true) or the slider.
    grab: Option<bool>,
    /// Where the dragging finger is.
    at: (f32, f32),
    drag: bool,
    dirty: bool,
    full: bool,
}

impl Picker {
    fn new(bg: Rgb) -> Self {
        let (h, s, v) = to_hsv(bg);
        let (r, n) = (WHEEL.2, WHEEL.2 as usize * 2 + 1);
        let mut wheel = Vec::with_capacity(n * n);
        for j in 0..n {
            for i in 0..n {
                let (dx, dy) = (i as f32 - r, j as f32 - r);
                let d = sqrtf(dx * dx + dy * dy);
                let a = (r + 0.5 - d).clamp(0.0, 1.0) * 255.0;
                let c = if a > 0.0 { hue_sat(atan2f(dy, dx) / (2.0 * core::f32::consts::PI), (d / r).min(1.0)) } else { [0.0; 3] };
                wheel.push([(c[0] * a) as u8, (c[1] * a) as u8, (c[2] * a) as u8]);
            }
        }
        Self { h, s, v, wheel, grab: None, at: (0.0, 0.0), drag: false, dirty: true, full: true }
    }

    fn rgb(&self) -> Rgb {
        hsv(self.h, self.s, self.v)
    }

    /// Which of the two the point is on.
    fn part_at(x: f32, y: f32) -> Option<bool> {
        let (dx, dy) = (x - WHEEL.0, y - WHEEL.1);
        if dx * dx + dy * dy <= (WHEEL.2 + 14.0) * (WHEEL.2 + 14.0) {
            Some(true)
        } else if y >= SHADE.1 - 12.0 && y <= SHADE.1 + SHADE.3 + 16.0 && x >= SHADE.0 - 24.0 && x <= SHADE.0 + SHADE.2 + 24.0 {
            Some(false)
        } else {
            None
        }
    }

    fn set(&mut self, wheel: bool, x: f32, y: f32) {
        if wheel {
            let (dx, dy) = (x - WHEEL.0, y - WHEEL.1);
            let h = atan2f(dy, dx) / (2.0 * core::f32::consts::PI);
            self.h = h - floorf(h);
            self.s = (sqrtf(dx * dx + dy * dy) / WHEEL.2).min(1.0);
            if self.v < DARK {
                self.v = 1.0;
            }
        } else {
            self.v = ((x - SHADE.0) / SHADE.2).clamp(0.0, 1.0);
        }
        self.dirty = true;
    }

    /// The colour now and whether the finger has lifted, when a touch changed it.
    fn on_event(&mut self, ev: Ev) -> Option<(Rgb, bool)> {
        match ev {
            Ev::Drag { x0, y0, dx, dy } => {
                if !self.drag {
                    self.drag = true;
                    self.grab = Self::part_at(x0, y0);
                    self.at = (x0, y0);
                }
                self.at = (self.at.0 + dx, self.at.1 + dy);
                self.set(self.grab?, self.at.0, self.at.1);
                Some((self.rgb(), false))
            }
            Ev::Release { .. } => {
                self.drag = false;
                self.grab.take().map(|_| (self.rgb(), true))
            }
            Ev::Tap { x, y } => {
                self.set(Self::part_at(x, y)?, x, y);
                Some((self.rgb(), true))
            }
            _ => None,
        }
    }

    fn render(&mut self, f: &mut Frame, ras: &mut Raster) -> Rows {
        if !self.dirty {
            return None;
        }
        self.dirty = false;
        let full = core::mem::take(&mut self.full);
        if full {
            f.clear(Rgb::BLACK);
            let title = FontRenderer::new::<fonts::u8g2_font_helvB18_tf>();
            let small = FontRenderer::new::<fonts::u8g2_font_helvR10_tf>();
            text(f, &title, "Background", WHEEL.0, 46.0, Vp::Center, Ha::Center, Rgb::WHITE, 1.0);
            text(f, &small, "< back", WHEEL.0, 436.0, Vp::Center, Ha::Center, DIM, 1.0);
        } else {
            f.px[PICK_BAND.0 * f.w..(PICK_BAND.1 + 1) * f.w].fill([0; 3]);
        }
        let (r, n) = (WHEEL.2, WHEEL.2 as usize * 2 + 1);
        let (left, top) = ((WHEEL.0 - r) as usize, (WHEEL.1 - r) as usize);
        for (j, row) in self.wheel.chunks_exact(n).enumerate() {
            let at = (top + j) * f.w + left;
            f.px[at..at + n].copy_from_slice(row);
        }
        // the spot that was picked, in the colour it gives
        let a = self.h * 2.0 * core::f32::consts::PI;
        let (x, y) = (WHEEL.0 + cosf(a) * self.s * r, WHEEL.1 + sinf(a) * self.s * r);
        ras.fill(f, &circ(x, y, 19.0, 40), Paint::Over(Rgb::BLACK, 0.55));
        ras.fill(f, &circ(x, y, 17.0, 40), Paint::Over(Rgb::WHITE, 1.0));
        ras.fill(f, &circ(x, y, 13.5, 40), Paint::Over(self.rgb(), 1.0));

        let (sx, sy, sw, sh) = SHADE;
        let bright = hue_sat(self.h, self.s);
        let w = f.w;
        ras.fill(f, &rrect(sx - 2.0, sy - 2.0, sw + 4.0, sh + 4.0, 24.0), Paint::Over(Rgb(72, 72, 74), 1.0));
        ras.fill_with(f, &rrect(sx, sy, sw, sh, 22.0), |idx, p, cov| {
            let t = (((idx % w) as f32 - sx) / sw).clamp(0.0, 1.0) * 255.0;
            for (v, c) in p.iter_mut().zip(bright) {
                *v = lerp_u8i(*v, (c * t) as u8, cov);
            }
        });
        let kx = (sx + self.v * sw).clamp(sx + 7.0, sx + sw - 7.0);
        ras.fill(f, &rrect(kx - 7.0, sy - 7.0, 14.0, sh + 14.0, 7.0), Paint::Over(Rgb::BLACK, 0.55));
        ras.fill(f, &rrect(kx - 5.0, sy - 5.0, 10.0, sh + 10.0, 5.0), Paint::Over(Rgb::WHITE, 1.0));
        Some(if full { (0, f.h - 1) } else { PICK_BAND })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn swipe(m: &mut Menu, dx: f32, vx: f32) {
        m.on_event(Ev::Drag { x0: 233.0, y0: 233.0, dx, dy: 0.0 });
        m.on_event(Ev::Release { vx, vy: 0.0 });
        for _ in 0..60 {
            m.update(1.0 / 30.0);
        }
    }

    #[test]
    fn taps_hit_the_buttons_of_each_page() {
        let mut m = Menu::new();
        for items in BUTTONS {
            for (i, item) in items.iter().enumerate() {
                let got = m.on_event(Ev::Tap { x: 233.0, y: TOP + PITCH * i as f32 + TILE_H / 2.0 });
                match item {
                    MenuItem::Brightness => assert_eq!(got, Some(Act::Brightness(DIMMEST + 0.5 * (1.0 - DIMMEST), true))),
                    MenuItem::Volume => assert_eq!(got, Some(Act::Volume(0.5, true))),
                    MenuItem::Background => {
                        assert_eq!(got, None);
                        assert!(m.back() && !m.back());
                    }
                    _ => assert_eq!(got, Some(Act::Open(*item))),
                }
            }
            assert_eq!(m.on_event(Ev::Tap { x: 233.0, y: 424.0 }), None);
            // between the two buttons, and beside them
            assert_eq!(m.on_event(Ev::Tap { x: 233.0, y: TOP + TILE_H + 6.0 }), None);
            assert_eq!(m.on_event(Ev::Tap { x: 40.0, y: TOP + 20.0 }), None);
            swipe(&mut m, -300.0, 0.0);
        }
        assert_eq!(m.on_event(Ev::Tap { x: 233.0, y: TOP + 10.0 }), None);
    }

    #[test]
    fn sliders_follow_a_finger_that_starts_on_them() {
        let mut m = Menu::new();
        m.refresh(false, &FaceConfig { brightness: DIMMEST, volume: 0.5, ..Default::default() });
        swipe(&mut m, -40.0, -900.0);
        assert_eq!(m.page, 1);
        let y = TOP + TILE_H / 2.0;
        // a quarter of the slider's width to the right, then the finger lifts
        assert_eq!(m.on_event(Ev::Drag { x0: 150.0, y0: y, dx: TILE_W / 4.0, dy: 3.0 }), Some(Act::Brightness(DIMMEST + 0.25 * (1.0 - DIMMEST), false)));
        assert_eq!(m.on_event(Ev::Release { vx: 900.0, vy: 0.0 }), Some(Act::Brightness(DIMMEST + 0.25 * (1.0 - DIMMEST), true)));
        assert_eq!((m.page, m.x), (1, PAGE_W));
        // the volume stops at the ends
        assert_eq!(m.on_event(Ev::Drag { x0: 300.0, y0: y + PITCH, dx: -900.0, dy: 0.0 }), Some(Act::Volume(0.0, false)));
        assert_eq!(m.on_event(Ev::Drag { x0: 300.0, y0: y + PITCH, dx: 2000.0, dy: 0.0 }), Some(Act::Volume(1.0, false)));
        assert_eq!(m.on_event(Ev::Release { vx: 0.0, vy: 0.0 }), Some(Act::Volume(1.0, true)));
        // beside the sliders the page turns
        m.on_event(Ev::Drag { x0: 30.0, y0: y, dx: 40.0, dy: 0.0 });
        m.on_event(Ev::Release { vx: 900.0, vy: 0.0 });
        assert_eq!(m.page, 0);
    }

    #[test]
    fn colours_survive_the_wheel() {
        for c in [Rgb(255, 0, 0), Rgb(55, 26, 148), Rgb(11, 122, 59), Rgb(200, 200, 200), Rgb::BLACK, Rgb::WHITE, Rgb(224, 64, 127)] {
            let (h, s, v) = to_hsv(c);
            let back = hsv(h, s, v);
            for (a, b) in [(c.0, back.0), (c.1, back.1), (c.2, back.2)] {
                assert!(a.abs_diff(b) <= 1, "{c:?} came back as {back:?}");
            }
        }
    }

    #[test]
    fn the_wheel_picks_hues_and_the_slider_darkens_them() {
        let mut m = Menu::new();
        swipe(&mut m, -40.0, -900.0);
        swipe(&mut m, -40.0, -900.0);
        assert_eq!(m.on_event(Ev::Tap { x: 233.0, y: TOP + PITCH + 40.0 }), None);
        // right of the centre, at the rim, is red; from black it comes up at full strength
        assert_eq!(m.on_event(Ev::Tap { x: WHEEL.0 + WHEEL.2, y: WHEEL.1 }), Some(Act::Background(Rgb(255, 0, 0), true)));
        // dragging the slider to its middle halves it
        let got = m.on_event(Ev::Drag { x0: SHADE.0 + SHADE.2, y0: SHADE.1 + 20.0, dx: -SHADE.2 / 2.0, dy: 0.0 });
        assert_eq!(got, Some(Act::Background(Rgb(128, 0, 0), false)));
        assert_eq!(m.on_event(Ev::Release { vx: 0.0, vy: 0.0 }), Some(Act::Background(Rgb(128, 0, 0), true)));
        // the middle of the wheel is grey
        assert_eq!(m.on_event(Ev::Tap { x: WHEEL.0, y: WHEEL.1 }), Some(Act::Background(Rgb(128, 128, 128), true)));
        // a touch on neither changes nothing
        assert_eq!(m.on_event(Ev::Tap { x: 233.0, y: 440.0 }), None);
        let mut f = Frame::new(466, 466);
        let mut ras = Raster::new();
        assert_eq!(m.render(&mut f, &mut ras), Some((0, 465)));
        assert_eq!(m.render(&mut f, &mut ras), None);
        m.on_event(Ev::Tap { x: WHEEL.0, y: WHEEL.1 - 60.0 });
        assert_eq!(m.render(&mut f, &mut ras), Some(PICK_BAND));
        assert!(m.back());
        assert_eq!(m.render(&mut f, &mut ras), Some((0, 465)));
    }

    #[test]
    fn pages_follow_the_finger_and_settle() {
        let mut m = Menu::new();
        m.on_event(Ev::Drag { x0: 233.0, y0: 233.0, dx: -80.0, dy: 0.0 });
        assert_eq!(m.x, 80.0);
        swipe(&mut m, 0.0, 0.0);
        assert_eq!((m.page, m.x), (0, 0.0));
        swipe(&mut m, -40.0, -900.0);
        assert_eq!((m.page, m.x), (1, PAGE_W));
        for _ in 0..5 {
            swipe(&mut m, -40.0, -900.0);
        }
        assert_eq!((m.page, m.x), (LAST, LAST as f32 * PAGE_W));
        swipe(&mut m, 40.0, 900.0);
        assert_eq!(m.page, LAST - 1);
    }

    #[test]
    fn partial_redraws_match_full_ones() {
        let mut m = Menu::new();
        let (mut a, mut b, mut ras) = (Frame::new(466, 466), Frame::new(466, 466), Raster::new());
        m.render(&mut a, &mut ras);
        m.on_event(Ev::Drag { x0: 233.0, y0: 233.0, dx: -150.0, dy: 0.0 });
        assert_eq!(m.render(&mut a, &mut ras), Some(BAND));
        m.refresh(false, &FaceConfig::default());
        m.render(&mut b, &mut ras);
        assert!(a.px == b.px);
    }
}
