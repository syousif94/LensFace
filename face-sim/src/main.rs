//! Render scenes to PNG.
//!
//!   cargo run -p face-sim --release -- out_dir [config.json]
//!
//! Writes one PNG per scene (neutral, tilted, each expression, overlays, listening) and prints the
//! average render time per frame, which is a rough guide to the device budget.

use face_core::audio::VoiceLevel;
use face_core::{AlertIcon, DeviceStatus, Expr, Face, FaceConfig, Frame, Imu, Overlay};
use std::{env, fs, path::Path, time::Instant};

const SIZE: usize = 466;
const DT: f32 = 1.0 / 30.0;

fn save(frame: &Frame, path: &Path) {
    let file = fs::File::create(path).expect("create png");
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), frame.w as u32, frame.h as u32);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let mut w = enc.write_header().unwrap();
    let data: Vec<u8> = frame.px.iter().flat_map(|p| p.iter().copied()).collect();
    w.write_image_data(&data).unwrap();
}

fn run(face: &mut Face, secs: f32, imu: Imu) {
    let n = (secs / DT) as usize;
    for _ in 0..n {
        face.update(DT, imu);
    }
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let out = Path::new(args.get(1).map(String::as_str).unwrap_or("frames")).to_path_buf();
    fs::create_dir_all(&out).unwrap();
    let cfg: FaceConfig = match args.get(2) {
        Some(p) => serde_json::from_str(&fs::read_to_string(p).unwrap()).expect("config json"),
        None => FaceConfig::default(),
    };
    let mut cfg_noblink = cfg.clone();
    cfg_noblink.blink = false;
    cfg_noblink.idle = false;

    let mut frame = Frame::new(SIZE, SIZE);
    let level = Imu::default();
    let mut total = std::time::Duration::ZERO;
    let mut renders = 0u32;
    let mut shot = |face: &mut Face, name: &str, frame: &mut Frame| {
        let t0 = Instant::now();
        face.render(frame);
        total += t0.elapsed();
        renders += 1;
        save(frame, &out.join(format!("{name}.png")));
    };

    let mut face = Face::new(cfg_noblink.clone());
    run(&mut face, 1.0, level);
    shot(&mut face, "01_neutral", &mut frame);

    run(&mut face, 1.2, Imu { pitch: -20.0, yaw: 35.0, roll: 0.0 });
    shot(&mut face, "02_tilted", &mut frame);
    run(&mut face, 1.2, Imu { pitch: 0.0, yaw: 0.0, roll: 30.0 });
    shot(&mut face, "03_rolled_level", &mut frame);

    for (i, (e, t)) in [(Expr::Happy, 1.3), (Expr::Thinking, 1.7), (Expr::Tired, 3.9), (Expr::Bored, 1.5)].into_iter().enumerate() {
        let mut f = Face::new(cfg_noblink.clone());
        f.set_expr(e);
        run(&mut f, t, level);
        shot(&mut f, &format!("1{}_{}", i, e.name()), &mut frame);
    }

    let mut f = Face::new(cfg_noblink.clone());
    f.loading("Connecting...");
    run(&mut f, 1.5, level);
    shot(&mut f, "20_loading", &mut frame);
    f.alert("Battery low", "12% left, plug me in");
    run(&mut f, 1.5, level);
    shot(&mut f, "21_alert", &mut frame);
    f.alert_with(AlertIcon::Wifi, "Set me up", "Join Wi-Fi LensFace-A1B2");
    run(&mut f, 1.5, level);
    shot(&mut f, "22_alert_wifi", &mut frame);

    let mut f = Face::new(cfg_noblink.clone());
    f.speak("Hello there");
    run(&mut f, 0.45, level);
    shot(&mut f, "30_speaking", &mut frame);

    let mut f = Face::new(cfg_noblink.clone());
    f.set_listening(true);
    run(&mut f, 1.4, level);
    shot(&mut f, "40_listening_bars", &mut frame);
    let mut c2 = cfg_noblink.clone();
    c2.lstyle = "wave".into();
    let mut f = Face::new(c2);
    f.set_listening(true);
    run(&mut f, 1.4, level);
    shot(&mut f, "41_listening_wave", &mut frame);

    let mut f = Face::new(cfg_noblink.clone());
    f.set_device_status(Some(DeviceStatus { battery: Some(80), wifi_bars: 3, connecting: false }));
    f.set_listening(true);
    f.set_caption("What's the weather like in San Francisco today, and should I bring an umbrella with me");
    run(&mut f, 1.4, level);
    shot(&mut f, "48_caption_listening", &mut frame);
    f.set_listening(false);
    f.set_expr(Expr::Thinking);
    f.set_working(Some(""));
    run(&mut f, 1.4, level);
    shot(&mut f, "49_thinking", &mut frame);
    f.set_working(Some("Searching: weather forecast for San Diego tomorrow"));
    run(&mut f, 0.5, level);
    shot(&mut f, "49_tool_search", &mut frame);
    f.set_working(Some("Reading weather.gov"));
    run(&mut f, 0.5, level);
    shot(&mut f, "49_tool_fetch", &mut frame);
    f.set_expr(Expr::Neutral);
    f.set_working(None);
    f.set_voice(Some(VoiceLevel { open: 0.9, bright: 0.1 }));
    run(&mut f, 1.4, level);
    shot(&mut f, "49_voice_mouth", &mut frame);

    let mut f = Face::new(cfg_noblink.clone());
    f.set_hud(vec!["8.1 fps  draw  95  push  28 ms".into(), "touch up   233,120 taps 3 err 0".into(), "mic  -41.2 dBFS".into()]);
    run(&mut f, 0.5, level);
    shot(&mut f, "42_hud", &mut frame);

    let mut f = Face::new(cfg_noblink.clone());
    f.set_device_status(Some(DeviceStatus { battery: Some(80), wifi_bars: 3, connecting: false }));
    f.set_clock(Some(12 * 60 + 45));
    run(&mut f, 0.5, level);
    shot(&mut f, "43_status", &mut frame);
    f.set_timer(Some(272));
    shot(&mut f, "43_timer", &mut frame);
    f.set_working(Some("Starting a timer"));
    run(&mut f, 1.4, level);
    shot(&mut f, "43_timer_working", &mut frame);
    f.set_working(None);
    run(&mut f, 1.4, level);
    f.set_timer(None);
    f.set_device_status(Some(DeviceStatus { battery: Some(15), wifi_bars: 1, connecting: false }));
    shot(&mut f, "44_status_low", &mut frame);
    f.set_listening(true);
    run(&mut f, 1.4, level);
    shot(&mut f, "45_status_listening", &mut frame);

    let mut f = Face::new(cfg_noblink.clone());
    f.set_device_status(Some(DeviceStatus { battery: Some(80), wifi_bars: 0, connecting: true }));
    run(&mut f, 0.6, level);
    shot(&mut f, "46_status_connecting_bright", &mut frame);
    run(&mut f, 0.6, level);
    shot(&mut f, "47_status_connecting_dim", &mut frame);

    {
        use face_core::gesture::Ev;
        use face_core::raster::Raster;
        use face_core::wifi_ui::{Net, WifiUi};
        let mut ras = Raster::new();
        let mut ui = WifiUi::new();
        ui.open();
        let nets = [("Sharif Home", -48, true), ("Cafe Guest", -66, false), ("NETGEAR-5G", -75, true), ("Pixel_2041", -58, true), ("xfinitywifi", -80, false), ("Lab IoT", -62, true)];
        ui.set_networks(nets.iter().map(|&(s, r, k)| Net { ssid: s.into(), rssi: r, secure: k }).collect());
        ui.render(&mut frame, &mut ras);
        save(&frame, &out.join("50_wifi_list.png"));
        ui.on_event(Ev::Tap { x: 233.0, y: 130.0 });
        let mut cur = 0.0f32;
        for ch in "hunter2".chars() {
            let idx = "abcdefghijklmnopqrstuvwxyz0123456789".find(ch).unwrap() as f32;
            ui.on_event(Ev::Drag { x0: 300.0, y0: 280.0, dx: -(idx - cur) * 46.0, dy: 0.0 });
            ui.on_event(Ev::Release { vx: 0.0, vy: 0.0 });
            for _ in 0..60 {
                ui.update(1.0 / 60.0);
            }
            ui.on_event(Ev::Tap { x: 233.0, y: 280.0 });
            cur = idx;
        }
        // leave the strip mid-swipe so neighbours show around the selection
        ui.on_event(Ev::Drag { x0: 300.0, y0: 280.0, dx: -12.0, dy: 0.0 });
        ui.render(&mut frame, &mut ras);
        save(&frame, &out.join("51_wifi_keyboard.png"));

        use face_core::menu::{Menu, MenuInfo};
        let mut menu = Menu::new();
        menu.open(false, &cfg);
        menu.set_info(MenuInfo { battery: "80%".into(), power: "On battery, 4.02 V".into(), ip: "192.168.100.142".into(), update: "Version 0.2.2".into(), scripts: "2 saved".into(), history: "5 chats".into() });
        menu.render(&mut frame, &mut ras);
        save(&frame, &out.join("52_menu.png"));
        for (name, dx) in [("53_menu_swiping", -180.0), ("54_menu_page2", -286.0), ("55_menu_page3", -466.0), ("56_menu_page4", -466.0)] {
            menu.on_event(Ev::Drag { x0: 300.0, y0: 233.0, dx, dy: 0.0 });
            menu.render(&mut frame, &mut ras);
            save(&frame, &out.join(format!("{name}.png")));
        }
        // the sliders with a finger on the brightness, then the colour wheel
        let turn = |menu: &mut Menu| {
            menu.on_event(Ev::Drag { x0: 40.0, y0: 233.0, dx: -40.0, dy: 0.0 });
            menu.on_event(Ev::Release { vx: -900.0, vy: 0.0 });
            for _ in 0..60 {
                menu.update(1.0 / 30.0);
            }
        };
        menu.open(false, &cfg);
        turn(&mut menu);
        menu.on_event(Ev::Drag { x0: 300.0, y0: 150.0, dx: -110.0, dy: 0.0 });
        menu.on_event(Ev::Release { vx: 0.0, vy: 0.0 });
        menu.render(&mut frame, &mut ras);
        save(&frame, &out.join("56_menu_sliders.png"));
        turn(&mut menu);
        menu.on_event(Ev::Tap { x: 233.0, y: 300.0 });
        menu.render(&mut frame, &mut ras);
        save(&frame, &out.join("56_menu_wheel_black.png"));
        menu.on_event(Ev::Tap { x: 170.0, y: 150.0 });
        menu.on_event(Ev::Tap { x: 290.0, y: 370.0 });
        menu.render(&mut frame, &mut ras);
        save(&frame, &out.join("56_menu_wheel.png"));
        menu.back();
        menu.render(&mut frame, &mut ras);
        save(&frame, &out.join("56_menu_background.png"));

        use face_core::lists::ListUi;
        use face_core::planner::Planner;
        let now = 1_798_473_600; // Monday, December 28, 2026, 4:00 PM
        let mut p = Planner::default();
        for (text, at) in [("Call the dentist about Thursday", "2026-12-28T17:30"), ("Take the bins out", "2026-12-29T07:00")] {
            p.reminder("add", None, text, Some(at), Some(now)).unwrap();
        }
        for text in ["Oat milk, eggs, coffee beans and something nice for dinner on Friday", "Gate code is on the fridge", "Ask Sam about the tent"] {
            p.note("add", None, text).unwrap();
        }
        for (label, secs) in [("Pasta", 272), ("", 1500), ("Laundry", 4205), ("Bread", 7300), ("Nap", 9000)] {
            p.timer("start", None, label, Some(secs), Some(now)).unwrap();
        }
        p.due(now + 5400, 0);
        let mut pager = face_core::pager::PagerUi::new();
        pager.open("Notes & reminders", ["Nothing here yet.", "Ask me to note something."]);
        pager.render(&mut frame, &mut ras);
        save(&frame, &out.join("56_notes_empty.png"));
        pager.set_rows(p.note_rows(now));
        pager.render(&mut frame, &mut ras);
        save(&frame, &out.join("57_notes.png"));
        pager.on_event(Ev::Drag { x0: 300.0, y0: 233.0, dx: -180.0, dy: 0.0 });
        pager.render(&mut frame, &mut ras);
        save(&frame, &out.join("57_notes_swiping.png"));
        pager.open("Notes & reminders", ["", ""]);
        p.note("add", None, "Packing list for the lake: tent, both sleeping bags, the stove and gas, head torches, rain jackets, the big water bottle, coffee, and the charger for the camera").unwrap();
        pager.set_rows(p.note_rows(now));
        for _ in 0..2 {
            pager.on_event(Ev::Drag { x0: 300.0, y0: 233.0, dx: -466.0, dy: 0.0 });
        }
        pager.on_event(Ev::Release { vx: 0.0, vy: 0.0 });
        pager.update(10.0);
        for _ in 0..40 {
            pager.update(0.1);
        }
        pager.on_event(Ev::Drag { x0: 200.0, y0: 300.0, dx: 0.0, dy: -70.0 });
        pager.render(&mut frame, &mut ras);
        save(&frame, &out.join("57_notes_scrolled.png"));
        let mut list = ListUi::new();
        list.open("Timers", ["No timers running.", ""], true);
        list.set_rows(p.timer_rows(now));
        list.on_event(Ev::Drag { x0: 233.0, y0: 300.0, dx: 0.0, dy: -50.0 });
        list.render(&mut frame, &mut ras);
        save(&frame, &out.join("58_timers.png"));
        // the scripts to pick from: one with a picture, the others with their first letter
        use face_core::lists::{Row, ICON};
        let mut icon = Vec::with_capacity(ICON * ICON * 3);
        for y in 0..ICON {
            for x in 0..ICON {
                let (dx, dy) = (x as f32 - ICON as f32 / 2.0, y as f32 - ICON as f32 / 2.0);
                let inside = dx * dx + dy * dy < 17.0 * 17.0;
                icon.extend_from_slice(if inside { &[255, 204, 0] } else { &[20, 24, 48] });
            }
        }
        list.open_with_icons("Scripts", ["No scripts yet.", "Ask me to make one."], vec![None, Some(icon), None]);
        let scripts = [("dice", "Rolls two dice when you shake the face"), ("sun-clock", "Shows where the sun is in the sky right now"), ("pomodoro-timer-long", "Counts 25 minutes of work and 5 of rest")];
        list.set_rows(scripts.iter().enumerate().map(|(i, (name, what))| Row { key: face_core::planner::Key::Note(i as u32), text: name.to_string(), sub: what.to_string(), tint: face_core::Rgb(142, 142, 147) }).collect());
        list.render(&mut frame, &mut ras);
        save(&frame, &out.join("59_scripts.png"));
    }

    // timing over an animated sequence with blinking on
    let mut f = Face::new(cfg.clone());
    let t0 = Instant::now();
    let n = 120;
    for i in 0..n {
        let t = i as f32 * DT;
        f.update(DT, Imu { pitch: 15.0 * (t * 1.1).sin(), yaw: 25.0 * (t * 0.7).sin(), roll: 10.0 * (t * 0.5).sin() });
        f.render(&mut frame);
    }
    let per = t0.elapsed() / n;
    println!("wrote {} scenes to {}; host render+update {:?}/frame", renders, out.display(), per);
    let _ = (total, Overlay::None);
}
