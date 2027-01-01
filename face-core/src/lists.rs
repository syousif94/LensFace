//! Full-screen scrolling list of cards, used for the timers.

use alloc::string::String;
use alloc::vec::Vec;
use u8g2_fonts::types::{HorizontalAlignment as Ha, VerticalPosition as Vp};
use u8g2_fonts::{fonts, FontRenderer};

use crate::config::Rgb;
use crate::gesture::Ev;
use crate::planner::Key;
use crate::raster::{Frame, Paint, Raster, Rows};
use crate::scroll::Scroll;
use crate::ui::{capsule, fit, rrect, text, wrap};

const DIM: Rgb = Rgb(142, 142, 147);
const CARD: Rgb = Rgb(36, 36, 38);

const TOP: f32 = 96.0;
const BOTTOM: f32 = 420.0;
const CARD_W: f32 = 330.0;
const GAP: f32 = 8.0;
const PAD: f32 = 16.0;
const LINE: f32 = 23.0;
const BIG_LINE: f32 = 34.0;
const SUB_LINE: f32 = 22.0;
/// Width of the remove button at the right of each card.
const REMOVE_W: f32 = 72.0;
const TEXT_W: f32 = CARD_W - PAD - 4.0 - REMOVE_W;

/// What a tap on a card does.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Cards {
    /// A cross at the right removes the row.
    #[default]
    Remove,
    /// The whole card picks the row; a chevron at the right says so.
    Pick,
    /// Nothing: the cards are only read, and their text has the whole width.
    Read,
}

impl Cards {
    fn text_w(self) -> f32 {
        if self == Cards::Read { CARD_W - 2.0 * (PAD + 4.0) } else { TEXT_W }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub key: Key,
    pub text: String,
    /// Smaller line below, in `tint`; may be empty.
    pub sub: String,
    pub tint: Rgb,
}

struct Card {
    lines: Vec<String>,
    sub: String,
    top: f32,
    h: f32,
}

#[derive(Default)]
pub struct ListUi {
    title: &'static str,
    empty: [&'static str; 2],
    big: bool,
    kind: Cards,
    rows: Vec<Row>,
    cards: Vec<Card>,
    scroll: Scroll,
    dirty: bool,
    /// The title and footer need drawing too.
    full: bool,
}

fn row_font() -> FontRenderer {
    FontRenderer::new::<fonts::u8g2_font_helvR14_tf>().with_ignore_unknown_chars(true)
}

fn sub_font() -> FontRenderer {
    FontRenderer::new::<fonts::u8g2_font_helvR12_tf>().with_ignore_unknown_chars(true)
}

impl ListUi {
    pub fn new() -> Self {
        Self::default()
    }

    /// Show a list from its top. `empty` is what it says without rows, and `big` suits short text.
    pub fn open(&mut self, title: &'static str, empty: [&'static str; 2], big: bool) {
        *self = Self { title, empty, big, dirty: true, full: true, ..Self::default() };
    }

    /// As [`open`](Self::open), with cards that are picked or only read.
    pub fn open_as(&mut self, title: &'static str, empty: [&'static str; 2], kind: Cards) {
        *self = Self { title, empty, kind, dirty: true, full: true, ..Self::default() };
    }

    /// Scroll to the last card, as for a conversation.
    pub fn to_end(&mut self) {
        self.scroll.y = self.min();
        self.dirty = true;
    }

    pub fn set_rows(&mut self, rows: Vec<Row>) {
        if rows == self.rows {
            return;
        }
        let mut top = 0.0;
        self.cards.clear();
        for r in &rows {
            let lines = if self.big { alloc::vec![r.text.clone()] } else { wrap(&row_font(), &r.text, self.kind.text_w()) };
            let sub = if r.sub.is_empty() { String::new() } else { fit(&sub_font(), &r.sub, self.kind.text_w()) };
            let body = lines.len() as f32 * if self.big { BIG_LINE } else { LINE } + if sub.is_empty() { 0.0 } else { SUB_LINE };
            let h = (body + 2.0 * PAD).max(72.0);
            self.cards.push(Card { lines, sub, top, h });
            top += h + GAP;
        }
        self.rows = rows;
        self.dirty = true;
    }

    fn min(&self) -> f32 {
        let end = self.cards.last().map_or(0.0, |c| c.top + c.h);
        -(end - (BOTTOM - TOP)).max(0.0)
    }

    /// Scrolls, and returns the row whose remove button was tapped, or the row that was picked.
    pub fn on_event(&mut self, ev: Ev) -> Option<Key> {
        let min = self.min();
        self.dirty |= self.scroll.on_event(ev, min);
        let Ev::Tap { x, y } = ev else { return None };
        let aside = match self.kind {
            Cards::Remove => x < 233.0 + CARD_W / 2.0 - REMOVE_W,
            Cards::Pick => false,
            Cards::Read => true,
        };
        if !(TOP..BOTTOM).contains(&y) || aside {
            return None;
        }
        let y = y - TOP - self.scroll.y;
        self.cards.iter().position(|c| (c.top..c.top + c.h).contains(&y)).map(|i| self.rows[i].key)
    }

    pub fn update(&mut self, dt: f32) {
        let min = self.min();
        self.dirty |= self.scroll.update(dt.clamp(0.0, 0.1), min);
    }

    pub fn render(&mut self, f: &mut Frame, ras: &mut Raster) -> Rows {
        if !self.dirty {
            return None;
        }
        self.dirty = false;
        f.clear(Rgb::BLACK);
        let c = f.w as f32 / 2.0;
        let (row, sub) = (row_font(), sub_font());
        let big = FontRenderer::new::<fonts::u8g2_font_helvB24_tf>();
        let title = FontRenderer::new::<fonts::u8g2_font_helvB18_tf>();
        let small = FontRenderer::new::<fonts::u8g2_font_helvR10_tf>();
        let left = c - CARD_W / 2.0;
        for (card, r) in self.cards.iter().zip(&self.rows) {
            let top = libm::roundf(TOP + self.scroll.y + card.top);
            if top + card.h < TOP || top > BOTTOM {
                continue;
            }
            ras.fill(f, &rrect(left, top, CARD_W, card.h, 18.0), Paint::Over(CARD, 1.0));
            let line = if self.big { BIG_LINE } else { LINE };
            let body = card.lines.len() as f32 * line + if card.sub.is_empty() { 0.0 } else { SUB_LINE };
            let mut y = top + (card.h - body) / 2.0;
            for l in &card.lines {
                text(f, if self.big { &big } else { &row }, l, left + PAD + 4.0, y + line / 2.0, Vp::Center, Ha::Left, Rgb::WHITE, 1.0);
                y += line;
            }
            text(f, &sub, &card.sub, left + PAD + 4.0, y + SUB_LINE / 2.0, Vp::Center, Ha::Left, r.tint, 1.0);
            let (x, y) = (left + CARD_W - REMOVE_W / 2.0, top + card.h / 2.0);
            match self.kind {
                Cards::Remove => {
                    for d in [-8.0, 8.0] {
                        ras.fill(f, &capsule((x - 8.0, y - d), (x + 8.0, y + d), 3.0), Paint::Over(DIM, 1.0));
                    }
                }
                Cards::Pick => {
                    for d in [-9.0, 9.0] {
                        ras.fill(f, &capsule((x - 4.0, y + d), (x + 5.0, y), 3.0), Paint::Over(DIM, 1.0));
                    }
                }
                Cards::Read => {}
            }
        }
        if self.rows.is_empty() {
            for (i, l) in self.empty.iter().enumerate() {
                text(f, &row, l, c, 220.0 + 26.0 * i as f32, Vp::Center, Ha::Center, DIM, 1.0);
            }
        }
        // cover cards that scrolled out of the list
        let w = f.w as f32;
        ras.fill(f, &[(0.0, 0.0), (w, 0.0), (w, TOP - 4.0), (0.0, TOP - 4.0)], Paint::Over(Rgb::BLACK, 1.0));
        ras.fill(f, &[(0.0, BOTTOM + 4.0), (w, BOTTOM + 4.0), (w, w), (0.0, w)], Paint::Over(Rgb::BLACK, 1.0));
        text(f, &title, self.title, c, 62.0, Vp::Center, Ha::Center, Rgb::WHITE, 1.0);
        text(f, &small, "< back", c, 440.0, Vp::Center, Ha::Center, DIM, 1.0);
        if core::mem::take(&mut self.full) {
            Some((0, f.h - 1))
        } else {
            Some((TOP as usize - 4, BOTTOM as usize + 4))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(n: u32) -> Vec<Row> {
        (0..n).map(|i| Row { key: Key::Note(i), text: "Buy oat milk, eggs and a very large bag of coffee beans".into(), sub: String::new(), tint: DIM }).collect()
    }

    #[test]
    fn only_the_remove_button_removes() {
        let mut l = ListUi::new();
        l.open("Notes", ["", ""], false);
        l.set_rows(rows(3));
        let y = TOP + l.cards[1].top + 5.0;
        assert_eq!(l.on_event(Ev::Tap { x: 150.0, y }), None);
        assert_eq!(l.on_event(Ev::Tap { x: 370.0, y }), Some(Key::Note(1)));
        assert_eq!(l.on_event(Ev::Tap { x: 370.0, y: 20.0 }), None);
    }

    #[test]
    fn a_card_to_pick_takes_a_tap_anywhere_and_one_to_read_takes_none() {
        let mut l = ListUi::new();
        l.open_as("Scripts", ["", ""], Cards::Pick);
        l.set_rows(rows(3));
        let y = TOP + l.cards[1].top + 5.0;
        assert_eq!(l.on_event(Ev::Tap { x: 150.0, y }), Some(Key::Note(1)));
        l.open_as("History", ["", ""], Cards::Read);
        l.set_rows(rows(12));
        assert_eq!(l.on_event(Ev::Tap { x: 370.0, y }), None);
        l.to_end();
        assert_eq!(l.scroll.y, l.min());
        assert!(l.min() < 0.0);
    }

    #[test]
    fn scrolls_with_the_finger_and_redraws_only_the_list() {
        let mut l = ListUi::new();
        let (mut f, mut ras) = (Frame::new(466, 466), Raster::new());
        l.open("Notes", ["", ""], false);
        l.set_rows(rows(12));
        assert_eq!(l.render(&mut f, &mut ras), Some((0, 465)));
        assert_eq!(l.render(&mut f, &mut ras), None);
        l.on_event(Ev::Drag { x0: 200.0, y0: 300.0, dx: 0.0, dy: -100.0 });
        assert_eq!(l.render(&mut f, &mut ras), Some((92, 424)));
        let y = TOP + l.cards[2].top - 100.0 + 5.0;
        assert_eq!(l.on_event(Ev::Tap { x: 370.0, y }), Some(Key::Note(2)));
    }
}
