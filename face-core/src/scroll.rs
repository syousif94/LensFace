//! Finger-following vertical scrolling with a glide and rubber-band ends.

use libm::{expf, fabsf};

use crate::gesture::Ev;

#[derive(Default)]
pub struct Scroll {
    /// Content offset, from 0 (top) down to the `min` passed in.
    pub y: f32,
    v: f32,
    drag: bool,
}

impl Scroll {
    /// Returns whether the offset moved.
    pub fn on_event(&mut self, ev: Ev, min: f32) -> bool {
        match ev {
            Ev::Drag { dy, .. } => {
                self.drag = true;
                self.v = 0.0;
                self.y += dy * if self.y > 0.0 || self.y < min { 0.4 } else { 1.0 };
                true
            }
            Ev::Release { vy, .. } => {
                self.drag = false;
                self.v = vy;
                false
            }
            _ => false,
        }
    }

    /// Glide and spring back; returns whether the offset moved.
    pub fn update(&mut self, dt: f32, min: f32) -> bool {
        if self.drag {
            return false;
        }
        let before = self.y;
        self.y += self.v * dt;
        self.v *= expf(-dt * 2.5);
        let over = self.y - self.y.clamp(min, 0.0);
        if over != 0.0 {
            self.y -= over * (1.0 - expf(-dt * 14.0));
            self.v *= expf(-dt * 10.0);
        }
        if fabsf(self.v) < 5.0 {
            self.v = 0.0;
        }
        fabsf(self.y - before) > 0.2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flings_settle_inside_the_ends() {
        let mut s = Scroll::default();
        for (vy, end) in [(-4000.0, -300.0), (4000.0, 0.0)] {
            assert!(s.on_event(Ev::Drag { x0: 0.0, y0: 0.0, dx: 0.0, dy: vy / 100.0 }, -300.0));
            s.on_event(Ev::Release { vx: 0.0, vy }, -300.0);
            for _ in 0..200 {
                s.update(1.0 / 30.0, -300.0);
            }
            assert!(fabsf(s.y - end) < 1.0, "settled at {}", s.y);
        }
    }
}
