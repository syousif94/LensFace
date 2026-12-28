//! Expressions, visemes and small animation helpers (ported 1:1 from the web prototype).

use alloc::vec::Vec;
use libm::{fabsf, sinf, tanhf};

pub const PI: f32 = core::f32::consts::PI;

/// Critically damped spring, like the prototype's `spr()`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Spring {
    pub x: f32,
    pub v: f32,
}

impl Spring {
    pub const fn at(x: f32) -> Self {
        Self { x, v: 0.0 }
    }
    #[inline]
    pub fn step(&mut self, target: f32, dt: f32, w: f32) {
        let a = -w * w * (self.x - target) - 2.0 * w * self.v;
        self.v += a * dt;
        self.x += self.v * dt;
    }
}

/// Mouth parameters in face units (screen radius = 1).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Mouth {
    pub w: f32,
    pub open: f32,
    pub up: f32,
    pub smile: f32,
    pub th: f32,
    pub x: f32,
}

impl Mouth {
    const fn new(w: f32, open: f32, up: f32, smile: f32, th: f32) -> Self {
        Self { w, open, up, smile, th, x: 0.0 }
    }
    pub fn approach(&mut self, t: &Mouth, a: f32) {
        self.w += (t.w - self.w) * a;
        self.open += (t.open - self.open) * a;
        self.up += (t.up - self.up) * a;
        self.smile += (t.smile - self.smile) * a;
        self.th += (t.th - self.th) * a;
        self.x += (t.x - self.x) * a;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Viseme {
    Rest,
    Ai,
    E,
    O,
    U,
    Mbp,
    Fv,
    L,
    Sh,
    Cdg,
}

impl Viseme {
    pub fn mouth(self) -> Mouth {
        match self {
            Viseme::Rest => Mouth::new(0.15, 0.0, 0.0, 0.025, 0.03),
            Viseme::Ai => Mouth::new(0.19, 0.15, 0.035, 0.0, 0.03),
            Viseme::E => Mouth::new(0.22, 0.07, 0.02, 0.03, 0.03),
            Viseme::O => Mouth::new(0.11, 0.12, 0.06, 0.0, 0.03),
            Viseme::U => Mouth::new(0.07, 0.05, 0.045, 0.0, 0.03),
            Viseme::Mbp => Mouth::new(0.16, 0.0, 0.0, 0.0, 0.02),
            Viseme::Fv => Mouth::new(0.18, 0.025, 0.0, 0.01, 0.03),
            Viseme::L => Mouth::new(0.17, 0.09, 0.03, 0.0, 0.03),
            Viseme::Sh => Mouth::new(0.12, 0.06, 0.04, 0.0, 0.03),
            Viseme::Cdg => Mouth::new(0.19, 0.045, 0.02, 0.01, 0.03),
        }
    }
    fn is_vowel(self) -> bool {
        matches!(self, Viseme::Ai | Viseme::E | Viseme::O | Viseme::U)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct VisItem {
    pub v: Viseme,
    /// start time, ms
    pub t: f32,
    /// duration, ms
    pub d: f32,
}

/// Rough English spelling → viseme timeline (same rules as the prototype).
pub fn text_to_visemes(text: &str) -> Vec<VisItem> {
    let s: Vec<char> = text.chars().map(|c| c.to_ascii_lowercase()).collect();
    let is_alpha = |c: Option<&char>| c.map(|c| c.is_ascii_lowercase()).unwrap_or(false);
    let mut out: Vec<VisItem> = Vec::new();
    let mut i = 0;
    while i < s.len() {
        let ch = s[i];
        let next = s.get(i + 1).copied().unwrap_or(' ');
        let di = match (ch, next) {
            ('t', 'h') => Some(Viseme::L),
            ('s', 'h') | ('c', 'h') => Some(Viseme::Sh),
            ('o', 'o') | ('q', 'u') | ('w', 'h') => Some(Viseme::U),
            ('e', 'e') | ('e', 'a') => Some(Viseme::E),
            ('o', 'u') | ('o', 'w') | ('o', 'a') => Some(Viseme::O),
            ('p', 'h') => Some(Viseme::Fv),
            ('n', 'g') | ('c', 'k') => Some(Viseme::Cdg),
            ('a', 'i') | ('a', 'y') => Some(Viseme::Ai),
            _ => None,
        };
        let (v, len, dur) = if let Some(v) = di {
            (v, 2, None)
        } else if ch.is_ascii_lowercase() {
            // silent final e ("like", "make")
            if ch == 'e'
                && !is_alpha(s.get(i + 1))
                && i > 1
                && is_alpha(s.get(i - 1))
                && !"aeiou".contains(s[i - 1])
                && is_alpha(s.get(i - 2))
            {
                i += 1;
                continue;
            }
            let v = match ch {
                'a' | 'i' => Viseme::Ai,
                'e' | 'y' => Viseme::E,
                'o' => Viseme::O,
                'u' | 'w' => Viseme::U,
                'b' | 'm' | 'p' => Viseme::Mbp,
                'f' | 'v' => Viseme::Fv,
                'l' => Viseme::L,
                'r' | 'j' => Viseme::Sh,
                _ => Viseme::Cdg,
            };
            (v, 1, None)
        } else if ".,!?;:".contains(ch) {
            (Viseme::Rest, 1, Some(260.0))
        } else if ch.is_whitespace() {
            (Viseme::Rest, 1, Some(45.0))
        } else {
            i += 1;
            continue;
        };
        let d = dur.unwrap_or(if v.is_vowel() {
            125.0
        } else if v == Viseme::Mbp {
            90.0
        } else if v == Viseme::Fv {
            85.0
        } else {
            72.0
        });
        match out.last_mut() {
            Some(last) if last.v == v && !v.is_vowel() => last.d += d * 0.4,
            _ => out.push(VisItem { v, t: 0.0, d }),
        }
        i += len;
    }
    out.push(VisItem { v: Viseme::Rest, t: 0.0, d: 200.0 });
    let mut t = 0.0;
    for it in out.iter_mut() {
        it.t = t;
        t += it.d;
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expr {
    Neutral,
    Happy,
    Thinking,
    Tired,
    Bored,
}

impl Expr {
    pub fn from_name(s: &str) -> Option<Expr> {
        Some(match s {
            "neutral" => Expr::Neutral,
            "happy" => Expr::Happy,
            "thinking" => Expr::Thinking,
            "tired" => Expr::Tired,
            "bored" => Expr::Bored,
            _ => return None,
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            Expr::Neutral => "neutral",
            Expr::Happy => "happy",
            Expr::Thinking => "thinking",
            Expr::Tired => "tired",
            Expr::Bored => "bored",
        }
    }
}

/// Target pose for the eyes/face. Lids: 0 open .. 1 shut. curv_t sags the top lid, curv_b lifts the
/// bottom lid into a crescent, tilt > 0 droops the outer corners. head = head tilt (rad).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub top_l: f32,
    pub top_r: f32,
    pub bot_l: f32,
    pub bot_r: f32,
    pub tilt: f32,
    pub curv_t: f32,
    pub curv_b: f32,
    pub gx: f32,
    pub gy: f32,
    pub size: f32,
    pub head: f32,
    pub bob: f32,
}

impl Pose {
    pub const BASE: Pose = Pose {
        top_l: 0.0,
        top_r: 0.0,
        bot_l: 0.0,
        bot_r: 0.0,
        tilt: 0.0,
        curv_t: 0.0,
        curv_b: 0.0,
        gx: 0.0,
        gy: 0.0,
        size: 1.0,
        head: 0.0,
        bob: 0.0,
    };

    pub fn approach(&mut self, t: &Pose, a: f32) {
        macro_rules! ap {
            ($($f:ident),*) => { $( self.$f += (t.$f - self.$f) * a; )* };
        }
        ap!(top_l, top_r, bot_l, bot_r, tilt, curv_t, curv_b, gx, gy, size, head, bob);
    }
}

pub const DOG_MOUTH: Mouth = Mouth { w: 0.14, open: 0.0, up: 0.0, smile: 0.02, th: 0.03, x: 0.0 };

fn pulse(t: f32, period: f32, start: f32, len: f32) -> f32 {
    let p = ((t % period) / period - start) / len;
    if p > 0.0 && p < 1.0 {
        sinf(p * PI)
    } else {
        0.0
    }
}

/// Expression at time `t` (seconds since it was triggered): pose, blink duration and resting mouth.
pub fn expression(e: Expr, t: f32) -> (Pose, f32, Mouth) {
    let b = Pose::BASE;
    match e {
        Expr::Neutral => (b, 0.16, DOG_MOUTH),
        Expr::Happy => {
            let hop = fabsf(sinf(t * 4.4));
            (
                Pose { bot_l: 0.2, bot_r: 0.2, curv_b: 0.45, size: 1.08, gy: -0.03, head: 0.07 * sinf(t * 3.2), bob: -0.035 * hop, ..b },
                0.16,
                Mouth { w: 0.17, open: 0.1 + 0.015 * hop, up: 0.0, smile: 0.065, th: 0.03, x: 0.0 },
            )
        }
        Expr::Thinking => (
            Pose { head: 0.24 * tanhf(3.0 * sinf(t * 0.7)), size: 1.07, gx: 0.05 * sinf(t * 0.7), gy: -0.1, ..b },
            0.16,
            Mouth { w: 0.07, smile: 0.0, x: 0.05, ..DOG_MOUTH },
        ),
        Expr::Tired => {
            let y = pulse(t, 7.0, 0.5, 0.32); // yawn every 7 s
            let heavy = 0.48 + 0.08 * sinf(t * 0.9);
            (
                Pose {
                    top_l: (heavy + 0.4 * y).min(0.92),
                    top_r: (heavy + 0.03 + 0.4 * y).min(0.92),
                    curv_t: 0.35,
                    tilt: 0.25,
                    gy: 0.07,
                    head: 0.06 * sinf(t * 0.5),
                    ..b
                },
                0.45,
                Mouth { w: 0.12 - 0.03 * y, open: 0.22 * y, up: 0.07 * y, smile: 0.005, th: 0.03, x: 0.0 },
            )
        }
        Expr::Bored => {
            let s = pulse(t, 6.0, 0.72, 0.16); // sigh
            (
                Pose {
                    top_l: 0.38 + 0.25 * s,
                    top_r: 0.38 + 0.25 * s,
                    curv_t: 0.3,
                    tilt: 0.18,
                    gx: 0.18 * sinf(t * 0.4),
                    gy: 0.08,
                    head: -0.08,
                    ..b
                },
                0.3,
                Mouth { w: 0.12 - 0.05 * s, open: 0.03 * s, up: 0.02 * s, smile: 0.005, ..DOG_MOUTH },
            )
        }
    }
}

/// Tiny xorshift RNG (deterministic, no_std).
#[derive(Clone, Copy, Debug)]
pub struct Rng(u32);

impl Rng {
    pub const fn new(seed: u32) -> Self {
        Self(if seed == 0 { 0x9E37_79B9 } else { seed })
    }
    pub fn next_f32(&mut self) -> f32 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.0 = x;
        (x >> 8) as f32 / (1u32 << 24) as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visemes_for_hello() {
        let v: Vec<Viseme> = text_to_visemes("Hello!").iter().map(|i| i.v).collect();
        // h e l l o ! end
        assert_eq!(v, [Viseme::Cdg, Viseme::E, Viseme::L, Viseme::O, Viseme::Rest, Viseme::Rest]);
    }

    #[test]
    fn silent_e_is_skipped() {
        let v: Vec<Viseme> = text_to_visemes("like").iter().map(|i| i.v).collect();
        assert_eq!(v, [Viseme::L, Viseme::Ai, Viseme::Cdg, Viseme::Rest]);
    }
}
