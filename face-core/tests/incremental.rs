//! The dirty-row renderer must produce exactly what a full redraw produces.
use face_core::audio::VoiceLevel;
use face_core::{DeviceStatus, Expr, Face, FaceConfig, Frame, Imu, Overlay};

fn drive(f: &mut Face, i: usize) {
    let t = i as f32 / 30.0;
    if i == 10 { f.set_device_status(Some(DeviceStatus { battery: Some(80), wifi_bars: 3, connecting: false })); }
    if i == 60 { f.set_device_status(Some(DeviceStatus { battery: Some(15), wifi_bars: 0, connecting: true })); }
    if i == 145 { f.set_device_status(Some(DeviceStatus { battery: None, wifi_bars: 0, connecting: false })); }
    if i == 200 { f.set_device_status(None); }
    if i == 20 { f.set_expr(Expr::Happy); }
    if i == 25 { f.set_clock(Some(719)); }
    if i == 65 { f.set_clock(Some(720)); }
    if i == 140 { f.set_clock(Some(721)); }
    if i == 205 { f.set_clock(None); }
    if (30..206).contains(&i) { f.set_timer(Some(4000 - i as u32 * 5)); }
    if i == 206 { f.set_timer(None); }
    if i == 50 { f.set_overlay(Overlay::Alert); }
    if i == 80 { f.set_overlay(Overlay::None); }
    if i == 100 { f.speak("hello world"); }
    if i == 130 { f.set_listening(true); }
    if i == 160 { f.set_listening(false); }
    if i == 135 { f.set_caption("what is the weather"); }
    if i == 150 { f.set_caption("what is the weather like in San Francisco today, and should I bring an umbrella?"); }
    if i == 168 { f.set_caption(""); }
    if i == 170 { f.set_voice(Some(VoiceLevel { open: 0.8, bright: 0.2 })); }
    if i == 174 { f.set_voice(None); }
    if i == 175 { f.set_overlay(Overlay::Loading); }
    if i == 185 { f.set_working(Some("")); }
    if i == 195 { f.set_working(Some("Searching: weather forecast for San Diego California tomorrow morning and evening")); }
    if i == 210 { f.set_working(None); }
    f.update(1.0 / 30.0, Imu { pitch: 20.0 * (t * 1.3).sin(), yaw: 30.0 * (t * 0.9).sin(), roll: 15.0 * (t * 0.6).sin() });
}

#[test]
fn incremental_equals_full() {
    let cfg = FaceConfig::default();
    let mut a = Face::new(cfg.clone());
    let mut b = Face::new(cfg);
    let mut fa = Frame::new(466, 466);
    for i in 0..220 {
        drive(&mut a, i);
        drive(&mut b, i);
        a.render(&mut fa);
        if i % 17 == 0 || i == 219 {
            let mut fb = Frame::new(466, 466);
            b.invalidate();
            b.render(&mut fb);
            let diff = fa.px.iter().zip(fb.px.iter()).filter(|(x, y)| x != y).count();
            assert_eq!(diff, 0, "frame {i}: {diff} pixels differ");
        }
    }
}

#[test]
fn config_roundtrips_web_json() {
    // keys exactly as the web page sends them, including preview-only keys the device ignores
    let json = r##"{"app":"lensed-face","version":1,"gain":0.6,"k":2,"ovSpin":false,"cEye":"#7cf0ff",
        "res":"466","wobble":true,"expr":"tired","lstyle":"wave","imuFlipP":true}"##;
    let c: FaceConfig = serde_json::from_str(json).unwrap();
    assert_eq!(c.gain, 0.6);
    assert_eq!(c.k, 2.0);
    assert!(!c.ov_spin);
    assert_eq!(c.palette().eye, face_core::Rgb(0x7c, 0xf0, 0xff));
    assert_eq!(c.lstyle, "wave");
    assert_eq!(c.er, FaceConfig::default().er); // missing keys keep defaults
}

#[test]
fn parses_the_setup_pages_real_output() {
    // captured from the setup page's POST /api/config
    let c: FaceConfig = serde_json::from_str(include_str!("web_config.json")).unwrap();
    assert!((c.er - 0.18).abs() < 1e-6);
    assert_eq!(c.expr, "happy");
    assert!((c.brightness - 0.5).abs() < 1e-6);
    let mut f = Face::new(c);
    let mut fr = Frame::new(466, 466);
    f.update(0.03, Imu::default());
    f.render(&mut fr);
}
