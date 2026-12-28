//! Full-screen Wi-Fi setup drawn without the face: a scrolling network list and a one-row swipe
//! keyboard. The firmware feeds it gestures and button presses and acts on the returned [`Action`].

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use libm::{expf, fabsf, roundf, sqrtf};
use u8g2_fonts::types::{HorizontalAlignment as Ha, VerticalPosition as Vp};
use u8g2_fonts::{fonts, FontRenderer};

use crate::config::Rgb;
use crate::gesture::Ev;
use crate::raster::{Frame, Paint, Raster, Rows};
use crate::scroll::Scroll;
use crate::ui::{fit, rrect, text};

#[derive(Clone, Debug, PartialEq)]
pub struct Net {
    pub ssid: String,
    pub rssi: i8,
    pub secure: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    None,
    /// Leave the Wi-Fi screens.
    Home,
    Scan,
    Join { ssid: String, pass: String },
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    List,
    Keyboard,
}

const CHARS: &str = "abcdefghijklmnopqrstuvwxyz0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ !@#$%&*-_.,?/:;'\"()+=~^<>[]{}|\\`";
const SP: f32 = 46.0;
const ROW_H: f32 = 58.0;
const LIST_TOP: f32 = 104.0;
const LIST_BOT: f32 = 412.0;
const STRIP_Y: f32 = 280.0;
const TYPED_Y: f32 = 150.0;
const MAX_PASS: usize = 64;

const DIM: Rgb = Rgb(142, 142, 147);
const ROW: Rgb = Rgb(36, 36, 38);
const BLUE: Rgb = Rgb(10, 132, 255);
const WHITE: Rgb = Rgb::WHITE;

pub struct WifiUi {
    mode: Mode,
    nets: Vec<Net>,
    scanning: bool,
    scroll: Scroll,
    // keyboard
    target: String,
    typed: String,
    saved: Option<(String, String)>,
    kx: f32,
    kv: f32,
    k_drag: bool,
    dirty: bool,
    chars: Vec<char>,
}

impl Default for WifiUi {
    fn default() -> Self {
        Self::new()
    }
}

impl WifiUi {
    pub fn new() -> Self {
        Self {
            mode: Mode::List,
            nets: Vec::new(),
            scanning: false,
            scroll: Scroll::default(),
            target: String::new(),
            typed: String::new(),
            saved: None,
            kx: 0.0,
            kv: 0.0,
            k_drag: false,
            dirty: true,
            chars: CHARS.chars().collect(),
        }
    }

    /// Show the network list and ask for a fresh scan.
    pub fn open(&mut self) -> Action {
        self.mode = Mode::List;
        self.scanning = true;
        self.scroll = Scroll::default();
        self.dirty = true;
        Action::Scan
    }

    pub fn set_networks(&mut self, nets: Vec<Net>) {
        self.nets = nets;
        self.scanning = false;
        self.dirty = true;
    }

    /// The network the device already knows; picking it starts with its password filled in.
    pub fn set_saved(&mut self, ssid: &str, pass: &str) {
        self.saved = (!ssid.is_empty()).then(|| (ssid.to_string(), pass.to_string()));
    }

    pub fn in_keyboard(&self) -> bool {
        self.mode == Mode::Keyboard
    }

    /// Left button: keyboard → list, list → leave.
    pub fn back(&mut self) -> Action {
        self.dirty = true;
        match self.mode {
            Mode::Keyboard => {
                self.mode = Mode::List;
                Action::None
            }
            Mode::List => Action::Home,
        }
    }

    /// Right button: join with what's typed.
    pub fn confirm(&mut self) -> Action {
        match self.mode {
            Mode::Keyboard => Action::Join { ssid: self.target.clone(), pass: self.typed.clone() },
            Mode::List => Action::None,
        }
    }

    fn rows(&self) -> usize {
        self.nets.len() + 1 // last row: scan again
    }

    fn list_min(&self) -> f32 {
        -((self.rows() as f32 * ROW_H) - (LIST_BOT - LIST_TOP)).max(0.0)
    }

    pub fn on_event(&mut self, ev: Ev) -> Action {
        match self.mode {
            Mode::List => self.list_event(ev),
            Mode::Keyboard => self.kb_event(ev),
        }
    }

    fn list_event(&mut self, ev: Ev) -> Action {
        let min = self.list_min();
        self.dirty |= self.scroll.on_event(ev, min);
        match ev {
            Ev::Tap { y, .. } if (LIST_TOP..LIST_BOT).contains(&y) => {
                let i = ((y - LIST_TOP - self.scroll.y) / ROW_H) as usize;
                if i == self.nets.len() {
                    self.scanning = true;
                    self.dirty = true;
                    return Action::Scan;
                }
                if let Some(n) = self.nets.get(i) {
                    if !n.secure {
                        return Action::Join { ssid: n.ssid.clone(), pass: String::new() };
                    }
                    self.target = n.ssid.clone();
                    self.typed = match &self.saved {
                        Some((s, p)) if *s == n.ssid => p.clone(),
                        _ => String::new(),
                    };
                    self.kx = 0.0;
                    self.kv = 0.0;
                    self.mode = Mode::Keyboard;
                    self.dirty = true;
                }
            }
            _ => {}
        }
        Action::None
    }

    fn selected(&self) -> usize {
        (roundf(self.kx / SP).max(0.0) as usize).min(self.chars.len() - 1)
    }

    fn kb_event(&mut self, ev: Ev) -> Action {
        let typed_zone = |y: f32| y < TYPED_Y + 40.0;
        match ev {
            Ev::Drag { y0, dx, .. } if !typed_zone(y0) => {
                self.k_drag = true;
                self.kv = 0.0;
                let max = (self.chars.len() - 1) as f32 * SP;
                let k = if self.kx < 0.0 || self.kx > max { 0.4 } else { 1.0 };
                self.kx -= dx * k;
                self.dirty = true;
            }
            Ev::Release { vx, .. } if self.k_drag => {
                self.k_drag = false;
                self.kv = -vx * 1.15;
            }
            Ev::Tap { y, .. } if typed_zone(y) => {
                self.typed.pop();
                self.dirty = true;
            }
            Ev::HoldStart { y, .. } if typed_zone(y) => {
                self.typed.clear();
                self.dirty = true;
            }
            Ev::Tap { .. } => {
                if self.typed.chars().count() < MAX_PASS {
                    let c = self.chars[self.selected()];
                    self.typed.push(c);
                    self.dirty = true;
                }
            }
            _ => {}
        }
        Action::None
    }

    /// Advance scrolling physics.
    pub fn update(&mut self, dt: f32) {
        let dt = dt.clamp(0.0, 0.1);
        if self.mode == Mode::List {
            let min = self.list_min();
            self.dirty |= self.scroll.update(dt, min);
        }
        if self.mode == Mode::Keyboard && !self.k_drag {
            let max = (self.chars.len() - 1) as f32 * SP;
            let before = self.kx;
            // long glide when flung, then snap to the nearest character
            self.kx += self.kv * dt;
            self.kv *= expf(-dt * 1.1);
            if self.kx < 0.0 || self.kx > max {
                self.kv *= expf(-dt * 12.0);
            }
            if fabsf(self.kv) < 220.0 {
                self.kv = 0.0;
                let target = (roundf(self.kx / SP) * SP).clamp(0.0, max);
                self.kx += (target - self.kx) * (1.0 - expf(-dt * 16.0));
                if fabsf(target - self.kx) < 0.3 {
                    self.kx = target;
                }
            }
            if fabsf(self.kx - before) > 0.2 {
                self.dirty = true;
            }
        }
    }

    /// Redraw the whole screen when something changed.
    pub fn render(&mut self, f: &mut Frame, ras: &mut Raster) -> Rows {
        if !self.dirty {
            return None;
        }
        self.dirty = false;
        f.clear(Rgb::BLACK);
        let c = f.w as f32 / 2.0;
        match self.mode {
            Mode::List => self.draw_list(f, ras, c),
            Mode::Keyboard => self.draw_keyboard(f, ras, c),
        }
        Some((0, f.h - 1))
    }

    fn draw_list(&self, f: &mut Frame, ras: &mut Raster, c: f32) {
        let title = FontRenderer::new::<fonts::u8g2_font_helvB18_tf>();
        let row = FontRenderer::new::<fonts::u8g2_font_helvR14_tf>().with_ignore_unknown_chars(true);
        let small = FontRenderer::new::<fonts::u8g2_font_helvR10_tf>();
        for i in 0..self.rows() {
            let top = LIST_TOP + self.scroll.y + i as f32 * ROW_H;
            let cy = top + ROW_H / 2.0;
            if cy < LIST_TOP - ROW_H / 2.0 || cy > LIST_BOT + ROW_H / 2.0 {
                continue;
            }
            // fade rows as they slide under the title or off the bottom of the round screen
            let a = ((cy - (LIST_TOP - 10.0)) / 30.0).min((LIST_BOT + 10.0 - cy) / 30.0).clamp(0.0, 1.0);
            if a <= 0.02 {
                continue;
            }
            let half = (sqrtf((c * c - (cy - c) * (cy - c)).max(0.0)) - 26.0).min(170.0);
            let (x0, w, h) = (c - half, half * 2.0, ROW_H - 8.0);
            ras.fill(f, &rrect(x0, cy - h / 2.0, w, h, 12.0), Paint::Over(ROW, a));
            if i == self.nets.len() {
                let label = if self.scanning { "Scanning..." } else { "Scan again" };
                text(f, &row, label, c, cy, Vp::Center, Ha::Center, BLUE, a);
                continue;
            }
            let n = &self.nets[i];
            let name = fit(&row, &n.ssid, w - 74.0);
            text(f, &row, &name, x0 + 16.0, cy, Vp::Center, Ha::Left, WHITE, a);
            signal(f, ras, x0 + w - 30.0, cy + 8.0, bars(n.rssi), a);
            if n.secure {
                lock(f, ras, x0 + w - 50.0, cy + 1.0, a);
            }
        }
        // title band drawn over scrolled rows
        ras.fill(f, &rrect(0.0, 0.0, f.w as f32, LIST_TOP - 6.0, 1.0), Paint::Over(Rgb::BLACK, 1.0));
        text(f, &title, "Wi-Fi", c, 62.0, Vp::Center, Ha::Center, WHITE, 1.0);
        let sub = if self.scanning && self.nets.is_empty() { "Looking for networks..." } else { "Choose a network" };
        text(f, &small, sub, c, 86.0, Vp::Center, Ha::Center, DIM, 1.0);
        text(f, &small, "< back", c, 440.0, Vp::Center, Ha::Center, DIM, 1.0);
    }

    fn draw_keyboard(&self, f: &mut Frame, ras: &mut Raster, c: f32) {
        let small = FontRenderer::new::<fonts::u8g2_font_helvR12_tf>().with_ignore_unknown_chars(true);
        let typed = FontRenderer::new::<fonts::u8g2_font_helvR18_tf>().with_ignore_unknown_chars(true);
        let big = FontRenderer::new::<fonts::u8g2_font_helvB24_tf>().with_ignore_unknown_chars(true);
        let side = FontRenderer::new::<fonts::u8g2_font_helvR18_tf>().with_ignore_unknown_chars(true);
        let tiny = FontRenderer::new::<fonts::u8g2_font_helvR10_tf>();

        let name = fit(&small, &self.target, 300.0);
        text(f, &small, &name, c, 66.0, Vp::Center, Ha::Center, DIM, 1.0);
        text(f, &tiny, "Password", c, 92.0, Vp::Center, Ha::Center, DIM, 1.0);

        // typed text field: tap deletes the last character, hold clears
        ras.fill(f, &rrect(c - 170.0, TYPED_Y - 26.0, 340.0, 52.0, 14.0), Paint::Over(ROW, 1.0));
        let shown = if self.typed.is_empty() { String::new() } else { tail_fit(&typed, &self.typed, 300.0) };
        text(f, &typed, &shown, c, TYPED_Y, Vp::Center, Ha::Center, WHITE, 1.0);
        let caret_x = c + typed.get_rendered_dimensions(shown.as_str(), embedded_graphics_core::geometry::Point::zero(), Vp::Baseline)
            .map(|d| d.advance.x as f32 / 2.0)
            .unwrap_or(0.0)
            + 2.0;
        ras.fill(f, &rrect(caret_x, TYPED_Y - 13.0, 2.0, 26.0, 1.0), Paint::Over(BLUE, 1.0));
        text(f, &tiny, "tap to delete  -  hold to clear", c, TYPED_Y + 42.0, Vp::Center, Ha::Center, DIM, 1.0);

        // character strip: the centred one is selected
        ras.fill(f, &crate::ui::disc(c, STRIP_Y, 30.0), Paint::Over(BLUE, 1.0));
        let sel = self.selected();
        for (i, ch) in self.chars.iter().enumerate() {
            let x = c + i as f32 * SP - self.kx;
            let d = fabsf(x - c);
            if d > 220.0 {
                continue;
            }
            let a = (1.0 - d / 230.0).clamp(0.0, 1.0);
            let label = if *ch == ' ' { "spc".to_string() } else { ch.to_string() };
            if i == sel && d < SP / 2.0 {
                let font = if *ch == ' ' { &small } else { &big };
                text(f, font, &label, x, STRIP_Y, Vp::Center, Ha::Center, WHITE, 1.0);
            } else {
                let font = if *ch == ' ' { &tiny } else { &side };
                text(f, font, &label, x, STRIP_Y, Vp::Center, Ha::Center, WHITE, a * 0.8);
            }
        }
        text(f, &tiny, "swipe to pick  -  tap to type", c, STRIP_Y + 52.0, Vp::Center, Ha::Center, DIM, 1.0);
        text(f, &small, "< cancel", c - 70.0, 410.0, Vp::Center, Ha::Center, DIM, 1.0);
        text(f, &small, "join >", c + 70.0, 410.0, Vp::Center, Ha::Center, BLUE, 1.0);
    }
}

/// Signal bars 0..=3 from RSSI.
pub fn bars(rssi: i8) -> u8 {
    match rssi {
        r if r > -60 => 3,
        r if r > -72 => 2,
        _ => 1,
    }
}

fn signal(f: &mut Frame, ras: &mut Raster, x: f32, base: f32, n: u8, a: f32) {
    for i in 0..3u8 {
        let h = 6.0 + 5.0 * i as f32;
        let col = if i < n { WHITE } else { Rgb(72, 72, 74) };
        ras.fill(f, &rrect(x + i as f32 * 7.0, base - h, 4.5, h, 1.5), Paint::Over(col, a));
    }
}

fn lock(f: &mut Frame, ras: &mut Raster, x: f32, cy: f32, a: f32) {
    ras.fill(f, &rrect(x - 6.0, cy - 1.0, 12.0, 9.0, 2.0), Paint::Over(DIM, a));
    // shackle: outer arch minus inner arch
    ras.fill(f, &rrect(x - 4.5, cy - 9.0, 9.0, 12.0, 4.5), Paint::Over(DIM, a));
    ras.fill(f, &rrect(x - 2.5, cy - 7.0, 5.0, 8.0, 2.5), Paint::Over(ROW, a));
}

/// Keep the end of `s` visible within `max_w`, prefixing "..." when cut.
fn tail_fit(font: &FontRenderer, s: &str, max_w: f32) -> String {
    let w = |t: &str| {
        font.get_rendered_dimensions(t, embedded_graphics_core::geometry::Point::zero(), Vp::Baseline)
            .map(|d| d.advance.x as f32)
            .unwrap_or(0.0)
    };
    if w(s) <= max_w {
        return s.to_string();
    }
    let chars: Vec<char> = s.chars().collect();
    for start in 1..chars.len() {
        let mut t = String::from("...");
        t.extend(&chars[start..]);
        if w(&t) <= max_w {
            return t;
        }
    }
    String::from("...")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nets() -> Vec<Net> {
        vec![
            Net { ssid: "Home".into(), rssi: -50, secure: true },
            Net { ssid: "Cafe".into(), rssi: -70, secure: false },
        ]
    }

    #[test]
    fn pick_network_type_and_join() {
        let mut ui = WifiUi::new();
        assert_eq!(ui.open(), Action::Scan);
        ui.set_networks(nets());
        // open network joins straight away
        let a = ui.on_event(Ev::Tap { x: 233.0, y: LIST_TOP + ROW_H * 1.5 });
        assert_eq!(a, Action::Join { ssid: "Cafe".into(), pass: String::new() });
        // secure one opens the keyboard
        ui.on_event(Ev::Tap { x: 233.0, y: LIST_TOP + ROW_H * 0.5 });
        assert!(ui.in_keyboard());
        ui.on_event(Ev::Tap { x: 233.0, y: STRIP_Y }); // 'a'
        ui.kx = SP; // 'b'
        ui.on_event(Ev::Tap { x: 233.0, y: STRIP_Y });
        ui.on_event(Ev::Tap { x: 233.0, y: STRIP_Y });
        ui.on_event(Ev::Tap { x: 233.0, y: TYPED_Y }); // delete one
        assert_eq!(ui.confirm(), Action::Join { ssid: "Home".into(), pass: "ab".into() });
        ui.on_event(Ev::HoldStart { x: 233.0, y: TYPED_Y });
        assert_eq!(ui.confirm(), Action::Join { ssid: "Home".into(), pass: String::new() });
        assert_eq!(ui.back(), Action::None);
        assert_eq!(ui.back(), Action::Home);
    }

    #[test]
    fn saved_network_prefills_password() {
        let mut ui = WifiUi::new();
        ui.set_saved("Home", "hunter22");
        ui.set_networks(nets());
        ui.on_event(Ev::Tap { x: 233.0, y: LIST_TOP + ROW_H * 0.5 });
        assert_eq!(ui.confirm(), Action::Join { ssid: "Home".into(), pass: "hunter22".into() });
    }

    #[test]
    fn fling_glides_then_snaps() {
        let mut ui = WifiUi::new();
        ui.set_networks(nets());
        ui.on_event(Ev::Tap { x: 233.0, y: LIST_TOP + ROW_H * 0.5 });
        ui.on_event(Ev::Drag { x0: 300.0, y0: STRIP_Y, dx: -20.0, dy: 0.0 });
        ui.on_event(Ev::Release { vx: -1500.0, vy: 0.0 });
        for _ in 0..300 {
            ui.update(1.0 / 60.0);
        }
        assert!(ui.kx > 10.0 * SP, "glided only to {}", ui.kx);
        assert!(fabsf(ui.kx / SP - roundf(ui.kx / SP)) < 0.01, "not snapped: {}", ui.kx);
        let mut f = Frame::new(466, 466);
        assert!(ui.render(&mut f, &mut Raster::new()).is_some());
    }
}
