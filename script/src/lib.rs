//! Scripts the assistant writes for the face, in [Rhai](https://rhai.rs).
//!
//! A script owns the screen while it runs: it draws a frame, calls `show()` and reads the touch screen,
//! buttons and sensors in a loop of its own. Everything it can reach is behind [`Host`], which the
//! firmware gives the real board and the tests a pretend one. [`GUIDE`] is what the assistant reads
//! before writing one, so it lives next to the functions it describes.

use face_core::canvas::{self, Align, Draw};
use rhai::{Array, Dynamic, Engine, EvalAltResult, Map, Position, Scope, FLOAT, INT};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// How to write a script: the language in short and every function there is.
pub const GUIDE: &str = include_str!("guide.md");

/// Longest script, in bytes. The assistant writes them in one reply, so they are short anyway.
pub const MAX_CODE: usize = 24 * 1024;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Touch {
    pub down: bool,
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Button {
    /// Left.
    A,
    /// Right.
    B,
}

type Done<T> = Result<T, String>;

/// How long the motor runs when a button on the screen is pressed.
pub const PRESS_BUZZ: u32 = 25;
/// How much of its colour a button on the screen keeps while a finger is on it.
const PRESS_DIM: f32 = 0.55;

/// What `tap_button` remembers from one call to the next.
#[derive(Default)]
struct Presses {
    /// The frame the lifts below were read in.
    read_in: Option<u32>,
    lifts: Vec<((f32, f32), (f32, f32))>,
    /// Where the press that was last buzzed for began, so one press buzzes once.
    buzzed: Option<(f32, f32)>,
}

/// The board, as a script sees it. Calls that wait (for a frame, a reply, a recording) come back early
/// once [`stopped`](Host::stopped) is true.
pub trait Host {
    /// The user, the app or the assistant asked the script to end.
    fn stopped(&self) -> bool;
    /// The script has taken so much memory that the face is running short; it is ended.
    fn short_of_memory(&self) -> bool {
        false
    }
    /// Called every few thousand steps, to let other threads run.
    fn breathe(&self) {}
    /// Hand this frame over, and wait until the screen has taken it to draw.
    fn present(&self, list: Vec<Draw>);
    fn touch(&self) -> Touch;
    /// A tap since the last call.
    fn tap(&self) -> Option<(f32, f32)>;
    /// A swipe since the last call: "left", "right", "up" or "down".
    fn swipe(&self) -> Option<&'static str>;
    /// Where the finger came down, for as long as it stays down.
    fn press(&self) -> Option<(f32, f32)> {
        None
    }
    /// A finger lifted since the last call: where it had come down and where it left.
    fn lift(&self) -> Option<((f32, f32), (f32, f32))> {
        None
    }
    fn button(&self, b: Button) -> bool;
    /// A click since the last call.
    fn pressed(&self, b: Button) -> bool;
    /// Pitch, yaw and roll in degrees.
    fn tilt(&self) -> [f32; 3];
    /// The motion sensor as it reads now: acceleration in g and turning in degrees a second, each
    /// along the screen's right, up and out.
    fn motion(&self) -> ([f32; 3], [f32; 3]) {
        ([0.0, 0.0, 1.0], [0.0; 3])
    }
    fn battery(&self) -> Option<u8>;
    /// Loudness of the room in dBFS.
    fn mic(&self) -> f32;
    fn buzz(&self, ms: u32);
    fn led(&self, on: bool);
    fn brightness(&self, level: f32);
    fn tone(&self, hz: f32, ms: u32);
    fn say(&self, text: &str) -> Done<()>;
    fn listen(&self, secs: u32) -> Done<String>;
    fn http(&self, method: &str, url: &str, body: &str) -> Done<String>;
    fn ask(&self, question: &str) -> Done<String>;
    fn mac(&self, command: &str) -> Done<String>;
    /// A value this script saved, as JSON.
    fn load(&self, key: &str) -> Option<String>;
    fn save(&self, key: &str, json: &str) -> Done<()>;
    /// Unix seconds, and the local time zone in seconds east of UTC.
    fn now(&self) -> (i64, i32);
    fn pause(&self, ms: u32);
    fn i2c_read(&self, addr: u8, reg: u8, n: usize) -> Done<Vec<u8>>;
    fn i2c_write(&self, addr: u8, bytes: &[u8]) -> Done<()>;
    fn log(&self, line: &str);
}

type Fail = Box<EvalAltResult>;

fn fail<T>(msg: impl Into<String>) -> Result<T, Fail> {
    Err(msg.into().into())
}

/// A number given as a whole number or a decimal; scripts mix the two freely.
fn num(d: &Dynamic) -> Result<f32, Fail> {
    if let Ok(i) = d.as_int() {
        Ok(i as f32)
    } else if let Ok(f) = d.as_float() {
        Ok(f)
    } else {
        fail(format!("expected a number, got {}", d.type_name()))
    }
}

fn whole(d: &Dynamic) -> Result<i32, Fail> {
    num(d).map(|f| f as i32)
}

fn words(d: &Dynamic) -> String {
    d.to_string()
}

fn button(name: &str) -> Result<Button, Fail> {
    match name.to_ascii_lowercase().as_str() {
        "a" | "left" => Ok(Button::A),
        "b" | "right" => Ok(Button::B),
        _ => fail("the buttons are \"a\" (left) and \"b\" (right)"),
    }
}

/// Year, month, day, hour, minute, second and weekday (0 is Sunday) of Unix time `t` shifted by `offset`.
pub fn civil(t: i64, offset: i32) -> [i32; 7] {
    let t = t + offset as i64;
    let (days, secs) = (t.div_euclid(86_400), t.rem_euclid(86_400));
    // Howard Hinnant's days-to-civil
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    [year as i32, month as i32, day as i32, (secs / 3600) as i32, (secs / 60 % 60) as i32, (secs % 60) as i32, (days + 4).rem_euclid(7) as i32]
}

fn engine(host: Option<Rc<dyn Host>>) -> Engine {
    let mut e = Engine::new();
    e.set_max_call_levels(24);
    e.set_max_expr_depths(64, 32);
    // No limits on the size of strings, lists and maps: with them the engine measures every value
    // after every step, which made scripts many times slower. `Host::short_of_memory` ends a script
    // that takes too much instead.

    // whole numbers where the built-in ones want decimals
    e.register_fn("sin", |x: Dynamic| num(&x).map(f32::sin));
    e.register_fn("cos", |x: Dynamic| num(&x).map(f32::cos));
    e.register_fn("sqrt", |x: Dynamic| num(&x).map(|x| x.max(0.0).sqrt()));
    e.register_fn("atan2", |y: Dynamic, x: Dynamic| Ok::<_, Fail>(num(&y)?.atan2(num(&x)?)));
    e.register_fn("to_json", |v: Dynamic| serde_json::to_string(&v).or_else(|e| fail(e.to_string())));
    e.register_fn("parse_json", |s: &str| serde_json::from_str::<Dynamic>(s).or_else(|e| fail(format!("not JSON: {e}"))));
    e.register_fn("exit", || -> Result<(), Fail> { Err(EvalAltResult::ErrorTerminated(Dynamic::UNIT, Position::NONE).into()) });

    let Some(host) = host else {
        // checking only: nothing is called, but every name has to exist for the script to compile
        return e;
    };

    let h = host.clone();
    // this runs after every step, so it has to be nearly free
    e.on_progress(move |ops| {
        if ops & 0xff != 0 {
            return None;
        }
        if ops & 0xffff == 0 {
            h.breathe();
        }
        if h.short_of_memory() {
            return Some("memory".into());
        }
        h.stopped().then_some(Dynamic::UNIT)
    });
    let h = host.clone();
    e.on_print(move |s| h.log(s));
    let h = host.clone();
    e.on_debug(move |s, _, _| h.log(s));

    // --- drawing
    let list: Rc<RefCell<Vec<Draw>>> = Default::default();
    let push = {
        let list = list.clone();
        move |d: Draw| {
            let mut l = list.borrow_mut();
            // a script that never calls show() must not fill the memory
            if l.len() < 4000 {
                l.push(d);
            }
        }
    };
    let p = push.clone();
    let l = list.clone();
    e.register_fn("clear", move |c: &str| {
        l.borrow_mut().clear();
        p(Draw::Clear(canvas::ink(c).0));
    });
    let p = push.clone();
    let l = list.clone();
    e.register_fn("clear", move || {
        l.borrow_mut().clear();
        p(Draw::Clear(canvas::ink("black").0));
    });
    let p = push.clone();
    e.register_fn("rect", move |x: Dynamic, y: Dynamic, w: Dynamic, h: Dynamic, c: &str| -> Result<(), Fail> {
        p(Draw::Poly(canvas::rect(num(&x)?, num(&y)?, num(&w)?, num(&h)?), canvas::ink(c)));
        Ok(())
    });
    let p = push.clone();
    e.register_fn("rrect", move |x: Dynamic, y: Dynamic, w: Dynamic, h: Dynamic, r: Dynamic, c: &str| -> Result<(), Fail> {
        p(Draw::Poly(canvas::round_rect(num(&x)?, num(&y)?, num(&w)?, num(&h)?, num(&r)?), canvas::ink(c)));
        Ok(())
    });
    let p = push.clone();
    e.register_fn("circle", move |x: Dynamic, y: Dynamic, r: Dynamic, c: &str| -> Result<(), Fail> {
        p(Draw::Poly(canvas::circle(num(&x)?, num(&y)?, num(&r)?.abs()), canvas::ink(c)));
        Ok(())
    });
    let p = push.clone();
    e.register_fn("ring", move |x: Dynamic, y: Dynamic, r: Dynamic, w: Dynamic, c: &str| -> Result<(), Fail> {
        p(Draw::Poly(canvas::arc(num(&x)?, num(&y)?, num(&r)?.abs(), num(&w)?.abs(), 0.0, 360.0), canvas::ink(c)));
        Ok(())
    });
    let p = push.clone();
    e.register_fn("arc", move |x: Dynamic, y: Dynamic, r: Dynamic, w: Dynamic, a0: Dynamic, a1: Dynamic, c: &str| -> Result<(), Fail> {
        let (a0, a1) = (num(&a0)?, num(&a1)?);
        if (a1 - a0).abs() > 0.01 {
            p(Draw::Poly(canvas::arc(num(&x)?, num(&y)?, num(&r)?.abs(), num(&w)?.abs(), a0, a1), canvas::ink(c)));
        }
        Ok(())
    });
    let p = push.clone();
    e.register_fn("line", move |x0: Dynamic, y0: Dynamic, x1: Dynamic, y1: Dynamic, w: Dynamic, c: &str| -> Result<(), Fail> {
        p(Draw::Poly(canvas::line(num(&x0)?, num(&y0)?, num(&x1)?, num(&y1)?, num(&w)?), canvas::ink(c)));
        Ok(())
    });
    let p = push.clone();
    e.register_fn("poly", move |pts: Array, c: &str| -> Result<(), Fail> {
        let flat = pts.iter().map(num).collect::<Result<Vec<f32>, Fail>>()?;
        if flat.len() < 6 || flat.len() % 2 != 0 {
            return fail("poly takes [x1, y1, x2, y2, x3, y3, ...] with at least three points");
        }
        p(Draw::Poly(flat.chunks_exact(2).map(|c| (c[0], c[1])).collect(), canvas::ink(c)));
        Ok(())
    });
    for (name, is_bold) in [("text", false), ("bold", true)] {
        let write = {
            let p = push.clone();
            move |s: Dynamic, x: Dynamic, y: Dynamic, size: Dynamic, c: &str, align: &str| -> Result<(), Fail> {
                let align = match align.to_ascii_lowercase().as_str() {
                    "left" => Align::Left,
                    "right" => Align::Right,
                    _ => Align::Center,
                };
                let size = whole(&size)?.clamp(6, 100) as u32;
                p(Draw::Text { s: words(&s), x: num(&x)?, y: num(&y)?, size, bold: is_bold, align, ink: canvas::ink(c) });
                Ok(())
            }
        };
        let w = write.clone();
        e.register_fn(name, move |s: Dynamic, x: Dynamic, y: Dynamic, size: Dynamic, c: &str| w(s, x, y, size, c, "center"));
        e.register_fn(name, write);
    }
    e.register_fn("text_width", |s: Dynamic, size: Dynamic| -> Result<FLOAT, Fail> { Ok(canvas::measure(&words(&s), whole(&size)?.clamp(6, 100) as u32, false)) });
    // --- buttons on the screen: drawn, dimmed under the finger, buzzed when pressed
    let frame_no = Rc::new(Cell::new(0u32));
    let presses: Rc<RefCell<Presses>> = Default::default();
    let (h, p, f) = (host.clone(), push.clone(), frame_no.clone());
    e.register_fn("tap_button", move |label: Dynamic, x: Dynamic, y: Dynamic, w: Dynamic, ht: Dynamic, c: &str| -> Result<bool, Fail> {
        let (x, y, w, ht) = (num(&x)?, num(&y)?, num(&w)?.max(1.0), num(&ht)?.max(1.0));
        let inside = |(px, py): (f32, f32)| px >= x && px < x + w && py >= y && py < y + ht;
        let mut st = presses.borrow_mut();
        if st.read_in != Some(f.get()) {
            // lifts are read once a frame, so every button drawn in it sees them
            st.read_in = Some(f.get());
            st.lifts.clear();
            while let Some(l) = h.lift() {
                if st.lifts.len() < 8 {
                    st.lifts.push(l);
                }
            }
        }
        let began = h.press().filter(|o| inside(*o));
        let now = h.touch();
        let held = began.is_some() && now.down && inside((now.x, now.y));
        let tapped = st.lifts.iter().find(|(o, l)| inside(*o) && inside(*l)).map(|(o, _)| *o);
        // a press so short that it was never seen held still buzzes
        if let Some(o) = began.or(tapped).filter(|o| st.buzzed != Some(*o)) {
            h.buzz(PRESS_BUZZ);
            st.buzzed = Some(o);
        }
        if tapped.is_some() {
            st.buzzed = None;
        }
        let (mut fill, alpha) = canvas::ink(c);
        if held {
            let dim = |v: u8| (v as f32 * PRESS_DIM) as u8;
            fill = face_core::config::Rgb(dim(fill.0), dim(fill.1), dim(fill.2));
        }
        p(Draw::Poly(canvas::round_rect(x, y, w, ht, (w.min(ht) * 0.3).min(22.0)), (fill, alpha)));
        let s = words(&label);
        if !s.is_empty() {
            // the largest size that fits, in whichever of black and white shows on the colour
            let size = [42, 30, 24, 20, 18, 16, 14, 12].into_iter().find(|z| *z as f32 <= ht * 0.5 && canvas::measure(&s, *z, true) <= w - 12.0).unwrap_or(10);
            let light = fill.0 as u32 * 3 + fill.1 as u32 * 6 + fill.2 as u32 > 1500;
            let ink = canvas::ink(if light { "black" } else { "white" });
            p(Draw::Text { s, x: x + w / 2.0, y: y + ht / 2.0, size, bold: true, align: Align::Center, ink: (ink.0, if held { 0.7 } else { 1.0 }) });
        }
        Ok(tapped.is_some())
    });

    let (h, l) = (host.clone(), list.clone());
    e.register_fn("show", move || -> Result<(), Fail> {
        h.present(l.borrow().clone());
        frame_no.set(frame_no.get().wrapping_add(1));
        // a frame is where a script is most often stopped, so it ends here and not some steps later
        if h.stopped() {
            return Err(EvalAltResult::ErrorTerminated(Dynamic::UNIT, Position::NONE).into());
        }
        Ok(())
    });

    // --- input
    let h = host.clone();
    e.register_fn("touch", move || {
        let t = h.touch();
        let mut m = Map::new();
        m.insert("down".into(), t.down.into());
        m.insert("x".into(), (t.x as INT).into());
        m.insert("y".into(), (t.y as INT).into());
        m
    });
    let h = host.clone();
    e.register_fn("tap", move || match h.tap() {
        Some((x, y)) => {
            let mut m = Map::new();
            m.insert("x".into(), (x as INT).into());
            m.insert("y".into(), (y as INT).into());
            Dynamic::from_map(m)
        }
        None => Dynamic::UNIT,
    });
    let h = host.clone();
    e.register_fn("swipe", move || h.swipe().unwrap_or(""));
    let h = host.clone();
    e.register_fn("button", move |b: &str| button(b).map(|b| h.button(b)));
    let h = host.clone();
    e.register_fn("pressed", move |b: &str| button(b).map(|b| h.pressed(b)));
    let axes = |[x, y, z]: [f32; 3]| {
        let mut m = Map::new();
        m.insert("x".into(), x.into());
        m.insert("y".into(), y.into());
        m.insert("z".into(), z.into());
        m
    };
    let h = host.clone();
    e.register_fn("accel", move || axes(h.motion().0));
    let h = host.clone();
    e.register_fn("gyro", move || axes(h.motion().1));
    let h = host.clone();
    e.register_fn("tilt", move || {
        let [pitch, yaw, roll] = h.tilt();
        let mut m = Map::new();
        m.insert("pitch".into(), pitch.into());
        m.insert("yaw".into(), yaw.into());
        m.insert("roll".into(), roll.into());
        m
    });
    let h = host.clone();
    e.register_fn("mic", move || h.mic());
    let h = host.clone();
    e.register_fn("battery", move || h.battery().map_or(-1, INT::from));

    // --- output and time
    let h = host.clone();
    e.register_fn("buzz", move |ms: Dynamic| whole(&ms).map(|ms| h.buzz(ms.clamp(0, 5000) as u32)));
    let h = host.clone();
    e.register_fn("tone", move |hz: Dynamic, ms: Dynamic| -> Result<(), Fail> {
        h.tone(num(&hz)?.clamp(20.0, 7000.0), whole(&ms)?.clamp(0, 10_000) as u32);
        Ok(())
    });
    let h = host.clone();
    e.register_fn("say", move |s: Dynamic| h.say(&words(&s)).or_else(fail));
    let h = host.clone();
    e.register_fn("listen", move |secs: Dynamic| h.listen(whole(&secs)?.clamp(1, 20) as u32).or_else(fail));
    let h = host.clone();
    e.register_fn("led", move |on: bool| h.led(on));
    let h = host.clone();
    e.register_fn("brightness", move |v: Dynamic| num(&v).map(|v| h.brightness(v.clamp(0.02, 1.0))));
    let h = host.clone();
    e.register_fn("sleep", move |ms: Dynamic| whole(&ms).map(|ms| h.pause(ms.max(0) as u32)));
    let began = std::time::Instant::now();
    e.register_fn("millis", move || began.elapsed().as_millis() as INT);
    let h = host.clone();
    e.register_fn("now", move || h.now().0 as INT);
    let h = host.clone();
    e.register_fn("clock", move || {
        let (t, offset) = h.now();
        let mut m = Map::new();
        for (k, v) in ["year", "month", "day", "hour", "minute", "second", "weekday"].into_iter().zip(civil(t, offset)) {
            m.insert(k.into(), v.into());
        }
        m
    });
    let seed = Rc::new(Cell::new(host.now().0 as u32 ^ 0x9e37_79b9 | 1));
    let next = move || {
        let mut x = seed.get();
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        seed.set(x);
        x
    };
    let n = next.clone();
    e.register_fn("rand", move |below: Dynamic| whole(&below).map(|b| (n() % b.max(1) as u32) as INT));
    e.register_fn("rand_float", move || (next() >> 8) as f32 / (1u32 << 24) as f32);

    // --- the network and the rest
    let h = host.clone();
    e.register_fn("http_get", move |url: &str| h.http("GET", url, "").or_else(fail));
    let h = host.clone();
    e.register_fn("http_post", move |url: &str, body: Dynamic| {
        let body = if body.is_string() { words(&body) } else { serde_json::to_string(&body).unwrap_or_default() };
        h.http("POST", url, &body).or_else(fail)
    });
    let h = host.clone();
    e.register_fn("ask", move |q: Dynamic| h.ask(&words(&q)).or_else(fail));
    let h = host.clone();
    e.register_fn("mac", move |c: &str| h.mac(c).or_else(fail));
    let h = host.clone();
    e.register_fn("load", move |key: &str| h.load(key).and_then(|j| serde_json::from_str::<Dynamic>(&j).ok()).unwrap_or(Dynamic::UNIT));
    let h = host.clone();
    e.register_fn("save", move |key: &str, v: Dynamic| -> Result<(), Fail> {
        let json = serde_json::to_string(&v).or_else(|e| fail(e.to_string()))?;
        h.save(key, &json).or_else(fail)
    });
    let h = host.clone();
    e.register_fn("i2c_read", move |addr: INT, reg: INT, n: INT| -> Result<Array, Fail> {
        let bytes = h.i2c_read(addr as u8, reg as u8, n.clamp(1, 64) as usize).or_else(fail)?;
        Ok(bytes.into_iter().map(|b| Dynamic::from(b as INT)).collect())
    });
    let h = host;
    e.register_fn("i2c_write", move |addr: INT, bytes: Array| -> Result<(), Fail> {
        let bytes = bytes.iter().map(|b| whole(b).map(|b| b as u8)).collect::<Result<Vec<u8>, Fail>>()?;
        h.i2c_write(addr as u8, &bytes).or_else(fail)
    });
    e
}

/// What went wrong, with the line it went wrong on.
fn explain(e: &EvalAltResult) -> String {
    let e = e.to_string();
    e.strip_prefix("Runtime error: ").unwrap_or(&e).to_string()
}

/// Whether `code` is a script that can start: its syntax, and that it isn't too long. What it calls
/// is only found out when it runs.
pub fn check(code: &str) -> Result<(), String> {
    if code.trim().is_empty() {
        return Err("the script is empty".into());
    }
    if code.len() > MAX_CODE {
        return Err(format!("the script is {} bytes; the most is {MAX_CODE}", code.len()));
    }
    engine(None).compile(code).map(|_| ()).map_err(|e| e.to_string())
}

/// Run `code` until it ends, fails or is stopped. Being stopped is not a failure.
pub fn run(code: &str, host: Rc<dyn Host>) -> Result<(), String> {
    let e = engine(Some(host));
    let ast = e.compile(code).map_err(|e| e.to_string())?;
    match e.run_ast_with_scope(&mut Scope::new(), &ast) {
        Ok(()) => Ok(()),
        Err(err) => match *err {
            EvalAltResult::ErrorTerminated(ref why, _) if why.is_string() => Err("It used too much memory".into()),
            EvalAltResult::ErrorTerminated(..) => Ok(()),
            _ => Err(explain(&err)),
        },
    }
}

#[cfg(test)]
mod tests;
