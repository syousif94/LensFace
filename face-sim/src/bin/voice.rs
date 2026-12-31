//! Run recorded or simulated sound through the face's echo canceller and wake word, as the device does.
//!
//!   cargo run -p face-sim --release --bin voice -- [--model wake.bin] [--delay N] [--audio] jobs.tsv
//!
//! Each line of the jobs file is `mic.raw <tab> far.raw <tab> out [<tab> delay]`, sound being 16-bit mono at 16 kHz
//! and `far.raw` what the speaker was given while `mic.raw` was recorded (`-` for nothing). It writes
//! `out.feat` (40 little-endian floats per 16 ms block: the network's inputs), `out.score` (a float per
//! block: the wake word's score, or -1 where there was none) and, with `--audio`, `out.raw`, the
//! microphone without the echo. `wake/` trains the network from the `.feat` files.

use face_core::aec::{EchoCanceller, BLOCK};
use face_core::wake::{Features, Net, MODEL};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::{env, fs, time::Instant};

fn pcm(path: &str) -> Vec<i16> {
    let raw = fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"));
    raw.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect()
}

fn floats(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|f| f.to_le_bytes()).collect()
}

fn main() {
    let mut args = env::args().skip(1);
    let (mut model, mut delay, mut audio, mut jobs) = (None, 0usize, false, None);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--model" => model = args.next(),
            "--delay" => delay = args.next().and_then(|d| d.parse().ok()).expect("--delay samples"),
            "--audio" => audio = true,
            _ => jobs = Some(a),
        }
    }
    let blob = model.map_or(MODEL.to_vec(), |m| fs::read(&m).unwrap_or_else(|e| panic!("{m}: {e}")));
    Net::parse(&blob).expect("not a wake word model");
    let list = fs::read_to_string(jobs.expect("a jobs file")).expect("jobs file");
    let jobs: Vec<Vec<&str>> = list.lines().filter(|l| !l.trim().is_empty()).map(|l| l.split('\t').collect()).collect();
    let (next, blocks, start) = (AtomicUsize::new(0), AtomicUsize::new(0), Instant::now());
    std::thread::scope(|s| {
        for _ in 0..std::thread::available_parallelism().map_or(4, |n| n.get()) {
            s.spawn(|| loop {
                let Some(job) = jobs.get(next.fetch_add(1, Ordering::Relaxed)) else { return };
                let [mic, far, out, ref rest @ ..] = job[..] else { panic!("want mic, far and out on a line") };
                let delay = rest.first().map_or(delay, |d| d.parse().expect("delay in samples"));
                let mic = pcm(mic);
                let far = if far == "-" { vec![0; mic.len()] } else { pcm(far) };
                let mut canceller = EchoCanceller::new(delay);
                let mut features = Features::new();
                let mut net = Net::parse(&blob).unwrap();
                let (mut clean, mut echo) = ([0i16; BLOCK], [0f32; BLOCK]);
                let (mut feat, mut score, mut sound) = (Vec::new(), Vec::new(), Vec::new());
                for (m, f) in mic.chunks_exact(BLOCK).zip(far.chunks_exact(BLOCK)) {
                    canceller.process(m, f, &mut clean, &mut echo);
                    let frame = features.push(&clean, (!canceller.idle()).then_some((&echo[..], canceller.leak())));
                    score.push(net.push(&frame).unwrap_or(-1.0));
                    feat.extend(frame);
                    if audio {
                        sound.extend(clean.iter().flat_map(|s| s.to_le_bytes()));
                    }
                }
                blocks.fetch_add(score.len(), Ordering::Relaxed);
                fs::write(format!("{out}.feat"), floats(&feat)).unwrap();
                fs::write(format!("{out}.score"), floats(&score)).unwrap();
                if audio {
                    fs::write(format!("{out}.raw"), sound).unwrap();
                }
            });
        }
    });
    let secs = blocks.load(Ordering::Relaxed) as f32 * BLOCK as f32 / 16_000.0;
    eprintln!("{} files, {secs:.0} s of sound in {:.1} s", jobs.len(), start.elapsed().as_secs_f32());
}
