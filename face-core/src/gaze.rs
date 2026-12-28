//! Where the viewer probably is, from motion alone.
//!
//! There is no camera, so the viewer is assumed to be straight ahead whenever the device is touched
//! or has been still for a while. When it turns, the gyro keeps that spot fixed in the room and the
//! eyes stay on it; the guess then eases back to straight ahead as the new pose becomes the normal one.

use libm::{asinf, atan2f, cosf, expf, roundf, sinf, sqrtf};

use crate::face::Imu;

const RAD: f32 = core::f32::consts::PI / 180.0;
/// Seconds for the guess to settle on a new pose.
const SETTLE_S: f32 = 6.0;
const SETTLE_TOUCHED_S: f32 = 0.15;
/// Gyro noise floor in deg/s.
const STILL_DPS: f32 = 1.5;
/// sin and cos of the furthest the eyes follow (60 deg).
const MAX_SIN: f32 = 0.866;
const MAX_COS: f32 = 0.5;

/// Axes: x = screen right, y = screen up, z = out of the screen.
pub struct Gaze {
    user: [f32; 3],
    up: [f32; 3],
    /// Degrees, unwrapped so the face never spins the long way round.
    roll: f32,
    primed: bool,
    touched: f32,
}

impl Default for Gaze {
    fn default() -> Self {
        Self::new()
    }
}

impl Gaze {
    pub fn new() -> Self {
        Self { user: [0.0, 0.0, 1.0], up: [0.0, 1.0, 0.0], roll: 0.0, primed: false, touched: 0.0 }
    }

    /// Someone is handling the device, so they are in front of it.
    pub fn facing_user(&mut self) {
        self.touched = 0.6;
    }

    /// `acc` in g and `gyro` in deg/s. `level` says whether the face is drawn counter-rotated by the roll.
    pub fn update(&mut self, dt: f32, acc: [f32; 3], gyro: [f32; 3], level: bool) -> Imu {
        let dt = dt.clamp(0.0, 0.1);
        let k = if self.primed { 1.0 - expf(-dt * 12.0) } else { 1.0 };
        for i in 0..3 {
            self.up[i] += (acc[i] - self.up[i]) * k;
        }

        let moving = sqrtf(gyro.iter().map(|v| v * v).sum()) > STILL_DPS;
        let w = if moving { gyro.map(|v| v * RAD * dt) } else { [0.0; 3] };
        // a direction fixed in the room turns by -w in the device frame
        let u = self.user;
        self.user = [u[0] - (w[1] * u[2] - w[2] * u[1]), u[1] - (w[2] * u[0] - w[0] * u[2]), u[2] - (w[0] * u[1] - w[1] * u[0])];

        // summed rates, as choosing between two f32 constants hits the Xtensa LLVM bug noted in config.rs
        let touched = (self.touched > 0.0) as u8 as f32;
        self.touched -= dt;
        let ease = 1.0 - expf(-dt * (1.0 / SETTLE_S + touched / SETTLE_TOUCHED_S));
        self.user[0] -= self.user[0] * ease;
        self.user[1] -= self.user[1] * ease;
        self.user[2] += (1.0 - self.user[2]) * ease;
        self.limit();

        // roll: gyro while lying flat, gravity as soon as it can tell which way is up
        self.roll -= w[2] / RAD;
        let (x, y) = (self.up[0], self.up[1]);
        if x * x + y * y > 0.09 {
            let d = -atan2f(x, y) / RAD - self.roll;
            let d = d - 360.0 * roundf(d / 360.0);
            self.roll += d * if self.primed { 1.0 - expf(-dt * 10.0) } else { 1.0 };
        }
        self.primed = true;

        // screen (y down) to the face's own axes, which are rotated by -roll
        let (sx, sy) = (self.user[0], -self.user[1]);
        let a = if level { -self.roll * RAD } else { 0.0 };
        let (fx, fy) = (sx * cosf(a) + sy * sinf(a), -sx * sinf(a) + sy * cosf(a));
        Imu { pitch: asinf(fy.clamp(-1.0, 1.0)) / RAD, yaw: -asinf(fx.clamp(-1.0, 1.0)) / RAD, roll: self.roll }
    }

    fn limit(&mut self) {
        let [x, y, z] = self.user;
        let side = sqrtf(x * x + y * y);
        let n = sqrtf(side * side + z * z).max(1e-6);
        self.user = if z / n >= MAX_COS || side < 1e-6 {
            [x / n, y / n, z / n]
        } else {
            [x / side * MAX_SIN, y / side * MAX_SIN, MAX_COS]
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DT: f32 = 1.0 / 30.0;
    const UPRIGHT: [f32; 3] = [0.0, 1.0, 0.0];
    const FACE_UP: [f32; 3] = [0.0, 0.0, 1.0];

    fn run(g: &mut Gaze, secs: f32, acc: [f32; 3], gyro: [f32; 3]) -> Imu {
        let mut out = Imu::default();
        for _ in 0..(secs / DT) as usize {
            out = g.update(DT, acc, gyro, true);
        }
        out
    }

    /// Eye offsets as `Face::update` derives them: +x right, +y down.
    fn eyes(i: Imu) -> (f32, f32) {
        (-sinf(i.yaw * RAD), sinf(i.pitch * RAD))
    }

    #[test]
    fn eyes_stay_on_the_viewer_then_settle() {
        let mut g = Gaze::new();
        run(&mut g, 1.0, UPRIGHT, [0.0; 3]);
        // screen turns towards its own right, so the viewer is now off to its left
        let (x, y) = eyes(run(&mut g, 0.5, UPRIGHT, [0.0, 60.0, 0.0]));
        assert!(x < -0.35 && y.abs() < 0.05, "{x} {y}");
        let (x, _) = eyes(run(&mut g, 25.0, UPRIGHT, [0.0; 3]));
        assert!(x.abs() < 0.02, "{x}");
    }

    #[test]
    fn tilting_the_screen_up_looks_down() {
        let mut g = Gaze::new();
        let (x, y) = eyes(run(&mut g, 0.5, UPRIGHT, [-60.0, 0.0, 0.0]));
        assert!(y > 0.35 && x.abs() < 0.05, "{x} {y}");
    }

    #[test]
    fn touching_recentres_quickly() {
        let mut g = Gaze::new();
        run(&mut g, 0.5, UPRIGHT, [0.0, 60.0, 0.0]);
        g.facing_user();
        let (x, _) = eyes(run(&mut g, 0.6, UPRIGHT, [0.0; 3]));
        assert!(x.abs() < 0.03, "{x}");
    }

    #[test]
    fn face_stays_upright_when_rolled() {
        // turned a quarter clockwise: up is towards the screen's left
        let i = run(&mut Gaze::new(), 0.5, [-1.0, 0.0, 0.0], [0.0; 3]);
        assert!((i.roll - 90.0).abs() < 0.5, "{}", i.roll);
    }

    #[test]
    fn gaze_is_expressed_in_the_upright_faces_axes() {
        // a quarter clockwise, then turned about the room's vertical (the screen's left)
        let mut g = Gaze::new();
        run(&mut g, 1.0, [-1.0, 0.0, 0.0], [0.0; 3]);
        let (x, y) = eyes(run(&mut g, 0.5, [-1.0, 0.0, 0.0], [-60.0, 0.0, 0.0]));
        assert!(x < -0.35 && y.abs() < 0.05, "{x} {y}");
    }

    #[test]
    fn spinning_flat_on_a_desk_keeps_the_face_towards_the_viewer() {
        let mut g = Gaze::new();
        run(&mut g, 1.0, FACE_UP, [0.0; 3]);
        // counter-clockwise seen from above, 90 deg
        let i = run(&mut g, 1.0, FACE_UP, [0.0, 0.0, 90.0]);
        assert!((i.roll + 90.0).abs() < 4.0, "{}", i.roll);
    }

    #[test]
    fn never_looks_further_than_the_limit() {
        let i = run(&mut Gaze::new(), 3.0, UPRIGHT, [0.0, 200.0, 0.0]);
        assert!(i.yaw.abs() <= 60.5, "{}", i.yaw);
    }
}
