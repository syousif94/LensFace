//! Single-finger gestures from polled touch samples: tap, hold, drag and fling.

/// What happened this sample.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ev {
    None,
    Tap { x: f32, y: f32 },
    /// Finger stayed put for [`HOLD_S`]; `HoldEnd` follows on release.
    HoldStart { x: f32, y: f32 },
    HoldEnd,
    /// Finger moved by `(dx, dy)` since the last sample while dragging.
    Drag { x0: f32, y0: f32, dx: f32, dy: f32 },
    /// Drag ended with this velocity (px/s).
    Release { vx: f32, vy: f32 },
}

pub const HOLD_S: f32 = 0.45;
const SLOP: f32 = 14.0;

#[derive(Clone, Copy)]
struct Down {
    x0: f32,
    y0: f32,
    x: f32,
    y: f32,
    t: f32,
    dragging: bool,
    held: bool,
    vx: f32,
    vy: f32,
}

#[derive(Default)]
pub struct Gesture {
    down: Option<Down>,
}

impl Gesture {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn active(&self) -> bool {
        self.down.is_some()
    }

    /// Feed one touch sample taken `dt` seconds after the previous one.
    pub fn feed(&mut self, pressed: bool, x: f32, y: f32, dt: f32) -> Ev {
        let dt = dt.max(1e-3);
        match (&mut self.down, pressed) {
            (None, true) => {
                self.down = Some(Down { x0: x, y0: y, x, y, t: 0.0, dragging: false, held: false, vx: 0.0, vy: 0.0 });
                Ev::None
            }
            (None, false) => Ev::None,
            (Some(d), true) => {
                d.t += dt;
                let (dx, dy) = (x - d.x, y - d.y);
                // smoothed velocity, biased to recent samples so a fling keeps its speed
                d.vx += (dx / dt - d.vx) * 0.6;
                d.vy += (dy / dt - d.vy) * 0.6;
                d.x = x;
                d.y = y;
                if !d.dragging && !d.held && libm::fabsf(x - d.x0) + libm::fabsf(y - d.y0) > SLOP {
                    d.dragging = true;
                    return Ev::Drag { x0: d.x0, y0: d.y0, dx: x - d.x0, dy: y - d.y0 };
                }
                if d.dragging {
                    return Ev::Drag { x0: d.x0, y0: d.y0, dx, dy };
                }
                if !d.held && d.t >= HOLD_S {
                    d.held = true;
                    return Ev::HoldStart { x: d.x0, y: d.y0 };
                }
                Ev::None
            }
            (Some(d), false) => {
                let d = *d;
                self.down = None;
                if d.held {
                    Ev::HoldEnd
                } else if d.dragging {
                    Ev::Release { vx: d.vx, vy: d.vy }
                } else {
                    Ev::Tap { x: d.x0, y: d.y0 }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tap_hold_and_fling() {
        let mut g = Gesture::new();
        assert_eq!(g.feed(true, 100.0, 100.0, 0.05), Ev::None);
        assert_eq!(g.feed(false, 100.0, 100.0, 0.05), Ev::Tap { x: 100.0, y: 100.0 });

        g.feed(true, 50.0, 50.0, 0.05);
        let mut held = false;
        for _ in 0..12 {
            held |= matches!(g.feed(true, 51.0, 50.0, 0.05), Ev::HoldStart { .. });
        }
        assert!(held);
        assert_eq!(g.feed(false, 51.0, 50.0, 0.05), Ev::HoldEnd);

        g.feed(true, 300.0, 200.0, 0.05);
        for i in 1..5 {
            g.feed(true, 300.0 - 40.0 * i as f32, 200.0, 0.05);
        }
        match g.feed(false, 140.0, 200.0, 0.05) {
            Ev::Release { vx, .. } => assert!(vx < -400.0, "vx {vx}"),
            e => panic!("{e:?}"),
        }
    }
}
