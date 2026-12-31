//! Face configuration.
//!
//! The field names (and `serde` renames) match the keys the web setup page sends, so the exact JSON
//! the browser produces can be stored on the device and parsed here. Unknown keys (preview-only
//! settings such as `res` or `wobble`) are ignored.

use alloc::string::{String, ToString};
use serde::{Deserialize, Deserializer, Serialize};

// serde's own f32 visitor hits an Xtensa LLVM codegen bug ("Cannot select PCREL_WRAPPER").
fn de_f32<'de, D: Deserializer<'de>>(d: D) -> Result<f32, D::Error> {
    f64::deserialize(d).map(|v| v as f32)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub const BLACK: Rgb = Rgb(0, 0, 0);
    pub const WHITE: Rgb = Rgb(255, 255, 255);

    /// Parse `#rrggbb` (the format `<input type=color>` produces). Falls back to `fallback`.
    pub fn parse(s: &str, fallback: Rgb) -> Rgb {
        let s = s.trim();
        let hex = s.strip_prefix('#').unwrap_or(s);
        if hex.len() != 6 {
            return fallback;
        }
        match u32::from_str_radix(hex, 16) {
            Ok(n) => Rgb((n >> 16) as u8, (n >> 8) as u8, n as u8),
            Err(_) => fallback,
        }
    }

    pub fn to_rgb565(self) -> u16 {
        ((self.0 as u16 >> 3) << 11) | ((self.1 as u16 >> 2) << 5) | (self.2 as u16 >> 3)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct FaceConfig {
    // IMU and layout
    #[serde(deserialize_with = "de_f32")]
    pub gain: f32,
    #[serde(deserialize_with = "de_f32")]
    pub mpar: f32,
    #[serde(deserialize_with = "de_f32")]
    pub er: f32,
    #[serde(deserialize_with = "de_f32")]
    pub ew: f32,
    #[serde(deserialize_with = "de_f32")]
    pub ex: f32,
    #[serde(deserialize_with = "de_f32")]
    pub ey: f32,
    #[serde(deserialize_with = "de_f32")]
    pub lt: f32,
    #[serde(deserialize_with = "de_f32")]
    pub lb: f32,
    #[serde(deserialize_with = "de_f32")]
    pub lti: f32,
    #[serde(deserialize_with = "de_f32")]
    pub my: f32,
    #[serde(deserialize_with = "de_f32")]
    pub ms: f32,
    #[serde(deserialize_with = "de_f32")]
    pub rate: f32,
    // lens
    #[serde(deserialize_with = "de_f32")]
    pub k: f32,
    #[serde(deserialize_with = "de_f32")]
    pub ca: f32,
    #[serde(deserialize_with = "de_f32")]
    pub vig: f32,
    #[serde(deserialize_with = "de_f32")]
    pub glare: f32,
    // overlays
    #[serde(deserialize_with = "de_f32")]
    pub slide: f32,
    #[serde(deserialize_with = "de_f32")]
    pub oscale: f32,
    // eye details
    #[serde(deserialize_with = "de_f32")]
    pub irs: f32,
    #[serde(deserialize_with = "de_f32")]
    pub ira: f32,
    #[serde(deserialize_with = "de_f32")]
    pub irr: f32,
    #[serde(deserialize_with = "de_f32")]
    pub irt: f32,
    #[serde(deserialize_with = "de_f32")]
    pub cus: f32,
    #[serde(deserialize_with = "de_f32")]
    pub cud: f32,
    #[serde(deserialize_with = "de_f32")]
    pub cut: f32,
    // listening
    #[serde(deserialize_with = "de_f32")]
    pub lbars: f32,
    #[serde(deserialize_with = "de_f32")]
    pub lsens: f32,
    #[serde(deserialize_with = "de_f32")]
    pub lheight: f32,
    #[serde(deserialize_with = "de_f32")]
    pub lglow: f32,

    pub level: bool,
    pub idle: bool,
    pub blink: bool,
    pub outline: bool,
    pub mlink: bool,
    #[serde(rename = "ovSpin")]
    pub ov_spin: bool,
    #[serde(rename = "ovText")]
    pub ov_text: bool,
    pub adis: bool,
    pub iris: bool,
    pub cutout: bool,
    pub lsim: bool,

    #[serde(rename = "cBg")]
    pub c_bg: String,
    #[serde(rename = "cEye")]
    pub c_eye: String,
    #[serde(rename = "cMouth")]
    pub c_mouth: String,
    #[serde(rename = "cAlert")]
    pub c_alert: String,
    #[serde(rename = "cIris")]
    pub c_iris: String,
    #[serde(rename = "cGlow")]
    pub c_glow: String,
    #[serde(rename = "cGlow2")]
    pub c_glow2: String,
    /// Cut-out corner: `tr`, `tl`, `to` (outer) or `ti` (inner).
    pub cuc: String,
    /// Listening style: `bars` or `wave`.
    pub lstyle: String,

    pub txt: String,
    #[serde(rename = "ldTxt")]
    pub ld_txt: String,
    #[serde(rename = "alTitle")]
    pub al_title: String,
    #[serde(rename = "alBody")]
    pub al_body: String,
    pub expr: String,

    // ---- device-only settings (shown in the Device card of the setup page)
    /// Panel brightness 0..1.
    #[serde(deserialize_with = "de_f32")]
    pub brightness: f32,
    /// Speaker volume 0..1.
    #[serde(deserialize_with = "de_f32")]
    pub volume: f32,
    /// Keep the setup hotspot up after joining Wi-Fi.
    #[serde(rename = "apAlways")]
    pub ap_always: bool,
    /// Saying "lens" starts a chat, or interrupts the answer.
    pub wake: bool,
    /// How easily the wake word is heard, 0..1; 0.5 is as trained.
    pub sens: f32,
}

impl Default for FaceConfig {
    fn default() -> Self {
        Self {
            gain: 0.5,
            mpar: 0.55,
            er: 0.24,
            ew: 1.15,
            ex: 0.335,
            ey: -0.07,
            lt: 0.26,
            lb: 0.0,
            lti: 0.0,
            my: 0.345,
            ms: 0.87,
            rate: 1.0,
            k: 2.2,
            ca: 0.012,
            vig: 0.55,
            glare: 0.09,
            slide: 0.32,
            oscale: 0.78,
            irs: 1.0,
            ira: 1.0,
            irr: 0.52,
            irt: 0.8,
            cus: 0.72,
            cud: 0.27,
            cut: 1.82,
            lbars: 9.0,
            lsens: 2.0,
            lheight: 1.1,
            lglow: 0.75,
            level: true,
            idle: true,
            blink: true,
            outline: false,
            mlink: true,
            ov_spin: true,
            ov_text: true,
            adis: false,
            iris: false,
            cutout: true,
            lsim: true,
            c_bg: "#000000".to_string(),
            c_eye: "#ffffff".to_string(),
            c_mouth: "#ffffff".to_string(),
            c_alert: "#ff9f0a".to_string(),
            c_iris: "#563d00".to_string(),
            c_glow: "#1f6bff".to_string(),
            c_glow2: "#4fd8ff".to_string(),
            cuc: "tl".to_string(),
            lstyle: "bars".to_string(),
            txt: "Hello! I'm a tiny robot with a lensed face.".to_string(),
            ld_txt: "Connecting...".to_string(),
            al_title: "Battery low".to_string(),
            al_body: "12% left, plug me in".to_string(),
            expr: "neutral".to_string(),
            brightness: 0.8,
            volume: 0.8,
            ap_always: true,
            wake: true,
            sens: 0.5,
        }
    }
}

/// Parsed colours, so the renderer never parses strings per frame.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub bg: Rgb,
    pub eye: Rgb,
    pub mouth: Rgb,
    pub alert: Rgb,
    pub iris: Rgb,
    pub glow: Rgb,
    pub glow2: Rgb,
}

impl FaceConfig {
    pub fn palette(&self) -> Palette {
        let eye = Rgb::parse(&self.c_eye, Rgb::WHITE);
        Palette {
            bg: Rgb::parse(&self.c_bg, Rgb::BLACK),
            eye,
            mouth: if self.mlink { eye } else { Rgb::parse(&self.c_mouth, Rgb::WHITE) },
            alert: Rgb::parse(&self.c_alert, Rgb(255, 159, 10)),
            iris: Rgb::parse(&self.c_iris, Rgb(47, 123, 255)),
            glow: Rgb::parse(&self.c_glow, Rgb(31, 107, 255)),
            glow2: Rgb::parse(&self.c_glow2, Rgb(79, 216, 255)),
        }
    }

    /// Clamp values into the ranges the sliders allow, so a hand-edited config can't break rendering.
    pub fn sanitize(&mut self) {
        fn c(v: &mut f32, lo: f32, hi: f32, d: f32) {
            if !v.is_finite() {
                *v = d;
            }
            *v = v.clamp(lo, hi);
        }
        let d = FaceConfig::default();
        c(&mut self.gain, 0.0, 1.0, d.gain);
        c(&mut self.mpar, 0.0, 1.0, d.mpar);
        c(&mut self.er, 0.06, 0.24, d.er);
        c(&mut self.ew, 0.5, 1.6, d.ew);
        c(&mut self.ex, 0.12, 0.45, d.ex);
        c(&mut self.ey, -0.4, 0.1, d.ey);
        c(&mut self.lt, 0.0, 0.8, d.lt);
        c(&mut self.lb, 0.0, 0.8, d.lb);
        c(&mut self.lti, -0.6, 0.6, d.lti);
        c(&mut self.my, 0.1, 0.5, d.my);
        c(&mut self.ms, 0.5, 1.8, d.ms);
        c(&mut self.rate, 0.5, 1.8, d.rate);
        c(&mut self.k, 0.0, 4.0, d.k);
        c(&mut self.ca, 0.0, 0.05, d.ca);
        c(&mut self.vig, 0.0, 1.0, d.vig);
        c(&mut self.glare, 0.0, 0.3, d.glare);
        c(&mut self.slide, 0.15, 0.6, d.slide);
        c(&mut self.oscale, 0.5, 1.0, d.oscale);
        c(&mut self.irs, 0.2, 1.0, d.irs);
        c(&mut self.ira, 1.0, 2.5, d.ira);
        c(&mut self.irr, 0.0, 0.95, d.irr);
        c(&mut self.irt, 0.0, 2.0, d.irt);
        c(&mut self.cus, 0.1, 0.9, d.cus);
        c(&mut self.cud, 0.0, 1.3, d.cud);
        c(&mut self.cut, 0.0, 2.5, d.cut);
        c(&mut self.lbars, 3.0, 11.0, d.lbars);
        c(&mut self.lsens, 0.2, 2.5, d.lsens);
        c(&mut self.lheight, 0.4, 1.8, d.lheight);
        c(&mut self.lglow, 0.0, 1.0, d.lglow);
        c(&mut self.brightness, 0.05, 1.0, d.brightness);
        c(&mut self.volume, 0.0, 1.0, d.volume);
    }
}
