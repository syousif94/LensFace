use super::*;
use face_core::raster::{Frame, Raster};
use std::collections::HashMap;

/// A board that isn't there: it plays back taps and clicks, keeps what was drawn and said, and stops
/// the script after a number of frames.
#[derive(Default)]
struct Pretend {
    frames: RefCell<Vec<Vec<Draw>>>,
    stop_after: usize,
    taps: RefCell<Vec<(f32, f32)>>,
    /// Where a finger is down and came down, for the frames in the range.
    finger: Cell<Option<(usize, usize, f32, f32)>>,
    lifts: RefCell<Vec<((f32, f32), (f32, f32))>>,
    clicks: RefCell<Vec<Button>>,
    kept: RefCell<HashMap<String, String>>,
    log: RefCell<Vec<String>>,
    buzzed: Cell<u32>,
    steps: Cell<u32>,
}

impl Pretend {
    fn stopping_after(frames: usize) -> Rc<Self> {
        Rc::new(Self { stop_after: frames, ..Default::default() })
    }
}

impl Host for Pretend {
    fn stopped(&self) -> bool {
        self.frames.borrow().len() >= self.stop_after
    }
    fn breathe(&self) {
        self.steps.set(self.steps.get() + 1);
    }
    fn present(&self, list: Vec<Draw>) {
        self.frames.borrow_mut().push(list);
    }
    fn touch(&self) -> Touch {
        match self.press() {
            Some((x, y)) => Touch { down: true, x, y },
            None if self.finger.get().is_some() => Touch::default(),
            None => Touch { down: true, x: 100.0, y: 200.0 },
        }
    }
    fn press(&self) -> Option<(f32, f32)> {
        let n = self.frames.borrow().len();
        self.finger.get().filter(|f| (f.0..f.1).contains(&n)).map(|f| (f.2, f.3))
    }
    fn lift(&self) -> Option<((f32, f32), (f32, f32))> {
        // the finger of `finger` lifts where it came down, once its frames are over
        if let Some(f) = self.finger.get().filter(|f| self.frames.borrow().len() >= f.1) {
            self.finger.set(None);
            return Some(((f.2, f.3), (f.2, f.3)));
        }
        self.lifts.borrow_mut().pop()
    }
    fn tap(&self) -> Option<(f32, f32)> {
        self.taps.borrow_mut().pop()
    }
    fn swipe(&self) -> Option<&'static str> {
        None
    }
    fn button(&self, _: Button) -> bool {
        false
    }
    fn pressed(&self, b: Button) -> bool {
        let mut c = self.clicks.borrow_mut();
        c.iter().position(|x| *x == b).map(|i| c.remove(i)).is_some()
    }
    fn tilt(&self) -> [f32; 3] {
        [1.5, 0.0, -3.0]
    }
    fn battery(&self) -> Option<u8> {
        Some(87)
    }
    fn mic(&self) -> f32 {
        -48.0
    }
    fn buzz(&self, ms: u32) {
        self.buzzed.set(self.buzzed.get() + ms);
    }
    fn led(&self, _: bool) {}
    fn brightness(&self, _: f32) {}
    fn tone(&self, _: f32, _: u32) {}
    fn say(&self, text: &str) -> Done<()> {
        self.log.borrow_mut().push(format!("said {text}"));
        Ok(())
    }
    fn listen(&self, _: u32) -> Done<String> {
        Ok("hello there".into())
    }
    fn http(&self, method: &str, url: &str, body: &str) -> Done<String> {
        match url {
            "http://ok/" => Ok(format!("{{\"method\":\"{method}\",\"n\":3,\"sent\":{}}}", if body.is_empty() { "null" } else { body })),
            _ => Err("Can't reach the server".into()),
        }
    }
    fn ask(&self, q: &str) -> Done<String> {
        Ok(format!("you asked {q}"))
    }
    fn mac(&self, c: &str) -> Done<String> {
        Ok(format!("ran {c}"))
    }
    fn load(&self, key: &str) -> Option<String> {
        self.kept.borrow().get(key).cloned()
    }
    fn save(&self, key: &str, json: &str) -> Done<()> {
        self.kept.borrow_mut().insert(key.into(), json.into());
        Ok(())
    }
    fn now(&self) -> (i64, i32) {
        (1_798_761_600, -6 * 3600) // 2027-01-01 00:00 UTC
    }
    fn pause(&self, _: u32) {}
    fn i2c_read(&self, _: u8, reg: u8, n: usize) -> Done<Vec<u8>> {
        Ok(vec![reg; n])
    }
    fn i2c_write(&self, _: u8, _: &[u8]) -> Done<()> {
        Ok(())
    }
    fn log(&self, line: &str) {
        self.log.borrow_mut().push(line.into());
    }
}

/// Run to the end and return what the script printed.
fn printed(code: &str) -> Vec<String> {
    let h = Pretend::stopping_after(usize::MAX);
    run(code, h.clone()).unwrap();
    let log = h.log.borrow().clone();
    log
}

#[test]
fn the_example_in_the_guide_runs_and_draws() {
    let example = GUIDE.split("Example:\n").nth(1).unwrap();
    check(example).unwrap();
    let h = Pretend::stopping_after(5);
    // two presses of the button on the screen, too short to be seen held
    h.lifts.borrow_mut().extend([((200.0, 300.0), (201.0, 301.0)), ((250.0, 330.0), (250.0, 330.0))]);
    h.clicks.borrow_mut().push(Button::B);
    assert_eq!(run(example, h.clone()), Ok(()));
    assert_eq!(h.frames.borrow().len(), 5);
    // both lifts come in one frame and are one press of the button there; with the click of the
    // right button that is two, and the press on the screen buzzed
    assert_eq!(h.kept.borrow()["count"], "2");
    assert_eq!(h.buzzed.get(), PRESS_BUZZ);
    let last = h.frames.borrow().last().unwrap().clone();
    assert!(matches!(last[0], Draw::Clear(_)));
    assert!(last.iter().any(|d| matches!(d, Draw::Text { s, size: 62, bold: true, .. } if s == "2")));
    // a frame holds one frame's shapes, not every frame's so far
    assert_eq!(last.len(), 6);
    let (mut canvas, mut f, mut ras) = (canvas::Canvas::new(), Frame::new(466, 466), Raster::new());
    assert_eq!(canvas.render(last.clone(), &mut f, &mut ras), Some((0, 465)));
    assert_ne!(f.get(233, 33), [0; 3]);

    // the count is there the next time it runs
    let again = Pretend::stopping_after(1);
    again.kept.borrow_mut().insert("count".into(), "3".into());
    run(example, again.clone()).unwrap();
    assert!(again.frames.borrow()[0].iter().any(|d| matches!(d, Draw::Text { s, .. } if s == "3")));
}

#[test]
fn a_button_on_the_screen_dims_under_the_finger_and_buzzes_once() {
    let code = r##"
        let taps = 0;
        loop {
            clear("black");
            if tap_button("Go", 100, 100, 200, 80, "#c86432") { taps += 1; }
            if tap_button("No", 100, 300, 200, 80, "blue") { taps += 100; }
            if taps > 0 { print(taps); taps = 0; }
            show();
        }
    "##;
    let h = Pretend::stopping_after(6);
    // the finger is on "Go" while frames 1 to 3 are made, and has lifted when frame 4 is
    h.finger.set(Some((1, 4, 150.0, 140.0)));
    let fill = |frame: &Vec<Draw>, nth: usize| match &frame[nth] {
        Draw::Poly(_, ink) => ink.0,
        _ => panic!("not a shape"),
    };
    assert_eq!(run(code, h.clone()), Ok(()));
    let frames = h.frames.borrow();
    assert_eq!(fill(&frames[0], 1), face_core::config::Rgb(200, 100, 50));
    assert_eq!(fill(&frames[1], 1), face_core::config::Rgb(110, 55, 27));
    assert_eq!(fill(&frames[3], 1), face_core::config::Rgb(110, 55, 27));
    assert_eq!(fill(&frames[4], 1), face_core::config::Rgb(200, 100, 50));
    // the other button never changed, and one press is one buzz
    assert!(frames.iter().all(|f| fill(f, 3) == face_core::config::Rgb(10, 132, 255)));
    assert_eq!(h.buzzed.get(), PRESS_BUZZ);
    // it counted once, when the finger lifted
    assert_eq!(*h.log.borrow(), ["1"]);
}

/// The game kept as an example of a script written for speed: it starts, and draws its bricks.
#[test]
fn the_example_game_runs() {
    let board = Pretend::stopping_after(6);
    run(include_str!("../examples/brick-breaker.rhai"), board.clone()).unwrap();
    let frames = board.frames.borrow();
    assert_eq!(frames.len(), 6);
    // the ring, three walls, twenty bricks with a highlight each, the paddle and the ball, two lines of
    // text and the panel that says how to serve
    assert!(frames[5].len() > 50, "{} shapes", frames[5].len());
}

#[test]
fn what_the_guide_says_about_the_language_is_true() {
    let out = printed(
        r#"
        let map = #{ score: 0, best: 5 };
        map.score += 1;
        let list = [1, 2, 3];
        list.push(4);
        fn area(w, h) { w * h }
        print("a" + 1);
        print(`score ${map.score} of ${list.len()}`);
        print(7 / 2);
        print(7.0 / 2);
        print(to_int(3.7) + area(2, 3));
        print(min(2, 5) + max(2, 5) + abs(-1));
        print(sqrt(16) + sin(0) + cos(0.0));
        print("lens".to_upper() + "lens".len());
        let total = 0;
        for i in 0..4 { total += i; }
        for item in list { total += item; }
        print(total);
        let t = tap();
        if t == () { print("no tap"); }
        print(if swipe() == "" { "no swipe" } else { "swipe" });
        print(PI() > 3.14);
        "#,
    );
    assert_eq!(out, ["a1", "score 1 of 4", "3", "3.5", "9", "8", "5.0", "LENS4", "16", "no tap", "no swipe", "true"]);
}

#[test]
fn the_board_answers_through_the_host() {
    let out = printed(
        r#"
        let t = touch();
        print(`${t.down} ${t.x} ${t.y}`);
        print(tilt().roll);
        print(accel().z + gyro().x);
        print(battery());
        print(mic());
        let c = clock();
        print(`${c.year}-${c.month}-${c.day} ${c.hour}:${c.minute} day ${c.weekday}`);
        print(now());
        let r = parse_json(http_get("http://ok/"));
        print(r.method + r.n);
        print(parse_json(http_post("http://ok/", #{ a: [1, 2] })).sent.a[1]);
        try { http_get("http://nowhere/"); } catch (e) { print(`failed: ${e}`); }
        print(ask("why"));
        print(mac("ls"));
        print(listen(3));
        say("done");
        save("seen", #{ names: ["a", "b"], n: 2 });
        print(load("seen").names[1]);
        print(load("nothing") == ());
        print(i2c_read(0x15, 0xA7, 2));
        i2c_write(0x15, [0xFE, 1]);
        print(to_json([1, "two"]));
        let n = rand(6);
        print(n >= 0 && n < 6 && rand_float() < 1.0);
        print(text_width("wide words", 24) > text_width("wide words", 10));
        print(button("a") || pressed("right"));
        "#,
    );
    assert_eq!(
        out,
        [
            "true 100 200", "-3.0", "1.0", "87", "-48.0", "2026-12-31 18:0 day 4", "1798761600", "GET3", "2",
            "failed: Can't reach the server", "you asked why", "ran ls", "hello there", "said done", "b", "true",
            "[167, 167]", "[1,\"two\"]", "true", "true", "false"
        ]
    );
}

#[test]
fn mistakes_come_back_with_their_line() {
    let syntax = check("let x = 1;\nlet y = ;\nshow();").unwrap_err();
    assert!(syntax.contains("line 2"), "{syntax}");
    assert!(check("").is_err());
    assert!(check(&"// long\n".repeat(4000)).unwrap_err().contains("the most is"));
    // a function that doesn't exist is only found when it runs
    assert_eq!(check("clear(\"black\");\nsparkle(3);"), Ok(()));
    let missing = run("clear(\"black\");\nsparkle(3);", Pretend::stopping_after(9)).unwrap_err();
    assert!(missing.contains("sparkle") && missing.contains("line 2"), "{missing}");
    let wrong = run("circle(\"middle\", 2, 3, \"red\");", Pretend::stopping_after(9)).unwrap_err();
    assert!(wrong.contains("expected a number"), "{wrong}");
    let thrown = run("let x = 1;\nhttp_get(\"http://nowhere/\");", Pretend::stopping_after(9)).unwrap_err();
    assert!(thrown.contains("Can't reach the server") && thrown.contains("line 2"), "{thrown}");
}

#[test]
fn a_script_that_never_shows_a_frame_can_still_be_stopped() {
    let h = Pretend::stopping_after(usize::MAX);
    // stop once it has let other threads run a few times
    struct Stopper(Rc<Pretend>);
    impl Host for Stopper {
        fn stopped(&self) -> bool {
            self.0.steps.get() >= 3
        }
        fn breathe(&self) {
            self.0.breathe()
        }
        fn present(&self, l: Vec<Draw>) {
            self.0.present(l)
        }
        fn touch(&self) -> Touch {
            self.0.touch()
        }
        fn tap(&self) -> Option<(f32, f32)> {
            None
        }
        fn swipe(&self) -> Option<&'static str> {
            None
        }
        fn button(&self, _: Button) -> bool {
            false
        }
        fn pressed(&self, _: Button) -> bool {
            false
        }
        fn tilt(&self) -> [f32; 3] {
            [0.0; 3]
        }
        fn battery(&self) -> Option<u8> {
            None
        }
        fn mic(&self) -> f32 {
            0.0
        }
        fn buzz(&self, _: u32) {}
        fn led(&self, _: bool) {}
        fn brightness(&self, _: f32) {}
        fn tone(&self, _: f32, _: u32) {}
        fn say(&self, _: &str) -> Done<()> {
            Ok(())
        }
        fn listen(&self, _: u32) -> Done<String> {
            Ok(String::new())
        }
        fn http(&self, _: &str, _: &str, _: &str) -> Done<String> {
            Ok(String::new())
        }
        fn ask(&self, _: &str) -> Done<String> {
            Ok(String::new())
        }
        fn mac(&self, _: &str) -> Done<String> {
            Ok(String::new())
        }
        fn load(&self, _: &str) -> Option<String> {
            None
        }
        fn save(&self, _: &str, _: &str) -> Done<()> {
            Ok(())
        }
        fn now(&self) -> (i64, i32) {
            (0, 0)
        }
        fn pause(&self, _: u32) {}
        fn i2c_read(&self, _: u8, _: u8, _: usize) -> Done<Vec<u8>> {
            Ok(Vec::new())
        }
        fn i2c_write(&self, _: u8, _: &[u8]) -> Done<()> {
            Ok(())
        }
        fn log(&self, _: &str) {}
    }
    assert_eq!(run("let n = 0; loop { n += 1; }", Rc::new(Stopper(h.clone()))), Ok(()));
    assert_eq!(run("clear(); show(); exit(); show();", h.clone()), Ok(()));
    assert_eq!(h.frames.borrow().len(), 1);
    // shapes drawn without ever showing a frame don't pile up without end
    let many = Pretend::stopping_after(1);
    run("for i in 0..9000 { rect(0, 0, 1, 1, \"red\"); } show();", many.clone()).unwrap();
    assert_eq!(many.frames.borrow()[0].len(), 4000);
}

#[test]
fn dates_come_out_right() {
    assert_eq!(civil(0, 0), [1970, 1, 1, 0, 0, 0, 4]);
    assert_eq!(civil(1_798_761_600, 0), [2027, 1, 1, 0, 0, 0, 5]);
    assert_eq!(civil(1_709_210_096, 3600), [2024, 2, 29, 13, 34, 56, 4]);
}
