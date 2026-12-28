//! The face: animation state, update step and renderer. This is a direct port of the web prototype's
//! `frame()` so the device looks like what you tuned in the browser.

use alloc::string::{String, ToString};
use alloc::vec::Vec;
use libm::{atanf, cosf, expf, fabsf, floorf, hypotf, powf, sinf, sqrtf, tanhf};

use crate::anim::*;
use crate::audio::VoiceLevel;
use crate::config::{FaceConfig, Palette, Rgb};
use crate::raster::{clip_convex, lerp_u8i, union_rows, Frame, Pt, Raster, Rows, COV_ONE};
use crate::ui::{self, AlertIcon, DeviceStatus};

const RAD: f32 = PI / 180.0;
pub const NB: usize = 8;
/// Period of the Wi-Fi bars' connecting pulse.
const PULSE_SECS: f32 = 1.2;

/// Device orientation in degrees, as the prototype's IMU sliders.
#[derive(Clone, Copy, Debug, Default)]
pub struct Imu {
    pub pitch: f32,
    pub yaw: f32,
    pub roll: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overlay {
    None,
    Loading,
    Alert,
    /// Live transcript, shown with [`Face::set_caption`].
    Caption,
    /// Assistant at work, shown with [`Face::set_working`].
    Working,
}

impl Overlay {
    pub fn from_name(s: &str) -> Option<Overlay> {
        Some(match s {
            "none" => Overlay::None,
            "loading" => Overlay::Loading,
            "alert" => Overlay::Alert,
            _ => return None,
        })
    }
}

/// Lens + face transform for one frame.
#[derive(Clone, Copy, Debug)]
pub struct Xf {
    c: f32,
    r: f32,
    k: f32,
    atk: f32,
    cr: f32,
    sr: f32,
    fs: f32,
    fy: f32,
    hc: f32,
    hs: f32,
}

impl Xf {
    /// Face space → screen pixels. `face` applies head tilt, face scale and slide.
    #[inline]
    pub fn map(&self, mut x: f32, mut y: f32, mul: f32, face: bool) -> Pt {
        if face {
            let hx = x * self.hc - y * self.hs;
            let hy = x * self.hs + y * self.hc;
            x = hx * self.fs;
            y = hy * self.fs + self.fy;
        }
        let xx = x * self.cr - y * self.sr;
        let yy = x * self.sr + y * self.cr;
        let r = hypotf(xx, yy);
        let mut f = 1.0;
        if self.k > 0.001 && r > 1e-6 {
            f = atanf(self.k * r) / self.atk / r;
        }
        f *= mul;
        (self.c + xx * f * self.r, self.c + yy * f * self.r)
    }

    pub fn map_all(&self, pts: &[Pt], mul: f32, face: bool) -> Vec<Pt> {
        pts.iter().map(|&(x, y)| self.map(x, y, mul, face)).collect()
    }
}

pub struct Face {
    pub cfg: FaceConfig,
    pal: Palette,
    raster: Raster,
    rng: Rng,
    t: f32,

    // animation state
    expr: Expr,
    expr_t: f32,
    pose: Pose,
    mouth: Mouth,
    gx: Spring,
    gy: Spring,
    rot: Spring,
    fy: Spring,
    fsc: Spring,
    irs: (Spring, Spring),
    cuts: (Spring, Spring),
    blink_t: f32,
    blink_ph: f32,
    idle_t: f32,
    idle: (f32, f32),

    // speech (mouth only; audio comes from the TTS pipeline)
    seq: Option<Vec<VisItem>>,
    st: f32,
    held: Option<Viseme>,
    voice: Option<VoiceLevel>,

    // overlays
    ov_mode: Overlay,
    ov_shown: Overlay,
    ov_a: f32,
    ov_t: f32,
    ov_timeout: Option<f32>,
    spin_a: f32,
    caption: String,
    /// `caption` wrapped for a frame of this size; `None` after the text changed.
    caption_lines: Option<(usize, Vec<String>)>,
    work: String,
    work_lines: Option<(usize, Vec<String>)>,

    // listening
    listening: bool,
    lf: f32,
    bands: [f32; NB],
    band_t: [f32; NB],
    ext_bands: Option<[f32; NB]>,
    sim_t: f32,
    sim_next: f32,
    word_end: f32,
    sim_step: f32,

    // per-frame derived values used by render()
    blink_sy: f32,
    plate: Option<Plate>,
    alert_layer: Option<Layer>,
    alert_icon: AlertIcon,
    glow: Option<Glow>,
    hud: Vec<String>,
    device: Option<DeviceStatus>,
    clock: Option<u16>,
    timer: Option<u32>,
    prev_dirty: Rows,
    force_full: bool,
}

impl Face {
    pub fn new(cfg: FaceConfig) -> Self {
        let mut cfg = cfg;
        cfg.sanitize();
        let pal = cfg.palette();
        let expr = Expr::from_name(&cfg.expr).unwrap_or(Expr::Neutral);
        Face {
            pal,
            raster: Raster::new(),
            rng: Rng::new(0x5EED_F00D),
            t: 0.0,
            expr,
            expr_t: 0.0,
            pose: Pose::BASE,
            mouth: Viseme::Rest.mouth(),
            gx: Spring::default(),
            gy: Spring::default(),
            rot: Spring::default(),
            fy: Spring::default(),
            fsc: Spring::at(1.0),
            irs: (Spring::default(), Spring::at(cfg.irr)),
            cuts: (Spring::default(), Spring::default()),
            blink_t: 2.5,
            blink_ph: -1.0,
            idle_t: 1.5,
            idle: (0.0, 0.0),
            seq: None,
            st: 0.0,
            held: None,
            voice: None,
            ov_mode: Overlay::None,
            ov_shown: Overlay::None,
            ov_a: 0.0,
            ov_t: 0.0,
            ov_timeout: None,
            spin_a: 0.0,
            caption: String::new(),
            caption_lines: None,
            work: String::new(),
            work_lines: None,
            listening: false,
            lf: 0.0,
            bands: [0.0; NB],
            band_t: [0.0; NB],
            ext_bands: None,
            sim_t: 0.0,
            sim_next: 0.0,
            word_end: 0.0,
            sim_step: 0.0,
            blink_sy: 1.0,
            plate: None,
            alert_layer: None,
            alert_icon: AlertIcon::Bang,
            glow: None,
            hud: Vec::new(),
            device: None,
            clock: None,
            timer: None,
            prev_dirty: None,
            force_full: true,
            cfg,
        }
    }

    /// Apply a new config (e.g. saved from the web page). Animation state is kept.
    pub fn set_config(&mut self, mut cfg: FaceConfig) {
        cfg.sanitize();
        self.pal = cfg.palette();
        if cfg.expr != self.cfg.expr {
            if let Some(e) = Expr::from_name(&cfg.expr) {
                self.set_expr(e);
            }
        }
        self.cfg = cfg;
        // the alert text is the page's again, so its glyph is too
        self.alert_icon = AlertIcon::Bang;
    }

    pub fn set_expr(&mut self, e: Expr) {
        if e != self.expr {
            self.expr = e;
            self.expr_t = 0.0;
        }
        self.cfg.expr = e.name().to_string();
    }
    pub fn expr(&self) -> Expr {
        self.expr
    }

    pub fn set_overlay(&mut self, m: Overlay) {
        self.ov_mode = m;
        self.ov_t = 0.0;
        self.ov_timeout = None;
        if m != Overlay::None {
            self.ov_shown = m;
        }
    }
    pub fn overlay(&self) -> Overlay {
        self.ov_mode
    }
    /// Debug text drawn on top of everything; empty hides it.
    pub fn set_hud(&mut self, lines: Vec<String>) {
        self.hud = lines;
    }
    /// Battery and Wi-Fi pill at the bottom of the screen; `None` hides it.
    pub fn set_device_status(&mut self, s: Option<DeviceStatus>) {
        self.device = s;
    }
    /// Time shown at the top of the screen, in minutes since midnight; `None` hides it.
    pub fn set_clock(&mut self, minutes: Option<u16>) {
        self.clock = minutes;
    }
    /// Seconds left, shown in a pill under the clock; `None` hides it. An alert banner covers it.
    pub fn set_timer(&mut self, secs: Option<u32>) {
        self.timer = secs;
    }
    /// Whether a tap at this point is on the timer pill.
    pub fn timer_hit(&self, x: f32, y: f32) -> bool {
        let shown = self.plate.as_ref().filter(|p| p.timer.is_some());
        shown.is_some_and(|p| ui::timer_hit(p.key.0 as f32 / 2.0, p.key.0 as f32 / 2.0, x, y))
    }
    /// Show an alert banner with custom text.
    pub fn alert(&mut self, title: &str, body: &str) {
        self.alert_with(AlertIcon::Bang, title, body);
    }
    /// Show an alert banner with custom text and this glyph in its badge.
    pub fn alert_with(&mut self, icon: AlertIcon, title: &str, body: &str) {
        self.alert_icon = icon;
        self.cfg.al_title = title.to_string();
        self.cfg.al_body = body.to_string();
        self.set_overlay(Overlay::Alert);
    }
    /// Show a system notification that dismisses itself after `secs`.
    pub fn notify(&mut self, title: &str, body: &str, secs: f32) {
        self.notify_with(AlertIcon::Bang, title, body, secs);
    }
    /// The same with this glyph in its badge.
    pub fn notify_with(&mut self, icon: AlertIcon, title: &str, body: &str, secs: f32) {
        self.alert_with(icon, title, body);
        self.ov_timeout = Some(secs);
    }
    /// Show the loading overlay with custom text.
    pub fn loading(&mut self, text: &str) {
        self.cfg.ld_txt = text.to_string();
        self.set_overlay(Overlay::Loading);
    }

    /// Show a live transcript under the face, keeping the newest lines in view. Empty hides it.
    pub fn set_caption(&mut self, text: &str) {
        if text.is_empty() {
            if self.ov_mode == Overlay::Caption {
                self.set_overlay(Overlay::None);
            }
            return;
        }
        if self.caption != text {
            self.caption = text.to_string();
            self.caption_lines = None;
        }
        if self.ov_mode != Overlay::Caption {
            self.set_overlay(Overlay::Caption);
        }
    }

    /// Show a spinner under the face with what is being done, which may be empty. `None` hides it.
    pub fn set_working(&mut self, what: Option<&str>) {
        let Some(what) = what else {
            if self.ov_mode == Overlay::Working {
                self.set_overlay(Overlay::None);
            }
            return;
        };
        if self.work != what {
            self.work = what.to_string();
            self.work_lines = None;
        }
        if self.ov_mode != Overlay::Working {
            self.set_overlay(Overlay::Working);
        }
    }

    pub fn set_listening(&mut self, on: bool) {
        self.listening = on;
    }
    pub fn listening(&self) -> bool {
        self.listening
    }
    /// Feed real audio band levels (0..1, low → high frequency). `None` falls back to the simulator.
    pub fn set_audio_bands(&mut self, b: Option<[f32; NB]>) {
        self.ext_bands = b;
    }

    /// Animate the mouth for `text` (mouth only; play TTS audio alongside).
    pub fn speak(&mut self, text: &str) {
        let t = text.trim();
        self.held = None;
        self.seq = if t.is_empty() { None } else { Some(text_to_visemes(t)) };
        self.st = 0.0;
    }
    pub fn stop_speaking(&mut self) {
        self.seq = None;
        self.held = None;
    }
    /// Drive the mouth from the audio being played; `None` hands it back to the expression.
    pub fn set_voice(&mut self, v: Option<VoiceLevel>) {
        self.voice = v;
    }
    pub fn hold_viseme(&mut self, v: Option<Viseme>) {
        self.seq = None;
        self.held = v;
    }
    pub fn speaking(&self) -> bool {
        self.seq.is_some()
    }

    /// Advance the animation by `dt` seconds.
    pub fn update(&mut self, dt: f32, imu: Imu) {
        let dt = dt.clamp(0.0, 0.05);
        self.t += dt;

        // expression targets
        self.expr_t += dt;
        let (mut x, blink_dur, mut x_mouth) = expression(self.expr, self.expr_t);
        let la = 1.0 - expf(-dt * 9.0);
        self.lf += ((self.listening as u8 as f32) - self.lf) * (1.0 - expf(-dt * 7.0));
        if self.lf > 0.01 {
            self.update_bands(dt);
        }
        if self.listening {
            x = Pose { head: 0.12, gx: x.gx, gy: x.gy, size: x.size, ..Pose::BASE };
            x_mouth = Mouth { w: 0.07, smile: 0.012, ..DOG_MOUTH };
        }

        // overlays: slide the face, look at the content
        self.ov_t += dt;
        self.spin_a = (self.spin_a + dt * 5.0) % (2.0 * PI);
        if self.ov_mode == Overlay::Alert && self.cfg.adis && self.ov_t > 4.0 {
            self.set_overlay(Overlay::None);
        }
        if let Some(limit) = self.ov_timeout {
            if self.ov_t > limit {
                self.set_overlay(Overlay::None);
            }
        }
        let (ogx, ogy, ogs) = match self.ov_mode {
            Overlay::Loading | Overlay::Working => (0.05 * cosf(self.spin_a), 0.11 + 0.03 * sinf(self.spin_a), 1.0),
            Overlay::Alert => (0.0, -0.12, 1.1),
            Overlay::Caption | Overlay::None => (0.0, 0.0, 1.0),
        };
        x.gx += ogx;
        x.gy += ogy;
        x.size *= ogs;
        self.pose.approach(&x, la);
        let cfg = &self.cfg;
        let fy_t = match self.ov_mode {
            Overlay::Loading | Overlay::Caption | Overlay::Working => -cfg.slide,
            Overlay::Alert => cfg.slide,
            Overlay::None => 0.0,
        };
        self.fy.step(fy_t, dt, 9.0);
        self.fsc.step(if self.ov_mode == Overlay::None { 1.0 } else { cfg.oscale }, dt, 9.0);
        let ov_on = self.ov_mode != Overlay::None;
        self.ov_a += ((ov_on as u8 as f32) - self.ov_a) * (1.0 - expf(-dt * if ov_on { 5.0 } else { 14.0 }));

        // idle glances (neutral only)
        self.idle_t -= dt;
        if self.idle_t < 0.0 {
            self.idle_t = 1.2 + self.rng.next_f32() * 2.8;
            self.idle = if cfg.idle && self.seq.is_none() && self.voice.is_none() && self.expr == Expr::Neutral {
                ((self.rng.next_f32() - 0.5) * 0.14, (self.rng.next_f32() - 0.5) * 0.08)
            } else {
                (0.0, 0.0)
            };
        }
        // gaze counters tilt so the eyes keep looking at the viewer
        let tx = -sinf(imu.yaw * RAD) * cfg.gain + self.idle.0 + self.pose.gx;
        let ty = sinf(imu.pitch * RAD) * cfg.gain + self.idle.1 + self.pose.gy;
        self.gx.step(tx, dt, 14.0);
        self.gy.step(ty, dt, 14.0);
        {
            let gn = 1.0 / cfg.er.max(0.05);
            let (ia, ib) = sclamp(tx * cfg.irt * gn * 0.5, ty * cfg.irt * gn * 0.5, 0.45);
            let (ca, cb) = sclamp(tx * cfg.cut * gn * 0.5, ty * cfg.cut * gn * 0.5, 0.4);
            self.irs.0.step(ia, dt, 10.0);
            self.irs.1.step(cfg.irr + ib, dt, 10.0);
            self.cuts.0.step(ca, dt, 8.0);
            self.cuts.1.step(cb, dt, 8.0);
        }
        self.rot.step(if cfg.level { -imu.roll * RAD } else { 0.0 }, dt, 12.0);

        // blink
        let mut sy = 1.0;
        if cfg.blink && !self.listening {
            self.blink_t -= dt;
            if self.blink_t < 0.0 && self.blink_ph < 0.0 {
                self.blink_ph = 0.0;
                self.blink_t = 2.0 + self.rng.next_f32() * 4.0;
            }
            if self.blink_ph >= 0.0 {
                self.blink_ph += dt / blink_dur;
                sy = 1.0 - sinf(self.blink_ph.min(1.0) * PI) * 0.92;
                if self.blink_ph >= 1.0 {
                    self.blink_ph = -1.0;
                }
            }
        }
        self.blink_sy = sy;

        // mouth target
        let mut tv = Viseme::Rest.mouth();
        let mut speaking = false;
        if let Some(v) = self.voice {
            let open = v.open * (1.0 - 0.6 * v.bright);
            tv = Mouth { w: 0.12 + 0.1 * v.bright, open: 0.16 * open, up: 0.05 * open, smile: 0.01, th: 0.03, x: 0.0 };
            speaking = true;
        } else if let Some(h) = self.held {
            tv = h.mouth();
            speaking = true;
        } else if let Some(seq) = &self.seq {
            self.st += dt * 1000.0 * cfg.rate;
            tv = seq.iter().rev().find(|i| i.t <= self.st).map(|i| i.v).unwrap_or(Viseme::Rest).mouth();
            let last = seq[seq.len() - 1];
            speaking = true;
            if self.st > last.t + last.d {
                self.seq = None;
                speaking = false;
            }
        }
        let (tgt, a) = if speaking { (tv, 1.0 - expf(-dt * 26.0)) } else { (x_mouth, 1.0 - expf(-dt * 10.0)) };
        self.mouth.approach(&tgt, a);
    }

    fn update_bands(&mut self, dt: f32) {
        let sens = self.cfg.lsens;
        if let Some(b) = self.ext_bands {
            for i in 0..NB {
                self.band_t[i] = (b[i] * sens).min(1.0);
            }
        } else if self.cfg.lsim {
            // speech-like: words of 3-7 syllables with pauses
            self.sim_t += dt;
            if self.sim_t > self.sim_next {
                let syl = 3.0 + floorf(self.rng.next_f32() * 5.0);
                self.word_end = self.sim_t + syl * 0.2;
                self.sim_next = self.word_end + 0.12 + self.rng.next_f32() * 0.55;
            }
            let in_word = self.sim_t < self.word_end;
            let syl = powf(fabsf(sinf(self.sim_t * PI * 5.0)), 1.4);
            self.sim_step -= dt;
            if self.sim_step < 0.0 {
                self.sim_step = 0.06;
                let e = if in_word { (0.35 + 0.65 * syl) * (0.7 + 0.3 * self.rng.next_f32()) } else { 0.04 };
                for i in 0..NB {
                    self.band_t[i] =
                        (e * (1.0 - i as f32 / NB as f32 * 0.65) * (0.55 + 0.45 * self.rng.next_f32()) * sens).min(1.0);
                }
            }
        } else {
            self.sim_t += dt;
            for i in 0..NB {
                self.band_t[i] = 0.04 + 0.02 * sinf(self.sim_t * 2.0 + i as f32);
            }
        }
        for i in 0..NB {
            let up = self.band_t[i] > self.bands[i];
            self.bands[i] += (self.band_t[i] - self.bands[i]) * (1.0 - expf(-dt * if up { 28.0 } else { 10.0 }));
        }
    }

    fn band_at(&self, u: f32) -> f32 {
        let x = fabsf(u).min(1.0) * (NB - 1) as f32;
        let i = floorf(x) as usize;
        let f = x - i as f32;
        self.bands[i] * (1.0 - f) + self.bands[(i + 1).min(NB - 1)] * f
    }

    fn xf(&self, size: usize) -> Xf {
        let r = size as f32 / 2.0;
        let k = self.cfg.k;
        let atk = atanf(k);
        Xf {
            c: r,
            r,
            k,
            atk: if atk == 0.0 { 1.0 } else { atk },
            cr: cosf(self.rot.x),
            sr: sinf(self.rot.x),
            fs: self.fsc.x,
            fy: self.fy.x + self.pose.bob,
            hc: cosf(self.pose.head),
            hs: sinf(self.pose.head),
        }
    }

    /// Render the current state into `frame` (square, typically 466×466).
    ///
    /// Returns the rows that changed since the previous call, so the caller can push only those to
    /// the panel. The background, vignette and glare are baked into a cached plate; shapes are shaded
    /// with the same vignette/glare per covered pixel, so the result matches the prototype's layering.
    pub fn render(&mut self, frame: &mut Frame) -> Rows {
        let size = frame.w.min(frame.h);
        let key = (size, self.pal.bg, self.cfg.vig.to_bits(), self.cfg.glare.to_bits());
        let full = self.plate.as_ref().map(|p| p.key != key).unwrap_or(true) || self.force_full;
        if self.plate.as_ref().map(|p| p.key != key).unwrap_or(true) {
            self.plate = Some(Plate::build(frame.w, frame.h, self.pal.bg, self.cfg.vig, self.cfg.glare, &mut self.raster, key));
        }
        self.force_full = false;
        let pulse = match self.device {
            Some(s) if s.connecting => ((0.5 - 0.5 * cosf(self.t * 2.0 * PI / PULSE_SECS)) * ui::PULSE_STEPS as f32 + 0.5) as u8,
            _ => 0,
        };
        let status = self.device.map(|s| (s, pulse));
        let plate = self.plate.as_mut().unwrap();
        if plate.status != status {
            let rows = plate.set_status(frame.w, frame.h, status, &mut self.raster);
            self.prev_dirty = union_rows(self.prev_dirty, rows);
        }
        if plate.clock != self.clock {
            let rows = plate.set_clock(frame.w, frame.h, self.clock);
            self.prev_dirty = union_rows(self.prev_dirty, rows);
        }
        let timer = self.timer.filter(|_| self.ov_shown != Overlay::Alert || self.ov_a <= 0.01);
        if plate.timer != timer {
            let rows = plate.set_timer(frame.w, frame.h, timer, &mut self.raster);
            self.prev_dirty = union_rows(self.prev_dirty, rows);
        }
        let plate = self.plate.as_ref().unwrap();

        // erase last frame's drawing; while listening, the glow's ring and wash go in with the erase
        let glow_k = (self.lf > 0.01 && self.cfg.lglow > 0.0).then(|| {
            let lvl = self.bands.iter().sum::<f32>() / NB as f32;
            self.lf * self.cfg.lglow * (0.6 + 0.6 * (lvl * 1.8).min(1.0))
        });
        if glow_k.is_some() && self.glow.as_ref().map(|g| g.size != size).unwrap_or(true) {
            self.glow = Some(Glow::build(frame.w, frame.h, size));
        }
        if let Some(k) = glow_k {
            self.glow.as_ref().unwrap().fill_from(frame, &plate.base, self.pal.glow, k);
        } else {
            let erase = if full { Some((0, frame.h - 1)) } else { self.prev_dirty };
            if let Some((y0, y1)) = erase {
                let (a, b) = (y0 * frame.w, (y1 + 1) * frame.w);
                frame.px[a..b].copy_from_slice(&plate.base[a..b]);
            }
        }

        let xf = self.xf(size);
        let cfg = &self.cfg;
        let pal = self.pal;
        let (c, r) = (size as f32 / 2.0, size as f32 / 2.0);
        let mut dirty: Rows = None;

        let ew = cfg.ew;
        let er = cfg.er * self.pose.size;
        let lids_l = Lids {
            top: self.pose.top_l + cfg.lt,
            bot: self.pose.bot_l + cfg.lb,
            tilt: self.pose.tilt + cfg.lti,
            curv_t: self.pose.curv_t,
            curv_b: self.pose.curv_b,
            ax: ew,
        };
        let lids_r = Lids { top: self.pose.top_r + cfg.lt, bot: self.pose.bot_r + cfg.lb, ..lids_l };
        let ecy = cfg.ey + self.gy.x;
        let mut e_l = eye_pts(-cfg.ex + self.gx.x, ecy, er, self.blink_sy, &lids_l, -1.0);
        let mut e_r = eye_pts(cfg.ex + self.gx.x, ecy, er, self.blink_sy, &lids_r, 1.0);

        // cut-out discs (face space)
        let cut_for = |ex0: f32| -> Option<Vec<Pt>> {
            if !cfg.cutout || self.lf > 0.3 {
                return None;
            }
            let side = match cfg.cuc.as_str() {
                "tl" => -1.0,
                "to" => signum(ex0),
                "ti" => -signum(ex0),
                _ => 1.0,
            };
            let d = cfg.cud * core::f32::consts::FRAC_1_SQRT_2;
            Some(circ(
                ex0 + self.gx.x + (side * d * ew + self.cuts.0.x) * er,
                ecy + (-d + self.cuts.1.x) * er,
                er * cfg.cus,
                40,
            ))
        };
        let c_l = cut_for(-cfg.ex);
        let c_r = cut_for(cfg.ex);

        // listening morph: eyes squash shut, then the waveform grows out of the line
        let shut = (self.lf * 1.6).min(1.0);
        let w2 = ((self.lf - 0.35) / 0.65).clamp(0.0, 1.0);
        if shut > 0.0 {
            let k = 1.0 - 0.94 * shut;
            for p in e_l.iter_mut().chain(e_r.iter_mut()) {
                p.1 = ecy + (p.1 - ecy) * k;
            }
        }
        let mut waves: Vec<Vec<Pt>> = Vec::new();
        if w2 > 0.01 {
            for (j, ex0) in [-cfg.ex, cfg.ex].into_iter().enumerate() {
                self.listen_shapes(&mut waves, ex0 + self.gx.x, ecy, er * ew * 1.05, er * cfg.lheight, w2, j as f32 * 1.3);
            }
        }
        let mcx = self.gx.x * cfg.mpar;
        let mcy = cfg.my + self.gy.x * cfg.mpar;
        let mp = mouth_pts(mcx, mcy, &self.mouth, cfg.ms);
        let closed = self.mouth.open + self.mouth.up < 0.012;

        // Colour fringe: each channel drawn at its own lens scale (lateral chromatic aberration). The
        // three scales are rasterised together so each pixel is visited once; channels stay independent.
        let fringe = cfg.ca > 0.0005;
        let scales = [1.0 - cfg.ca, 1.0, 1.0 + cfg.ca];
        let raster = &mut self.raster;
        // painters that apply the plate's vignette + glare to the shape colour
        let shaded = |col: Rgb| {
            let col = [col.0, col.1, col.2];
            move |i: usize, px: &mut [u8; 3], cov: u32| {
                let (v, g) = (plate.vig[i], plate.glare[i]);
                for k in 0..3 {
                    px[k] = lerp_u8i(px[k], shade(col[k], v, g), cov);
                }
            }
        };
        let shaded3 = |col: Rgb| {
            let col = [col.0, col.1, col.2];
            move |i: usize, px: &mut [u8; 3], cov: [u32; 3]| {
                let (v, g) = (plate.vig[i], plate.glare[i]);
                for k in 0..3 {
                    px[k] = lerp_u8i(px[k], shade(col[k], v, g), cov[k]);
                }
            }
        };
        let restore = move |i: usize, px: &mut [u8; 3], cov: u32| {
            let b = plate.base[i];
            for k in 0..3 {
                px[k] = lerp_u8i(px[k], b[k], cov);
            }
        };
        let restore3 = move |i: usize, px: &mut [u8; 3], cov: [u32; 3]| {
            let b = plate.base[i];
            for k in 0..3 {
                px[k] = lerp_u8i(px[k], b[k], cov[k]);
            }
        };
        let lw = (size as f32 * 0.012).max(2.0);
        let shape = |raster: &mut Raster, frame: &mut Frame, pts: &[Pt], col: Rgb, outline: bool| -> Rows {
            if fringe {
                let m = scales.map(|s| xf.map_all(pts, s, true));
                let rows = raster.fill3_with(frame, [&m[0], &m[1], &m[2]], shaded3(col));
                if outline {
                    let s = m.map(|m| shrink(&m, lw));
                    raster.fill3_with(frame, [&s[0], &s[1], &s[2]], restore3);
                }
                rows
            } else {
                let m = xf.map_all(pts, 1.0, true);
                let rows = raster.fill_with(frame, &m, shaded(col));
                if outline {
                    raster.fill_with(frame, &shrink(&m, lw), restore);
                }
                rows
            }
        };
        if self.lf < 0.62 {
            dirty = union_rows(dirty, shape(raster, frame, &e_l, pal.eye, false));
            dirty = union_rows(dirty, shape(raster, frame, &e_r, pal.eye, false));
        }
        for w in &waves {
            dirty = union_rows(dirty, shape(raster, frame, w, pal.eye, false));
        }
        // outline: knock the inside back out (approximates the prototype's stroked mouth)
        dirty = union_rows(dirty, shape(raster, frame, &mp, pal.mouth, cfg.outline && !closed));

        // iris: a wide oval resting low in the eye, clipped to the eye
        if cfg.iris && self.lf < 0.3 {
            for (pts, ex0) in [(&e_l, -cfg.ex), (&e_r, cfg.ex)] {
                let rx = er * ew * cfg.irs;
                let ry = er * cfg.irs / cfg.ira;
                let icx = ex0 + self.gx.x + self.irs.0.x * er * ew;
                let icy = ecy + self.irs.1.x * er;
                let iris: Vec<Pt> = circ(0.0, 0.0, 1.0, 48).into_iter().map(|(x, y)| (icx + x * rx, icy + y * ry)).collect();
                let clipped = clip_convex(&xf.map_all(pts, 1.0, true), &xf.map_all(&iris, 1.0, true));
                raster.fill_with(frame, &clipped, shaded(pal.iris));
            }
        }
        // cut-outs: punched at every fringe scale so no fringe is left in the notch
        for cut in [&c_l, &c_r].into_iter().flatten() {
            if fringe {
                let m = scales.map(|s| xf.map_all(cut, s, true));
                raster.fill3_with(frame, [&m[0], &m[1], &m[2]], |i, px, cov| {
                    let b = plate.base[i];
                    for k in 0..3 {
                        for c in cov {
                            px[k] = lerp_u8i(px[k], b[k], c);
                        }
                    }
                });
            } else {
                raster.fill_with(frame, &xf.map_all(cut, 1.0, true), restore);
            }
        }

        // listening glow: accent highlights orbiting the rim (ring and wash went in with the erase)
        if let Some(k) = glow_k {
            dirty = Some((0, frame.h - 1));
            let glow = self.glow.as_ref().unwrap();
            for (ph, sp) in [(0.0, 0.55), (PI, 0.4)] {
                let a = self.t * sp + ph;
                glow.add_spot(frame, c + cosf(a) * r * 0.95, c + sinf(a) * r * 0.95, pal.glow2, 0.55 * k);
            }
        }

        // flat UI overlays (no lens, no fringe)
        if self.ov_a > 0.01 && self.ov_shown != Overlay::None {
            let a = self.ov_a.min(1.0);
            let rows = match self.ov_shown {
                Overlay::Loading => {
                    ui::draw_loading(frame, raster, c, r, a, self.spin_a, cfg.ov_spin, if cfg.ov_text { cfg.ld_txt.trim() } else { "" });
                    Some(((c + r * 0.25) as usize, ((c + r * 0.7) as usize).min(frame.h - 1)))
                }
                Overlay::Alert => {
                    let icon = self.alert_icon;
                    let band = ((c - r * 0.9).max(0.0) as usize, ((c - r * 0.3) as usize).min(frame.h - 1));
                    if self.ov_a > 0.995 {
                        // settled: composite a cached layer instead of re-rasterising shapes and text
                        let key = (cfg.al_title.trim().to_string(), cfg.al_body.trim().to_string(), pal.alert, self.alert_icon, frame.w, frame.h);
                        if self.alert_layer.as_ref().map(|l| l.key != key).unwrap_or(true) {
                            self.alert_layer = Some(Layer::build(frame.w, frame.h, band, key, |f| {
                                ui::draw_alert(f, raster, c, r, 1.0, pal.alert, icon, cfg.al_title.trim(), cfg.al_body.trim())
                            }));
                        }
                        self.alert_layer.as_ref().unwrap().composite(frame);
                    } else {
                        ui::draw_alert(frame, raster, c, r, a, pal.alert, icon, cfg.al_title.trim(), cfg.al_body.trim());
                    }
                    Some(band)
                }
                Overlay::Caption => {
                    if self.caption_lines.as_ref().map(|l| l.0 != size).unwrap_or(true) {
                        self.caption_lines = Some((size, ui::wrap_caption(&self.caption, r)));
                    }
                    ui::draw_caption(frame, c, r, a, &self.caption_lines.as_ref().unwrap().1)
                }
                Overlay::Working => {
                    if self.work_lines.as_ref().map(|l| l.0 != size).unwrap_or(true) {
                        self.work_lines = Some((size, ui::wrap_working(&self.work, r)));
                    }
                    ui::draw_working(frame, raster, c, r, a, self.spin_a, &self.work_lines.as_ref().unwrap().1);
                    Some(((c + r * 0.25) as usize, ((c + r * 0.72) as usize).min(frame.h - 1)))
                }
                Overlay::None => None,
            };
            dirty = union_rows(dirty, rows);
        }
        dirty = union_rows(dirty, ui::draw_hud(frame, raster, c, r, &self.hud));
        // keep the overlay area dirty for one more frame after it fades out
        if self.ov_a > 0.0 && self.ov_a <= 0.01 {
            self.ov_a = 0.0;
            dirty = union_rows(dirty, Some(((c - r) as usize, frame.h - 1)));
        }

        let out = if full { Some((0, frame.h - 1)) } else { union_rows(dirty, self.prev_dirty) };
        self.prev_dirty = dirty;
        out
    }

    /// Force the next [`render`](Self::render) to redraw and report the whole frame.
    pub fn invalidate(&mut self) {
        self.force_full = true;
    }

    fn listen_shapes(&self, out: &mut Vec<Vec<Pt>>, cx: f32, cy: f32, half_w: f32, max_h: f32, w2: f32, phase: f32) {
        let t = self.t;
        if self.cfg.lstyle == "wave" {
            let m = 56;
            let th = max_h * 0.07;
            let mut top = Vec::with_capacity(m + 1);
            let mut bot = Vec::with_capacity(m + 1);
            for k in 0..=m {
                let u = -1.0 + 2.0 * k as f32 / m as f32;
                let env = powf(sinf((u + 1.0) / 2.0 * PI).max(0.0), 1.3);
                let wv = 0.55 + 0.45 * sinf(u * 7.0 - t * 11.0 + phase) * sinf(u * 3.1 + t * 4.3);
                let a = th * env + w2 * max_h * env * self.band_at(u) * wv;
                top.push((cx + u * half_w, cy - a));
                bot.push((cx + u * half_w, cy + a));
            }
            bot.reverse();
            top.extend(bot);
            out.push(top);
        } else {
            let n = libm::roundf(self.cfg.lbars).max(1.0) as usize;
            let sp = 2.0 * half_w / n as f32;
            let bw = sp * 0.3;
            for i in 0..n {
                let u = if n > 1 { (i as f32 - (n - 1) as f32 / 2.0) / ((n - 1) as f32 / 2.0) } else { 0.0 };
                let x = cx + u * (half_w - sp / 2.0);
                let win = 0.55 + 0.45 * cosf(u * PI / 2.0);
                let h = bw + w2 * max_h * win * self.band_at(u) * (0.85 + 0.15 * sinf(t * 9.0 + i as f32 * 1.7 + phase));
                let mut a = Vec::with_capacity(26);
                for k in 0..=12 {
                    let th = PI + k as f32 / 12.0 * PI;
                    a.push((x + cosf(th) * bw, cy - h + bw + sinf(th) * bw));
                }
                for k in 0..=12 {
                    let th = k as f32 / 12.0 * PI;
                    a.push((x + cosf(th) * bw, cy + h - bw + sinf(th) * bw));
                }
                out.push(a);
            }
        }
    }

    /// Current expression/overlay/listening, for status reporting.
    pub fn status(&self) -> (String, Overlay, bool) {
        (self.expr.name().to_string(), self.ov_mode, self.listening)
    }
}

#[derive(Clone, Copy)]
struct Lids {
    top: f32,
    bot: f32,
    tilt: f32,
    curv_t: f32,
    curv_b: f32,
    ax: f32,
}

#[inline]
fn signum(v: f32) -> f32 {
    if v > 0.0 {
        1.0
    } else if v < 0.0 {
        -1.0
    } else {
        0.0
    }
}

/// soft clamp so a disc slides toward the rim but never fully leaves the eye
fn sclamp(vx: f32, vy: f32, m: f32) -> (f32, f32) {
    let d = hypotf(vx, vy);
    if d < 1e-6 || m <= 0.0 {
        return (0.0, 0.0);
    }
    let k = m * tanhf(d / m) / d;
    (vx * k, vy * k)
}

pub fn circ(cx: f32, cy: f32, r: f32, n: usize) -> Vec<Pt> {
    (0..n)
        .map(|i| {
            let t = i as f32 / n as f32 * 2.0 * PI;
            (cx + cosf(t) * r, cy + sinf(t) * r)
        })
        .collect()
}

/// Eye = circle (stretched by `ax`) clipped by curved lids. Curvature fades in with the lid.
fn eye_pts(cx: f32, cy: f32, r: f32, sy: f32, l: &Lids, dir: f32) -> Vec<Pt> {
    let n = 72;
    let rx = r * l.ax;
    let top = l.top.min(0.96 - l.bot);
    let kt = (top * 4.0).min(1.0);
    let kb = (l.bot * 4.0).min(1.0);
    (0..n)
        .map(|i| {
            let t = i as f32 / n as f32 * 2.0 * PI;
            let x = cx + cosf(t) * rx;
            let mut y = cy + sinf(t) * r * sy;
            let ox = (x - cx) * dir;
            let u = ((x - cx) / rx).clamp(-1.0, 1.0);
            let bow = 1.0 - u * u;
            let yt = cy - r * sy + top * 2.0 * r * sy + l.tilt * ox + l.curv_t * bow * r * sy * kt;
            let yb = cy + r * sy - l.bot * 2.0 * r * sy - l.curv_b * bow * r * sy * kb;
            y = y.max(yt.min(yb)).min(yb);
            (x, y)
        })
        .collect()
}

/// Mouth: two lips around a centreline.
fn mouth_pts(cx: f32, cy: f32, m: &Mouth, s: f32) -> Vec<Pt> {
    let n = 64;
    (0..n)
        .map(|i| {
            let t = i as f32 / n as f32 * 2.0 * PI;
            let (sn, cs) = (sinf(t), cosf(t));
            let h = if sn < 0.0 { m.th / 2.0 + m.up } else { m.th / 2.0 + m.open };
            (cx + m.x + cs * m.w * s, cy + sn * h * s - m.smile * s * cs * cs)
        })
        .collect()
}

/// Move every point towards the polygon's centroid by `d` pixels.
fn shrink(pts: &[Pt], d: f32) -> Vec<Pt> {
    let n = pts.len() as f32;
    let (sx, sy) = pts.iter().fold((0.0, 0.0), |a, p| (a.0 + p.0, a.1 + p.1));
    let (cx, cy) = (sx / n, sy / n);
    pts.iter()
        .map(|&(x, y)| {
            let (dx, dy) = (x - cx, y - cy);
            let l = hypotf(dx, dy);
            if l <= d {
                (cx, cy)
            } else {
                (cx + dx * (l - d) / l, cy + dy * (l - d) / l)
            }
        })
        .collect()
}

/// Thick arc (ring segment) polygon.
pub fn ring_arc(cx: f32, cy: f32, r: f32, w: f32, a0: f32, a1: f32, n: usize) -> Vec<Pt> {
    let mut v = Vec::with_capacity(2 * n + 2);
    for i in 0..=n {
        let a = a0 + (a1 - a0) * i as f32 / n as f32;
        v.push((cx + cosf(a) * (r + w / 2.0), cy + sinf(a) * (r + w / 2.0)));
    }
    for i in (0..=n).rev() {
        let a = a0 + (a1 - a0) * i as f32 / n as f32;
        v.push((cx + cosf(a) * (r - w / 2.0), cy + sinf(a) * (r - w / 2.0)));
    }
    v
}

/// Listening glow at unit strength, built once: `mask` is the rim ring + bottom wash (alpha x 200),
/// `spot` the orbiting highlight's falloff (0..255 over a disc of radius `sr`).
struct Glow {
    size: usize,
    mask: Vec<u8>,
    spot: Vec<u8>,
    sr: i32,
}

impl Glow {
    fn build(w: usize, h: usize, size: usize) -> Glow {
        let (c, r, s) = (size as f32 / 2.0, size as f32 / 2.0, size as f32);
        let mut mask = vec_u8(w * h, 0);
        for y in 0..h {
            let dy = y as f32 + 0.5 - c;
            let wash = if (y as f32) > s * 0.35 { 0.35 * (y as f32 - s * 0.35) / (s * 0.65) } else { 0.0 };
            for x in 0..w {
                let dx = x as f32 + 0.5 - c;
                let rr = sqrtf(dx * dx + dy * dy) / r;
                // rim ring stops: (0.5R:0) (0.85R:.12) (0.96R:.5) (R:.85)
                let ring = if !(0.5..1.0).contains(&rr) {
                    0.0
                } else if rr < 0.85 {
                    0.12 * (rr - 0.5) / 0.35
                } else if rr < 0.96 {
                    0.12 + 0.38 * (rr - 0.85) / 0.11
                } else {
                    0.5 + 0.35 * (rr - 0.96) / 0.04
                };
                mask[y * w + x] = ((ring + wash) * 200.0 + 0.5).min(255.0) as u8;
            }
        }
        let sr = (r * 0.6) as i32;
        let n = (2 * sr + 1) as usize;
        let mut spot = vec_u8(n * n, 0);
        for j in 0..n {
            for i in 0..n {
                let (dx, dy) = (i as f32 - sr as f32, j as f32 - sr as f32);
                let t = sqrtf(dx * dx + dy * dy) / (r * 0.6);
                if t < 1.0 {
                    spot[j * n + i] = ((1.0 - t) * 255.0 + 0.5) as u8;
                }
            }
        }
        Glow { size, mask, spot, sr }
    }

    /// Write `base + col * k * mask` over the whole frame (the erase and the glow in one pass).
    fn fill_from(&self, f: &mut Frame, base: &[[u8; 3]], col: Rgb, k: f32) {
        let kk = (k / 200.0 * 65536.0) as u32;
        let col = [col.0 as u32, col.1 as u32, col.2 as u32];
        for ((p, b), &m) in f.px.iter_mut().zip(base).zip(&self.mask) {
            if m == 0 {
                *p = *b;
                continue;
            }
            let m = m as u32 * kk;
            *p = [
                (b[0] as u32 + ((col[0] * m + 32768) >> 16)).min(255) as u8,
                (b[1] as u32 + ((col[1] * m + 32768) >> 16)).min(255) as u8,
                (b[2] as u32 + ((col[2] * m + 32768) >> 16)).min(255) as u8,
            ];
        }
    }

    /// Additive highlight centred at (cx, cy) with peak alpha `a`.
    fn add_spot(&self, f: &mut Frame, cx: f32, cy: f32, col: Rgb, a: f32) {
        let kk = (a / 255.0 * 65536.0) as u32;
        if kk == 0 {
            return;
        }
        let col = [col.0 as u32, col.1 as u32, col.2 as u32];
        // only the part of the falloff that adds at least one level is visited
        let s_min = 32768 / (255 * kk) + 1;
        let reach = ((self.sr as u32 * (255u32.saturating_sub(s_min))) / 255) as i32;
        let (cx, cy, sr) = (cx as i32, cy as i32, self.sr);
        let n = 2 * sr + 1;
        let (x0, x1) = ((cx - reach).max(0), (cx + reach).min(f.w as i32 - 1));
        for y in (cy - reach).max(0)..=(cy + reach).min(f.h as i32 - 1) {
            let j = y - (cy - sr);
            let srow = (j * n - (cx - sr)) as isize;
            let row = y as usize * f.w;
            for x in x0..=x1 {
                let s = self.spot[(srow + x as isize) as usize];
                if (s as u32) < s_min {
                    continue;
                }
                let m = s as u32 * kk;
                let p = &mut f.px[row + x as usize];
                for ch in 0..3 {
                    p[ch] = (p[ch] as u32 + ((col[ch] * m + 32768) >> 16)).min(255) as u8;
                }
            }
        }
    }
}

#[inline]
fn shade(v: u8, vig: u8, glare: u8) -> u8 {
    let x = v as u32 * vig as u32;
    // exact x / 255 for x <= 255 * 255, without a hardware divide
    (((x + 1 + (x >> 8)) >> 8) + glare as u32).min(255) as u8
}

/// Cached background: colour with vignette and glare applied, plus the per-pixel vignette multiplier
/// and glare amount used to shade shapes. The status pill, clock and timer are baked into `base`.
struct Plate {
    key: (usize, Rgb, u32, u32),
    base: Vec<[u8; 3]>,
    vig: Vec<u8>,
    glare: Vec<u8>,
    /// What the pill in `base` shows, with its pulse step.
    status: Option<(DeviceStatus, u8)>,
    /// Minutes since midnight that `base` shows.
    clock: Option<u16>,
    /// Seconds left that `base` shows.
    timer: Option<u32>,
}

impl Plate {
    fn build(w: usize, h: usize, bg: Rgb, vig: f32, glare: f32, raster: &mut Raster, key: (usize, Rgb, u32, u32)) -> Plate {
        let size = w.min(h);
        let (c, r) = (size as f32 / 2.0, size as f32 / 2.0);
        let mut vm = vec_u8(w * h, 255);
        let mut gm = vec_u8(w * h, 0);
        // vignette: 1 inside 0.45R, falling linearly to (1 - vig) at R and beyond
        for y in 0..h {
            let dy = y as f32 + 0.5 - c;
            for x in 0..w {
                let dx = x as f32 + 0.5 - c;
                let d = sqrtf(dx * dx + dy * dy);
                if d > r * 0.45 {
                    let t = ((d - r * 0.45) / (r * 0.55)).min(1.0);
                    vm[y * w + x] = ((1.0 - vig * t) * 255.0 + 0.5) as u8;
                }
            }
        }
        // glare: soft highlight top-left inside a rotated ellipse, plus a thin rim arc
        if glare > 0.0 {
            let (gcx, gcy) = (c - r * 0.38, c - r * 0.48);
            let (erx, ery, rot) = (r * 0.55, r * 0.32, -0.6f32);
            let (cs, sn) = (cosf(rot), sinf(rot));
            let ext = erx.max(ery) as i32 + 1;
            for y in (gcy as i32 - ext).max(0)..(gcy as i32 + ext).min(h as i32) {
                for x in (gcx as i32 - ext).max(0)..(gcx as i32 + ext).min(w as i32) {
                    let dx = x as f32 + 0.5 - gcx;
                    let dy = y as f32 + 0.5 - gcy;
                    let u = (dx * cs + dy * sn) / erx;
                    let v = (-dx * sn + dy * cs) / ery;
                    if u * u + v * v > 1.0 {
                        continue;
                    }
                    let t = sqrtf(dx * dx + dy * dy) / (r * 0.55);
                    if t < 1.0 {
                        gm[y as usize * w + x as usize] = (glare * (1.0 - t) * 255.0 + 0.5) as u8;
                    }
                }
            }
            let mut tmp = Frame::new(w, h);
            let arc = ring_arc(c, c, r * 0.93, size as f32 * 0.006, PI * 1.08, PI * 1.42, 32);
            raster.fill_with(&mut tmp, &arc, |i, _, cov| {
                let cov = cov as f32 / COV_ONE as f32;
                gm[i] = (gm[i] as f32 + glare * 0.6 * cov * 255.0).min(255.0) as u8;
            });
        }
        let b = [bg.0, bg.1, bg.2];
        let base = (0..w * h).map(|i| [shade(b[0], vm[i], gm[i]), shade(b[1], vm[i], gm[i]), shade(b[2], vm[i], gm[i])]).collect();
        Plate { key, base, vig: vm, glare: gm, status: None, clock: None, timer: None }
    }

    /// Repaint the background of rows `y0..=y1`, then draw on it.
    fn redraw(&mut self, w: usize, h: usize, (y0, y1): (usize, usize), draw: impl FnOnce(&mut Frame)) -> Rows {
        let bg = self.key.1;
        for i in y0 * w..(y1 + 1) * w {
            let (v, g) = (self.vig[i], self.glare[i]);
            self.base[i] = [shade(bg.0, v, g), shade(bg.1, v, g), shade(bg.2, v, g)];
        }
        let mut f = Frame { w, h, px: core::mem::take(&mut self.base) };
        draw(&mut f);
        self.base = f.px;
        Some((y0, y1))
    }

    /// Redraw the status pill; returns the rows it covers.
    fn set_status(&mut self, w: usize, h: usize, status: Option<(DeviceStatus, u8)>, raster: &mut Raster) -> Rows {
        let c = w.min(h) as f32 / 2.0;
        self.status = status;
        self.redraw(w, h, ui::status_rows(c, c, h), |f| {
            if let Some((s, pulse)) = status {
                ui::draw_status(f, raster, c, c, s, pulse);
            }
        })
    }

    /// Redraw the clock; returns the rows it covers.
    fn set_clock(&mut self, w: usize, h: usize, clock: Option<u16>) -> Rows {
        let c = w.min(h) as f32 / 2.0;
        self.clock = clock;
        self.redraw(w, h, ui::clock_rows(c, c), |f| {
            if let Some(m) = clock {
                ui::draw_clock(f, c, c, m);
            }
        })
    }

    /// Redraw the timer pill; returns the rows it covers.
    fn set_timer(&mut self, w: usize, h: usize, timer: Option<u32>, raster: &mut Raster) -> Rows {
        let c = w.min(h) as f32 / 2.0;
        self.timer = timer;
        self.redraw(w, h, ui::timer_rows(c, c), |f| {
            if let Some(s) = timer {
                ui::draw_timer(f, raster, c, c, s);
            }
        })
    }
}

fn vec_u8(n: usize, v: u8) -> Vec<u8> {
    alloc::vec![v; n]
}

/// A cached overlay over rows `y0..=y1`. Source-over blends are affine in the background, so each
/// pixel is `out = p + bg * t / 255`; `p` and `t` come from drawing once on black and once on white.
struct Layer {
    key: (String, String, Rgb, AlertIcon, usize, usize),
    y0: usize,
    y1: usize,
    p: Vec<[u8; 3]>,
    t: Vec<[u8; 3]>,
}

impl Layer {
    fn build(w: usize, h: usize, (y0, y1): (usize, usize), key: (String, String, Rgb, AlertIcon, usize, usize), mut draw: impl FnMut(&mut Frame)) -> Layer {
        let mut black = Frame::new(w, h);
        let mut white = Frame::new(w, h);
        white.clear(Rgb::WHITE);
        draw(&mut black);
        draw(&mut white);
        let (a, b) = (y0 * w, (y1 + 1) * w);
        let p = black.px[a..b].to_vec();
        let t = black.px[a..b]
            .iter()
            .zip(&white.px[a..b])
            .map(|(k, wh)| [wh[0].saturating_sub(k[0]), wh[1].saturating_sub(k[1]), wh[2].saturating_sub(k[2])])
            .collect();
        Layer { key, y0, y1, p, t }
    }

    fn composite(&self, f: &mut Frame) {
        let off = self.y0 * f.w;
        for (j, px) in f.px[off..(self.y1 + 1) * f.w].iter_mut().enumerate() {
            let (p, t) = (self.p[j], self.t[j]);
            if t == [255; 3] && p == [0; 3] {
                continue;
            }
            for k in 0..3 {
                // rounded x / 255 without a divide (exact for x <= 255 * 255 + 127)
                let x = px[k] as u32 * t[k] as u32 + 127;
                px[k] = (p[k] as u32 + ((x + 1 + (x >> 8)) >> 8)).min(255) as u8;
            }
        }
    }
}
