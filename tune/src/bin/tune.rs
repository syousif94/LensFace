//! Tune on files, as the setup page does in the browser:
//!
//!   cargo run -p lens-tune --release -- model.bin bundle.bin out.tail take1.raw take2.raw ... -- talk1.raw ...
//!
//! Recordings are 16-bit mono at 16 kHz. Prints the report and writes the tuned layers.

use lens_tune::Tuner;
use std::{env, fs};

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let [model, bundle, out, rest @ ..] = &args[..] else { panic!("want model, bundle, out, takes, --, talk") };
    let pcm = |path: &String| -> Vec<i16> { fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}")).chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect() };
    let mut t = Tuner::new(&fs::read(model).expect("model"), &fs::read(bundle).expect("bundle")).unwrap_or_else(|e| panic!("{e}"));
    let mut talk = false;
    for path in rest {
        if path == "--" {
            talk = true;
        } else if talk {
            t.add_talk(&pcm(path));
        } else {
            eprintln!("{path}: {} words", t.add_take(&pcm(path)));
        }
    }
    let start = std::time::Instant::now();
    t.train().unwrap_or_else(|e| panic!("{e}"));
    eprintln!("trained in {:.1} s", start.elapsed().as_secs_f32());
    println!("{}", t.report);
    fs::write(out, &t.tail).expect("out");
}
