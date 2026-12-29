//! Full-screen cards that follow the finger sideways, one to a page, used for the notes and reminders.
//! A card with more text than fits scrolls up and down.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use libm::{expf, fabsf, roundf};
use u8g2_fonts::types::{HorizontalAlignment as Ha, VerticalPosition as Vp};
use u8g2_fonts::{fonts, FontRenderer};

use crate::config::Rgb;
use crate::face::circ;
use crate::gesture::Ev;
use crate::lists::Row;
use crate::planner::Key;
use crate::raster::{clip_convex, Frame, Paint, Raster, Rows};
use crate::scroll::Scroll;
use crate::ui::{capsule, fit, rrect, text, wrap};

const DIM: Rgb = Rgb(142, 142, 147);
const CARD: Rgb = Rgb(36, 36, 38);

const PAGE_W: f32 = 466.0;
const TOP: f32 = 98.0;
const CARD_W: f32 = 330.0;
const CARD_H: f32 = 264.0;
const PAD: f32 = 16.0;
const LINE: f32 = 29.0;
const SUB_LINE: f32 = 24.0;
/// Height of the text a card shows at once.
const INNER: f32 = CARD_H - 2.0 * PAD;
/// Width of the remove button at the right of each card.
const REMOVE_W: f32 = 72.0;
const TEXT_W: f32 = CARD_W - PAD - 4.0 - REMOVE_W;
const DOTS_Y: f32 = 388.0;
/// With more pages than this, a count stands in for the dots.
const MAX_DOTS: usize = 9;
/// Rows that move with the pages.
const BAND: (usize, usize) = ((TOP - PAD) as usize, DOTS_Y as usize + 8);
/// Finger speed (px/s) that turns the page however far it was dragged.
const FLICK: f32 = 250.0;

struct Card {
    lines: Vec<String>,
    sub: String,
    /// Height of the text.
    body: f32,
}

#[derive(Default)]
pub struct PagerUi {
    title: &'static str,
    empty: [&'static str; 2],
    rows: Vec<Row>,
    cards: Vec<Card>,
    /// The page being shown or settled on, and how far the pages are scrolled in pixels.
    page: usize,
    x: f32,
    drag: bool,
    /// Whether the drag under way scrolls the card instead of turning the page.
    vertical: Option<bool>,
    /// How far the card on `scroll_page` is scrolled; the others are at their top.
    scroll: Scroll,
    scroll_page: usize,
    dirty: bool,
    /// The title and footer need drawing too.
    full: bool,
}

fn row_font() -> FontRenderer {
    FontRenderer::new::<fonts::u8g2_font_helvR18_tf>().with_ignore_unknown_chars(true)
}

fn sub_font() -> FontRenderer {
    FontRenderer::new::<fonts::u8g2_font_helvR14_tf>().with_ignore_unknown_chars(true)
}

impl PagerUi {
    pub fn new() -> Self {
        Self::default()
    }

    /// Show the cards from the first one. `empty` is what it says without any.
    pub fn open(&mut self, title: &'static str, empty: [&'static str; 2]) {
        *self = Self { title, empty, dirty: true, full: true, ..Self::default() };
    }

    pub fn set_rows(&mut self, rows: Vec<Row>) {
        if rows == self.rows {
            return;
        }
        let font = row_font();
        self.cards = rows
            .iter()
            .map(|r| {
                let sub = if r.sub.is_empty() { String::new() } else { fit(&sub_font(), &r.sub, TEXT_W) };
                let lines = wrap(&font, &r.text, TEXT_W);
                let body = lines.len() as f32 * LINE + if sub.is_empty() { 0.0 } else { SUB_LINE };
                Card { lines, sub, body }
            })
            .collect();
        // another card may have moved onto the scrolled page
        if rows.get(self.scroll_page).map(|r| r.key) != self.rows.get(self.scroll_page).map(|r| r.key) {
            self.scroll = Scroll::default();
        }
        self.rows = rows;
        self.page = self.page.min(self.last());
        self.dirty = true;
    }

    fn last(&self) -> usize {
        self.rows.len().saturating_sub(1)
    }

    /// The furthest the scrolled card goes.
    fn min(&self) -> f32 {
        -self.cards.get(self.scroll_page).map_or(0.0, |c| c.body - INNER).max(0.0)
    }

    /// Follows swipes, and returns the row whose remove button was tapped.
    pub fn on_event(&mut self, ev: Ev) -> Option<Key> {
        let min = self.min();
        match ev {
            // a drag keeps the direction it set off in
            Ev::Drag { dx, dy, .. } if *self.vertical.get_or_insert(fabsf(dy) > fabsf(dx) && self.scroll_page == self.page && min < 0.0) => {
                self.dirty |= self.scroll.on_event(ev, min);
            }
            Ev::Release { .. } if self.vertical.take() == Some(true) => {
                self.scroll.on_event(ev, min);
            }
            Ev::Drag { dx, .. } => {
                self.drag = true;
                let past_end = self.x < 0.0 || self.x > self.last() as f32 * PAGE_W;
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
                self.page = to.min(self.last());
            }
            Ev::Tap { x, y } if (TOP..TOP + CARD_H).contains(&y) && x >= 233.0 + CARD_W / 2.0 - REMOVE_W => {
                return self.rows.get(self.page).map(|r| r.key);
            }
            _ => {}
        }
        None
    }

    /// Settle on the page after a swipe.
    pub fn update(&mut self, dt: f32) {
        let dt = dt.clamp(0.0, 0.1);
        let to = self.page as f32 * PAGE_W;
        if !self.drag && self.x != to {
            self.x += (to - self.x) * (1.0 - expf(-dt * 14.0));
            if fabsf(to - self.x) < 1.0 {
                self.x = to;
            }
            self.dirty = true;
        }
        // the card that was left goes back to its top once it is out of sight
        if self.x == to && self.scroll_page != self.page {
            self.scroll = Scroll::default();
            self.scroll_page = self.page;
        }
        let min = self.min();
        self.dirty |= self.scroll.update(dt, min);
    }

    pub fn render(&mut self, f: &mut Frame, ras: &mut Raster) -> Rows {
        if !self.dirty {
            return None;
        }
        self.dirty = false;
        let full = core::mem::take(&mut self.full);
        let c = f.w as f32 / 2.0;
        let small = FontRenderer::new::<fonts::u8g2_font_helvR10_tf>();
        if full {
            f.clear(Rgb::BLACK);
            let title = FontRenderer::new::<fonts::u8g2_font_helvB18_tf>();
            text(f, &title, self.title, c, 62.0, Vp::Center, Ha::Center, Rgb::WHITE, 1.0);
            text(f, &small, "< back", c, 424.0, Vp::Center, Ha::Center, DIM, 1.0);
        } else {
            f.px[BAND.0 * f.w..(BAND.1 + 1) * f.w].fill([0; 3]);
        }
        let (row, sub) = (row_font(), sub_font());
        for (page, (card, r)) in self.cards.iter().zip(&self.rows).enumerate() {
            let pc = c + roundf(page as f32 * PAGE_W - self.x);
            if fabsf(pc - c) >= PAGE_W {
                continue;
            }
            let (left, right, bottom) = (pc - CARD_W / 2.0, pc + CARD_W / 2.0, TOP + CARD_H);
            let shape = rrect(left, TOP, CARD_W, CARD_H, 28.0);
            let strip = |y0: f32, y1: f32| [(left, y0), (right, y0), (right, y1), (left, y1)];
            ras.fill(f, &clip_convex(&shape, &strip(TOP + PAD, bottom - PAD)), Paint::Over(CARD, 1.0));
            let scrolled = if page == self.scroll_page { roundf(self.scroll.y) } else { 0.0 };
            let mut y = TOP + scrolled + if card.body > INNER { PAD } else { (CARD_H - card.body) / 2.0 };
            // text whose middle is inside the card, with what sticks out covered by the card's ends
            let inside = |y: f32| (TOP + 2.0..bottom - 2.0).contains(&y);
            for l in &card.lines {
                if inside(y + LINE / 2.0) {
                    text(f, &row, l, left + PAD + 4.0, y + LINE / 2.0, Vp::Center, Ha::Left, Rgb::WHITE, 1.0);
                }
                y += LINE;
            }
            if inside(y + SUB_LINE / 2.0) {
                text(f, &sub, &card.sub, left + PAD + 4.0, y + SUB_LINE / 2.0, Vp::Center, Ha::Left, r.tint, 1.0);
            }
            for (y0, y1) in [(TOP - PAD, TOP), (bottom, bottom + PAD)] {
                ras.fill(f, &strip(y0, y1), Paint::Over(Rgb::BLACK, 1.0));
            }
            for (y0, y1) in [(TOP, TOP + PAD), (bottom - PAD, bottom)] {
                ras.fill(f, &strip(y0, y1), Paint::Over(Rgb::BLACK, 1.0));
                ras.fill(f, &clip_convex(&shape, &strip(y0, y1)), Paint::Over(CARD, 1.0));
            }
            let (x, y) = (left + CARD_W - REMOVE_W / 2.0, TOP + CARD_H / 2.0);
            for d in [-8.0, 8.0] {
                ras.fill(f, &capsule((x - 8.0, y - d), (x + 8.0, y + d), 3.0), Paint::Over(DIM, 1.0));
            }
        }
        let n = self.rows.len();
        let shown = roundf(self.x / PAGE_W).clamp(0.0, self.last() as f32) as usize;
        if n == 0 {
            for (i, l) in self.empty.iter().enumerate() {
                text(f, &row, l, c, 220.0 + 26.0 * i as f32, Vp::Center, Ha::Center, DIM, 1.0);
            }
        } else if n > MAX_DOTS {
            text(f, &small, &format!("{} of {n}", shown + 1), c, DOTS_Y, Vp::Center, Ha::Center, DIM, 1.0);
        } else if n > 1 {
            for i in 0..n {
                let x = c + (i as f32 - (n - 1) as f32 / 2.0) * 20.0;
                let col = if i == shown { Rgb::WHITE } else { Rgb(72, 72, 74) };
                ras.fill(f, &circ(x, DOTS_Y, 4.5, 24), Paint::Over(col, 1.0));
            }
        }
        Some(if full { (0, f.h - 1) } else { BAND })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(n: u32) -> Vec<Row> {
        (0..n).map(|i| Row { key: Key::Note(i), text: "Buy oat milk, eggs and a very large bag of coffee beans".into(), sub: String::new(), tint: DIM }).collect()
    }

    fn pager(n: u32) -> PagerUi {
        let mut p = PagerUi::new();
        p.open("Notes", ["", ""]);
        p.set_rows(rows(n));
        p
    }

    fn swipe(p: &mut PagerUi, dx: f32, vx: f32) {
        p.on_event(Ev::Drag { x0: 233.0, y0: 233.0, dx, dy: 0.0 });
        p.on_event(Ev::Release { vx, vy: 0.0 });
        for _ in 0..60 {
            p.update(1.0 / 30.0);
        }
    }

    #[test]
    fn pages_follow_the_finger_and_settle() {
        let mut p = pager(3);
        p.on_event(Ev::Drag { x0: 233.0, y0: 233.0, dx: -80.0, dy: 0.0 });
        assert_eq!(p.x, 80.0);
        swipe(&mut p, 0.0, 0.0);
        assert_eq!((p.page, p.x), (0, 0.0));
        swipe(&mut p, -300.0, 0.0);
        assert_eq!((p.page, p.x), (1, PAGE_W));
        for _ in 0..4 {
            swipe(&mut p, -40.0, -900.0);
        }
        assert_eq!((p.page, p.x), (2, 2.0 * PAGE_W));
        swipe(&mut p, 40.0, 900.0);
        assert_eq!(p.page, 1);
    }

    #[test]
    fn the_remove_button_removes_the_card_shown() {
        let mut p = pager(3);
        let y = TOP + CARD_H / 2.0;
        assert_eq!(p.on_event(Ev::Tap { x: 150.0, y }), None);
        assert_eq!(p.on_event(Ev::Tap { x: 370.0, y: 40.0 }), None);
        assert_eq!(p.on_event(Ev::Tap { x: 370.0, y }), Some(Key::Note(0)));
        swipe(&mut p, -40.0, -900.0);
        swipe(&mut p, -40.0, -900.0);
        assert_eq!(p.on_event(Ev::Tap { x: 370.0, y }), Some(Key::Note(2)));
        // the last card goes, so the one before it is shown
        p.set_rows(rows(2));
        for _ in 0..60 {
            p.update(1.0 / 30.0);
        }
        assert_eq!((p.page, p.x), (1, PAGE_W));
        assert_eq!(p.on_event(Ev::Tap { x: 370.0, y }), Some(Key::Note(1)));
        p.set_rows(Vec::new());
        assert_eq!(p.on_event(Ev::Tap { x: 370.0, y }), None);
    }

    #[test]
    fn long_text_scrolls_inside_the_card() {
        let mut p = PagerUi::new();
        p.open("Notes", ["", ""]);
        let long = Row { key: Key::Reminder(1), text: "Wonderfully wide words ".repeat(8), sub: "Today 5:30 PM".into(), tint: DIM };
        p.set_rows(alloc::vec![long, rows(1).remove(0)]);
        let min = p.min();
        assert!(min < 0.0);
        // up and down scrolls the card and leaves the page alone
        p.on_event(Ev::Drag { x0: 200.0, y0: 300.0, dx: 6.0, dy: -100.0 });
        p.on_event(Ev::Drag { x0: 200.0, y0: 300.0, dx: -30.0, dy: -20.0 });
        assert_eq!((p.x, p.scroll.y), (0.0, -120.0));
        let (mut f, mut ras) = (Frame::new(466, 466), Raster::new());
        p.render(&mut f, &mut ras);
        for y in [TOP as usize - 1, (TOP + CARD_H) as usize] {
            assert!(f.px[y * 466..(y + 1) * 466].iter().all(|px| *px == [0; 3]), "text outside the card at row {y}");
        }
        p.on_event(Ev::Release { vx: 0.0, vy: -4000.0 });
        for _ in 0..200 {
            p.update(1.0 / 30.0);
        }
        assert!(fabsf(p.scroll.y - min) < 1.0, "settled at {}", p.scroll.y);
        // sideways still turns the page, and the card left behind goes back to its top
        swipe(&mut p, -40.0, -900.0);
        assert_eq!((p.page, p.scroll.y, p.min()), (1, 0.0, 0.0));
        p.on_event(Ev::Drag { x0: 200.0, y0: 300.0, dx: 0.0, dy: -100.0 });
        assert_eq!(p.scroll.y, 0.0);
    }

    #[test]
    fn partial_redraws_match_full_ones() {
        for n in [0, 3, 12] {
            let (mut a, mut b, mut ras) = (Frame::new(466, 466), Frame::new(466, 466), Raster::new());
            let drag = Ev::Drag { x0: 233.0, y0: 233.0, dx: -150.0, dy: 0.0 };
            let mut p = pager(n);
            assert_eq!(p.render(&mut a, &mut ras), Some((0, 465)));
            assert_eq!(p.render(&mut a, &mut ras), None);
            p.on_event(drag);
            assert_eq!(p.render(&mut a, &mut ras), Some(BAND));
            let mut p = pager(n);
            p.on_event(drag);
            p.render(&mut b, &mut ras);
            assert!(a.px == b.px);
        }
    }
}
