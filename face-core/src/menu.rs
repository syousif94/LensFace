//! Full-screen menu drawn without the face: pages that follow the finger sideways, two large buttons
//! on each, with the device read-outs on the last one.

use alloc::string::String;
use libm::{expf, fabsf, roundf};
use u8g2_fonts::types::{HorizontalAlignment as Ha, VerticalPosition as Vp};
use u8g2_fonts::{fonts, FontRenderer};

use crate::config::Rgb;
use crate::face::circ;
use crate::gesture::Ev;
use crate::raster::{Frame, Paint, Raster, Rows};
use crate::ui::{rrect, text};

const DIM: Rgb = Rgb(142, 142, 147);
const TILE: Rgb = Rgb(36, 36, 38);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MenuItem {
    Scripts,
    History,
    Wifi,
    Background,
    Hud,
    Update,
    Restart,
}

const BUTTONS: [&[MenuItem]; 4] = [&[MenuItem::Scripts, MenuItem::History], &[MenuItem::Wifi, MenuItem::Background], &[MenuItem::Hud, MenuItem::Update], &[MenuItem::Restart]];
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

/// Background choices, in the order the menu cycles through them.
const BACKGROUNDS: [(&str, &str); 7] = [
    ("Black", "#000000"),
    ("Orange", "#ff9500"),
    ("Blue", "#0000ff"),
    ("Purple", "#371a94"),
    ("Green", "#0b7a3b"),
    ("Red", "#c81e1e"),
    ("Pink", "#e0407f"),
];

fn background_index(c: Rgb) -> Option<usize> {
    BACKGROUNDS.iter().position(|(_, hex)| Rgb::parse(hex, Rgb::BLACK) == c)
}

/// The `cBg` value after `current`; a custom colour goes to the first choice.
pub fn next_background(current: Rgb) -> &'static str {
    BACKGROUNDS[background_index(current).map_or(0, |i| (i + 1) % BACKGROUNDS.len())].1
}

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
        Self { hud_on: false, bg: Rgb::BLACK, info: MenuInfo::default(), page: 0, x: 0.0, drag: false, dirty: true, full: true }
    }

    /// Start at the first page.
    pub fn open(&mut self, hud_on: bool, bg: Rgb) {
        self.page = 0;
        self.x = 0.0;
        self.refresh(hud_on, bg);
    }

    /// Redraw with these settings, staying on the current page.
    pub fn refresh(&mut self, hud_on: bool, bg: Rgb) {
        self.hud_on = hud_on;
        self.bg = bg;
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

    /// Follows swipes, and returns the button that was tapped.
    pub fn on_event(&mut self, ev: Ev) -> Option<MenuItem> {
        match ev {
            Ev::Drag { dx, .. } => {
                self.drag = true;
                let past_end = self.x < 0.0 || self.x > LAST as f32 * PAGE_W;
                self.x -= dx * if past_end { 0.35 } else { 1.0 };
                self.dirty = true;
            }
            Ev::Release { vx, .. } => {
                self.drag = false;
                let to = if vx < -FLICK {
                    self.page + 1
                } else if vx > FLICK {
                    self.page.saturating_sub(1)
                } else {
                    roundf(self.x / PAGE_W).max(0.0) as usize
                };
                self.page = to.min(LAST);
            }
            Ev::Tap { y, .. } if y >= TOP => return BUTTONS.get(self.page)?.get(((y - TOP) / PITCH) as usize).copied(),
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

    fn draw_button(&self, f: &mut Frame, ras: &mut Raster, item: MenuItem, c: f32, top: f32) {
        let label_font = FontRenderer::new::<fonts::u8g2_font_helvB24_tf>();
        let value_font = FontRenderer::new::<fonts::u8g2_font_helvR14_tf>().with_ignore_unknown_chars(true);
        ras.fill(f, &rrect(c - TILE_W / 2.0, top, TILE_W, TILE_H, 28.0), Paint::Over(TILE, 1.0));
        let (label, value) = match item {
            MenuItem::Scripts => ("Scripts", self.info.scripts.as_str()),
            MenuItem::History => ("History", self.info.history.as_str()),
            MenuItem::Wifi => ("Wi-Fi", self.info.ip.as_str()),
            MenuItem::Background => ("Background", background_index(self.bg).map_or("Custom", |i| BACKGROUNDS[i].0)),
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
    fn backgrounds_cycle_through_every_choice() {
        let mut c = Rgb(1, 2, 3);
        for (_, hex) in BACKGROUNDS {
            assert_eq!(next_background(c), hex);
            c = Rgb::parse(hex, Rgb(1, 2, 3));
        }
        assert_eq!(next_background(c), BACKGROUNDS[0].1);
    }

    #[test]
    fn taps_hit_the_buttons_of_each_page() {
        let mut m = Menu::new();
        for items in BUTTONS {
            for (i, item) in items.iter().enumerate() {
                assert_eq!(m.on_event(Ev::Tap { x: 233.0, y: TOP + PITCH * i as f32 + TILE_H / 2.0 }), Some(*item));
            }
            assert_eq!(m.on_event(Ev::Tap { x: 233.0, y: 424.0 }), None);
            swipe(&mut m, -300.0, 0.0);
        }
        assert_eq!(m.on_event(Ev::Tap { x: 233.0, y: TOP + 10.0 }), None);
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
        m.refresh(false, Rgb::BLACK);
        m.render(&mut b, &mut ras);
        assert!(a.px == b.px);
    }
}
