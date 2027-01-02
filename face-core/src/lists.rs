//! Full-screen scrolling list of cards, used for the timers.

use alloc::string::String;
use alloc::vec::Vec;
use u8g2_fonts::types::{HorizontalAlignment as Ha, VerticalPosition as Vp};
use u8g2_fonts::{fonts, FontRenderer};

use crate::config::Rgb;
use crate::gesture::Ev;
use crate::planner::Key;
use crate::raster::{lerp_u8i, Frame, Paint, Raster, Rows};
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
/// A picture at the left of a card is this many pixels wide and high.
pub const ICON: usize = 52;
/// The space around a picture, and the room the chevron has on a card with one.
const ICON_PAD: f32 = 12.0;
const CHEVRON_W: f32 = 48.0;
/// What a card without a picture of its own has behind its first letter.
const PLAIN: [Rgb; 6] = [Rgb(10, 132, 255), Rgb(255, 159, 10), Rgb(48, 209, 88), Rgb(191, 90, 242), Rgb(255, 69, 58), Rgb(100, 210, 255)];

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

/// [`ICON`] by [`ICON`] pixels of RGB.
pub type Icon = Vec<u8>;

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
    /// A picture for each row, when the cards have them; a row without one shows its first letter.
    icons: Option<Vec<Option<Icon>>>,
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

    /// As [`open_as`](Self::open_as) with cards to pick that have a picture at the left, one for each row
    /// that [`set_rows`](Self::set_rows) is then given.
    pub fn open_with_icons(&mut self, title: &'static str, empty: [&'static str; 2], icons: Vec<Option<Icon>>) {
        let icons = icons.into_iter().map(|i| i.filter(|i| i.len() == ICON * ICON * 3)).collect();
        *self = Self { title, empty, kind: Cards::Pick, icons: Some(icons), dirty: true, full: true, ..Self::default() };
    }

    /// Where a card's text starts, from the card's left edge, and how wide it may be.
    fn text_box(&self) -> (f32, f32) {
        match self.icons {
            Some(_) => (2.0 * ICON_PAD + ICON as f32, CARD_W - 2.0 * ICON_PAD - ICON as f32 - CHEVRON_W),
            None => (PAD + 4.0, self.kind.text_w()),
        }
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
            let text_w = self.text_box().1;
            let lines = if self.big { alloc::vec![r.text.clone()] } else { wrap(&row_font(), &r.text, text_w) };
            let sub = if r.sub.is_empty() { String::new() } else { fit(&sub_font(), &r.sub, text_w) };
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
        let text_x = left + self.text_box().0;
        for (i, (card, r)) in self.cards.iter().zip(&self.rows).enumerate() {
            let top = libm::roundf(TOP + self.scroll.y + card.top);
            if top + card.h < TOP || top > BOTTOM {
                continue;
            }
            ras.fill(f, &rrect(left, top, CARD_W, card.h, 18.0), Paint::Over(CARD, 1.0));
            let line = if self.big { BIG_LINE } else { LINE };
            let body = card.lines.len() as f32 * line + if card.sub.is_empty() { 0.0 } else { SUB_LINE };
            let mut y = top + (card.h - body) / 2.0;
            for l in &card.lines {
                text(f, if self.big { &big } else { &row }, l, text_x, y + line / 2.0, Vp::Center, Ha::Left, Rgb::WHITE, 1.0);
                y += line;
            }
            text(f, &sub, &card.sub, text_x, y + SUB_LINE / 2.0, Vp::Center, Ha::Left, r.tint, 1.0);
            if let Some(icons) = &self.icons {
                let (x, y) = (libm::roundf(left + ICON_PAD), libm::roundf(top + (card.h - ICON as f32) / 2.0));
                let shape = rrect(x, y, ICON as f32, ICON as f32, 12.0);
                match icons.get(i).and_then(Option::as_ref) {
                    Some(icon) => {
                        let (w, x0, y0) = (f.w, x as i32, y as i32);
                        ras.fill_with(f, &shape, |at, p, cov| {
                            let sx = ((at % w) as i32 - x0).clamp(0, ICON as i32 - 1) as usize;
                            let sy = ((at / w) as i32 - y0).clamp(0, ICON as i32 - 1) as usize;
                            let from = &icon[(sy * ICON + sx) * 3..][..3];
                            for ch in 0..3 {
                                p[ch] = lerp_u8i(p[ch], from[ch], cov);
                            }
                        });
                    }
                    None => {
                        // the same colour for a name every time
                        let sum = r.text.bytes().fold(0usize, |a, b| a.wrapping_mul(31).wrapping_add(b as usize));
                        ras.fill(f, &shape, Paint::Over(PLAIN[sum % PLAIN.len()], 1.0));
                        let first: String = r.text.chars().take(1).flat_map(char::to_uppercase).collect();
                        text(f, &title, &first, x + ICON as f32 / 2.0, y + ICON as f32 / 2.0, Vp::Center, Ha::Center, Rgb::WHITE, 1.0);
                    }
                }
            }
            let chevron = if self.icons.is_some() { CHEVRON_W } else { REMOVE_W };
            let (x, y) = (left + CARD_W - chevron / 2.0, top + card.h / 2.0);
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
    fn a_card_shows_its_picture_or_its_first_letter_and_has_less_room_for_text() {
        let mut l = ListUi::new();
        let (mut f, mut ras) = (Frame::new(466, 466), Raster::new());
        let red: Icon = [200, 30, 40].repeat(ICON * ICON);
        // a picture of the wrong size is dropped
        l.open_with_icons("Scripts", ["", ""], alloc::vec![Some(red), None, Some(alloc::vec![9; 12])]);
        l.set_rows(rows(3));
        assert!(l.cards[0].lines.len() > rows(1)[0].text.len() / 30);
        l.render(&mut f, &mut ras);
        let left = 233 - CARD_W as usize / 2;
        let middle = |card: usize| (left + 12 + ICON / 2, (TOP + l.cards[card].top + l.cards[card].h / 2.0) as usize);
        let (x, y) = middle(0);
        assert_eq!(f.get(x, y), [200, 30, 40]);
        // its corner is rounded off, so the card shows there
        assert_eq!(f.get(x - ICON / 2 + 1, y - ICON / 2 + 1), [CARD.0, CARD.1, CARD.2]);
        for card in [1, 2] {
            let (x, y) = middle(card);
            let px = f.get(x - 20, y);
            assert!(PLAIN.iter().any(|c| [c.0, c.1, c.2] == px), "{px:?}");
        }
        let y = TOP + l.cards[1].top + 5.0;
        assert_eq!(l.on_event(Ev::Tap { x: 150.0, y }), Some(Key::Note(1)));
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
