//! Runs a script as the face would, without one: a tap and a click of each button are played to it,
//! and the frame it has drawn after a number of frames is saved as a PNG with the round glass masked.
//!
//!   cargo run -p face-sim --bin script-demo -- counter.rhai out.png [frames]
//!
//! What needs the network, the Mac or the speaker answers with a stand-in, so a script's drawing and
//! logic can be checked here before it goes on a face.

use face_core::canvas::{Canvas, Draw};
use face_core::raster::{Frame, Raster};
use lens_script::{Button, Host, Touch};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

struct Desk {
    frames: Cell<usize>,
    want: usize,
    last: RefCell<Vec<Draw>>,
    kept: RefCell<HashMap<String, String>>,
}

impl Host for Desk {
    fn stopped(&self) -> bool {
        self.frames.get() >= self.want
    }
    fn present(&self, list: Vec<Draw>) {
        self.frames.set(self.frames.get() + 1);
        *self.last.borrow_mut() = list;
    }
    fn touch(&self) -> Touch {
        Touch::default()
    }
    fn tap(&self) -> Option<(f32, f32)> {
        (self.frames.get() == 2).then_some((233.0, 233.0))
    }
    fn swipe(&self) -> Option<&'static str> {
        None
    }
    fn button(&self, _: Button) -> bool {
        false
    }
    fn pressed(&self, b: Button) -> bool {
        self.frames.get() == if b == Button::B { 4 } else { usize::MAX }
    }
    fn tilt(&self) -> [f32; 3] {
        [0.0; 3]
    }
    fn battery(&self) -> Option<u8> {
        Some(80)
    }
    fn mic(&self) -> f32 {
        -50.0
    }
    fn buzz(&self, _: u32) {}
    fn led(&self, _: bool) {}
    fn brightness(&self, _: f32) {}
    fn tone(&self, _: f32, _: u32) {}
    fn say(&self, text: &str) -> Result<(), String> {
        println!("says: {text}");
        Ok(())
    }
    fn listen(&self, _: u32) -> Result<String, String> {
        Ok("hello".into())
    }
    fn http(&self, _: &str, url: &str, _: &str) -> Result<String, String> {
        Err(format!("no network here ({url})"))
    }
    fn ask(&self, q: &str) -> Result<String, String> {
        Ok(format!("(an answer to: {q})"))
    }
    fn mac(&self, c: &str) -> Result<String, String> {
        Ok(format!("(what `{c}` printed)"))
    }
    fn load(&self, key: &str) -> Option<String> {
        self.kept.borrow().get(key).cloned()
    }
    fn save(&self, key: &str, json: &str) -> Result<(), String> {
        self.kept.borrow_mut().insert(key.into(), json.into());
        Ok(())
    }
    fn now(&self) -> (i64, i32) {
        (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64), 0)
    }
    fn pause(&self, _: u32) {}
    fn i2c_read(&self, _: u8, _: u8, n: usize) -> Result<Vec<u8>, String> {
        Ok(vec![0; n])
    }
    fn i2c_write(&self, _: u8, _: &[u8]) -> Result<(), String> {
        Ok(())
    }
    fn log(&self, line: &str) {
        println!("{line}");
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (Some(script), Some(out)) = (args.get(1), args.get(2)) else {
        eprintln!("usage: script-demo <script.rhai> <out.png> [frames]");
        std::process::exit(2);
    };
    let code = std::fs::read_to_string(script).expect("read the script");
    let desk = Rc::new(Desk { frames: Cell::new(0), want: args.get(3).and_then(|n| n.parse().ok()).unwrap_or(8), last: Default::default(), kept: Default::default() });
    if let Err(e) = lens_script::check(&code).and_then(|()| lens_script::run(&code, desk.clone())) {
        eprintln!("{e}");
        std::process::exit(1);
    }
    let (mut frame, mut ras) = (Frame::new(466, 466), Raster::new());
    Canvas::new().render(desk.last.borrow().clone(), &mut frame, &mut ras);
    // what is outside the round glass isn't seen
    for (i, p) in frame.px.iter_mut().enumerate() {
        let (x, y) = ((i % 466) as f32 - 232.5, (i / 466) as f32 - 232.5);
        if x * x + y * y > 233.0 * 233.0 {
            *p = [40, 40, 40];
        }
    }
    let file = std::fs::File::create(out).expect("create the png");
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), 466, 466);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let data: Vec<u8> = frame.px.iter().flat_map(|p| p.iter().copied()).collect();
    enc.write_header().unwrap().write_image_data(&data).unwrap();
    println!("{} frames; the last is in {out}", desk.frames.get());
}
