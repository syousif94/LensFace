//! Tune the wake word to one person's voice.
//!
//! The network in `face-core/src/wake.bin` was trained on synthetic voices. Here its last two layers are
//! trained a little further on recordings of the owner saying the word, made through the face's own
//! microphone, while everything before them stays as it is. Those layers see one vector per score, so
//! the recordings are turned into such vectors once, by the firmware's own code, and the training is
//! a small two-layer network on top of them. To keep it from forgetting everybody else, and from
//! starting to wake at anything the owner says, it is trained at the same time on a bundle of vectors
//! from the simulated data (`wake/train.py` writes it): the sounds the network finds hardest to
//! reject, ordinary ones, and other people's wake words.
//!
//! The setup page runs this as WebAssembly (see the exports at the end); `src/bin/tune.rs` runs it on
//! files.

use face_core::aec::BLOCK;
use face_core::wake::{Features, Net};

const RATE: usize = 16_000;
/// Scores come every this many blocks.
const STRIDE: usize = 4;
/// Blocks after a score during which the firmware can't wake again, in scores.
const REST: usize = 23;

/// One recording as the last two layers see it: a vector per score, and the block each came at.
struct Stream {
    at: Vec<usize>,
    emb: Vec<f32>,
}

/// A recording of the wake word said several times, at each of the four ways its blocks can fall on
/// the network's stride.
struct Take {
    phases: Vec<Stream>,
    /// First and last block of each word.
    words: Vec<(usize, usize)>,
}

/// The two layers: `dim` to `dim` with a ReLU, then to one score.
#[derive(Clone)]
struct Head {
    dim: usize,
    w1: Vec<f32>,
    b1: Vec<f32>,
    w2: Vec<f32>,
    b2: f32,
}

impl Head {
    fn logit(&self, e: &[f32], hidden: &mut [f32]) -> f32 {
        let mut z = self.b2;
        for (j, h) in hidden.iter_mut().enumerate() {
            let row = &self.w1[j * self.dim..][..self.dim];
            *h = (self.b1[j] + row.iter().zip(e).map(|(w, x)| w * x).sum::<f32>()).max(0.0);
            z += self.w2[j] * *h;
        }
        z
    }

    /// As the firmware will run it: each row of weights in 8 bits.
    fn rounded(&self) -> Head {
        let mut q = self.clone();
        for row in q.w1.chunks_mut(self.dim).chain(core::iter::once(&mut q.w2[..])) {
            let step = row.iter().fold(1e-12f32, |m, v| m.max(v.abs())) / 127.0;
            row.iter_mut().for_each(|v| *v = (*v / step).round() * step);
        }
        q
    }

    fn params(&mut self) -> impl Iterator<Item = &mut f32> {
        self.w1.iter_mut().chain(self.b1.iter_mut()).chain(self.w2.iter_mut()).chain(core::iter::once(&mut self.b2))
    }
}

pub struct Tuner {
    model: Vec<u8>,
    threshold: f32,
    head: Head,
    dim: usize,
    /// The bundle: vectors that must not wake, then ones that must.
    others_no: Vec<f32>,
    others_yes: Vec<f32>,
    takes: Vec<Take>,
    talk: Vec<Stream>,
    pub report: String,
    pub tail: Vec<u8>,
}

fn word(b: &[u8], at: usize) -> Option<usize> {
    b.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
}

fn floats(b: &[u8]) -> Vec<f32> {
    b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
}

impl Tuner {
    /// `model` is the face's network and `bundle` the vectors that go with it.
    pub fn new(model: &[u8], bundle: &[u8]) -> Result<Self, &'static str> {
        let net = Net::parse(model).ok_or("not a wake word network")?;
        let tail = Net::tail(model).ok_or("this network's last layers can't be tuned")?;
        let t = &model[tail];
        let dim = word(t, 12).unwrap();
        if word(t, 16) != Some(dim) {
            return Err("this network's last layers can't be tuned");
        }
        let second = 24 + 4 * dim * (dim + 1);
        let w = floats(&t[24..second]);
        let last = floats(&t[second + 24..]);
        let head = Head { dim, w1: w[..dim * dim].to_vec(), b1: w[dim * dim..].to_vec(), w2: last[..dim].to_vec(), b2: last[dim] };
        if bundle.get(..4) != Some(b"LFB1") || word(bundle, 4) != Some(dim) {
            return Err("the bundle doesn't belong to this network");
        }
        let (no, yes) = (word(bundle, 8).ok_or("short bundle")?, word(bundle, 12).ok_or("short bundle")?);
        let scale = f32::from_bits(word(bundle, 16).ok_or("short bundle")? as u32);
        let data = bundle.get(20..20 + (no + yes) * dim).ok_or("short bundle")?;
        let vectors: Vec<f32> = data.iter().map(|&b| b as f32 * scale).collect();
        let (others_no, others_yes) = (vectors[..no * dim].to_vec(), vectors[no * dim..].to_vec());
        Ok(Self { model: model.to_vec(), threshold: net.threshold, head, dim, others_no, others_yes, takes: Vec::new(), talk: Vec::new(), report: String::new(), tail: Vec::new() })
    }

    fn stream(&self, pcm: &[i16]) -> Stream {
        let mut net = Net::parse(&self.model).unwrap();
        let mut features = Features::new();
        let mut s = Stream { at: Vec::new(), emb: Vec::new() };
        for (i, block) in pcm.chunks_exact(BLOCK).enumerate() {
            if net.push(&features.push(block, None)).is_some() {
                s.at.push(i);
                s.emb.extend_from_slice(net.tail_input());
            }
        }
        s
    }

    /// A recording of the wake word said several times with pauses between. Returns how many were found.
    pub fn add_take(&mut self, pcm: &[i16]) -> usize {
        let words = words(pcm);
        if !words.is_empty() {
            let phases = (0..STRIDE).map(|p| self.stream(&pcm[(p * BLOCK).min(pcm.len())..])).collect();
            self.takes.push(Take { phases, words: words.clone() });
        }
        words.len()
    }

    /// A recording of ordinary talk or of the room, in which the wake word is not said.
    pub fn add_talk(&mut self, pcm: &[i16]) {
        let s = self.stream(pcm);
        self.talk.push(s);
    }

    /// Words recorded so far.
    pub fn words(&self) -> usize {
        self.takes.iter().map(|t| t.words.len()).sum()
    }

    /// Train, and leave the result in `tail` and what it did in `report` (JSON).
    pub fn train(&mut self) -> Result<(), &'static str> {
        let total = self.words();
        if total < 12 {
            return Err("Too few recordings of the word: 12 at least, 30 or more is better");
        }
        if self.talk.is_empty() {
            return Err("Record some ordinary talk too, so it learns what is not the word");
        }
        let dim = self.dim;
        // every fourth word is kept back to test on
        let mut n = 0;
        let mut spans = Vec::new(); // (take, word blocks, kept back)
        for (t, take) in self.takes.iter().enumerate() {
            for &w in &take.words {
                spans.push((t, w, n % 4 == 3));
                n += 1;
            }
        }
        let talk: Vec<(usize, usize)> = self.talk.iter().enumerate().flat_map(|(t, s)| (0..s.at.len()).map(move |i| (t, i))).collect();
        let before = self.head.clone();
        let mut head = self.head.clone();
        let count = dim * dim + 2 * dim + 1;
        let (mut m, mut v, mut grad) = (vec![0.0f32; count], vec![0.0f32; count], vec![0.0f32; count]);
        let mut rng = 0x2545_f491u32;
        let mut pick = |n: usize| {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            rng as usize % n.max(1)
        };
        let mut hidden = vec![0.0f32; dim];
        let mut chosen: Vec<(usize, usize, usize)> = Vec::new();
        const STEPS: usize = 400;
        for step in 0..STEPS {
            if step % 20 == 0 {
                // the best pair of scores for each word, as things stand
                chosen.clear();
                for &(t, w, held) in spans.iter().filter(|s| !s.2) {
                    let _ = held;
                    for (p, s) in self.takes[t].phases.iter().enumerate() {
                        let best = candidates(s, p, w).map(|i| (head.logit(&s.emb[i * dim..][..dim], &mut hidden).min(head.logit(&s.emb[(i - 1) * dim..][..dim], &mut hidden)), i)).fold(None, |b: Option<(f32, usize)>, c| if b.is_some_and(|b| b.0 >= c.0) { b } else { Some(c) });
                        if let Some((_, i)) = best {
                            chosen.push((t, p, i));
                            chosen.push((t, p, i - 1));
                        }
                    }
                }
                if chosen.is_empty() {
                    return Err("The words were too close to the start of the recordings");
                }
            }
            grad.fill(0.0);
            let mut add = |e: &[f32], yes: bool, weight: f32, head: &Head, grad: &mut [f32]| {
                let z = head.logit(e, &mut hidden);
                let d = weight * (1.0 / (1.0 + (-z).exp()) - yes as u8 as f32);
                let (g1, rest) = grad.split_at_mut(dim * dim);
                let (gb1, rest) = rest.split_at_mut(dim);
                let (g2, gb2) = rest.split_at_mut(dim);
                for j in 0..dim {
                    g2[j] += d * hidden[j];
                    if hidden[j] > 0.0 {
                        let dh = d * head.w2[j];
                        gb1[j] += dh;
                        for (g, x) in g1[j * dim..][..dim].iter_mut().zip(e) {
                            *g += dh * x;
                        }
                    }
                }
                gb2[0] += d;
            };
            for &(t, p, i) in &chosen {
                add(&self.takes[t].phases[p].emb[i * dim..][..dim], true, 1.0 / chosen.len() as f32, &head, &mut grad);
            }
            const BATCH: usize = 192;
            for _ in 0..BATCH {
                if !talk.is_empty() {
                    let (t, i) = talk[pick(talk.len())];
                    add(&self.talk[t].emb[i * dim..][..dim], false, 1.0 / BATCH as f32, &head, &mut grad);
                }
                let i = pick(self.others_no.len() / dim);
                add(&self.others_no[i * dim..][..dim], false, 1.0 / BATCH as f32, &head, &mut grad);
            }
            for _ in 0..BATCH / 3 {
                let i = pick(self.others_yes.len() / dim);
                add(&self.others_yes[i * dim..][..dim], true, 1.5 / (BATCH / 3) as f32, &head, &mut grad);
            }
            // stay near the network as shipped, and step (Adam)
            let rate = 0.01 * (1.0 - step as f32 / STEPS as f32).max(0.1);
            let mut was = before.clone();
            let (b1, b2) = (0.9f32, 0.999f32);
            let fix = (1.0 - b2.powi(step as i32 + 1)).sqrt() / (1.0 - b1.powi(step as i32 + 1));
            for (((p, p0), g), (m, v)) in head.params().zip(was.params()).zip(&grad).zip(m.iter_mut().zip(v.iter_mut())) {
                let g = g + 2.0 * 0.005 * (*p - *p0);
                *m = b1 * *m + (1.0 - b1) * g;
                *v = b2 * *v + (1.0 - b2) * g * g;
                *p -= rate * fix * *m / (v.sqrt() + 1e-8);
            }
        }

        let (old, new) = (before.rounded(), head.rounded());
        let thr = (self.threshold / (1.0 - self.threshold)).ln();
        let mut measure = |h: &Head| {
            // of the words kept back, at every phase: caught; then false wakes in the talk; then the
            // shares of the bundle over the threshold
            let logits = |s: &Stream, hidden: &mut [f32]| -> Vec<f32> { (0..s.at.len()).map(|i| h.logit(&s.emb[i * dim..][..dim], hidden)).collect() };
            let (mut caught, mut tries) = (0, 0);
            for (t, take) in self.takes.iter().enumerate() {
                for (p, s) in take.phases.iter().enumerate() {
                    let z = logits(s, &mut hidden);
                    for &(_, w, _) in spans.iter().filter(|s| s.0 == t && s.2) {
                        tries += 1;
                        caught += candidates(s, p, w).any(|i| z[i].min(z[i - 1]) >= thr) as usize;
                    }
                }
            }
            let in_talk: usize = self.talk.iter().map(|s| wakes(&logits(s, &mut hidden), thr)).sum();
            let share = |v: &[f32], hidden: &mut [f32]| v.chunks_exact(dim).filter(|e| h.logit(e, hidden) >= thr).count() as f32 / (v.len() / dim).max(1) as f32;
            (caught, tries, in_talk, share(&self.others_no, &mut hidden), share(&self.others_yes, &mut hidden))
        };
        let (a, b) = (measure(&old), measure(&new));
        let talk_secs = self.talk.iter().map(|s| s.at.len() * STRIDE * BLOCK).sum::<usize>() / RATE;
        // worth using if it hears the owner better and the rest is no worse than a little
        let good = b.0 > a.0 && b.2 <= a.2 && b.3 <= (a.3 * 1.5).max(a.3 + 0.01) && b.4 >= a.4 - 0.08;
        let side = |m: (usize, usize, usize, f32, f32)| format!("{{\"caught\":{},\"tries\":{},\"talk_wakes\":{},\"others_no\":{:.4},\"others_yes\":{:.4}}}", m.0, m.1, m.2, m.3, m.4);
        self.report = format!("{{\"words\":{total},\"kept_back\":{},\"talk_secs\":{talk_secs},\"before\":{},\"after\":{},\"good\":{good}}}", spans.iter().filter(|s| s.2).count(), side(a), side(b));

        let at = Net::tail(&self.model).unwrap();
        let mut tail = self.model[at].to_vec();
        let second = 24 + 4 * dim * (dim + 1);
        let put = |out: &mut [u8], v: &[f32]| out.chunks_exact_mut(4).zip(v).for_each(|(o, f)| o.copy_from_slice(&f.to_le_bytes()));
        put(&mut tail[24..24 + 4 * dim * dim], &head.w1);
        put(&mut tail[24 + 4 * dim * dim..second], &head.b1);
        put(&mut tail[second + 24..second + 24 + 4 * dim], &head.w2);
        put(&mut tail[second + 24 + 4 * dim..], &[head.b2]);
        self.tail = tail;
        Ok(())
    }
}

/// The scores at which a word may be recognised: from a little before its end to 0.4 s after.
fn candidates(s: &Stream, phase: usize, (_, end): (usize, usize)) -> impl Iterator<Item = usize> + '_ {
    (1..s.at.len()).filter(move |&i| s.at[i] + phase + 6 >= end && s.at[i] + phase <= end + 24)
}

/// How often the firmware would have woken: two scores in a row over the threshold, then a rest.
fn wakes(z: &[f32], thr: f32) -> usize {
    let (mut n, mut last) = (0, None);
    for i in 1..z.len() {
        if z[i].min(z[i - 1]) >= thr && last.is_none_or(|l| i - l >= REST) {
            n += 1;
            last = Some(i);
        }
    }
    n
}

/// Where the words are in a recording of one word said several times: first and last block of each.
/// Words in the first 1.1 s are left out, because the network has not heard enough by then.
pub fn words(pcm: &[i16]) -> Vec<(usize, usize)> {
    // loudness in 10 ms steps, without the rumble below the voice
    const STEP: usize = 160;
    let (mut x1, mut y1) = (0.0f32, 0.0f32);
    let db: Vec<f32> = pcm
        .chunks_exact(STEP)
        .map(|c| {
            let mut sum = 0.0;
            for &s in c {
                let y = 0.9245 * (y1 + s as f32 - x1);
                (x1, y1) = (s as f32, y);
                sum += y * y;
            }
            10.0 * (sum / STEP as f32 / (32768.0 * 32768.0)).max(1e-12).log10()
        })
        .collect();
    if db.len() < 150 {
        return Vec::new();
    }
    // smoothed over 30 ms; the room is the level a fifth of the recording stays under
    let db: Vec<f32> = (0..db.len()).map(|i| (db[i.saturating_sub(1)] + db[i] + db[(i + 1).min(db.len() - 1)]) / 3.0).collect();
    let mut sorted = db.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let thr = sorted[sorted.len() / 5] + 8.0;
    let mut out = Vec::new();
    let (mut start, mut last) = (None, 0);
    for (i, &d) in db.iter().enumerate().chain(core::iter::once((db.len() + 30, &-200.0))) {
        if d > thr {
            start.get_or_insert(i);
            last = i;
        } else if let Some(s) = start.filter(|_| i > last + 15) {
            // a word is 0.1 to 1.3 s; shorter is a click, longer is not one word
            if (10..=130).contains(&(last + 1 - s)) && s >= 110 {
                out.push((s * STEP / BLOCK, (last + 1) * STEP / BLOCK));
            }
            start = None;
        }
    }
    out
}

#[cfg(target_arch = "wasm32")]
mod web {
    //! For the setup page: memory is passed as a pointer and a length, and one tuner lives here.
    use super::Tuner;

    static mut TUNER: Option<Tuner> = None;
    static mut ERROR: String = String::new();

    #[allow(static_mut_refs)]
    fn tuner() -> Option<&'static mut Tuner> {
        unsafe { TUNER.as_mut() }
    }

    #[allow(static_mut_refs)]
    fn fail(why: &str) -> i32 {
        unsafe { ERROR = why.into() };
        -1
    }

    #[no_mangle]
    pub extern "C" fn alloc(len: usize) -> *mut u8 {
        let mut v = Vec::<u8>::with_capacity(len.max(1));
        let p = v.as_mut_ptr();
        core::mem::forget(v);
        p
    }

    /// # Safety
    /// `p` came from `alloc(len)`.
    #[no_mangle]
    pub unsafe extern "C" fn free(p: *mut u8, len: usize) {
        drop(Vec::from_raw_parts(p, 0, len.max(1)));
    }

    /// # Safety
    /// Both pointers hold that many bytes.
    #[no_mangle]
    #[allow(static_mut_refs)]
    pub unsafe extern "C" fn start(model: *const u8, model_len: usize, bundle: *const u8, bundle_len: usize) -> i32 {
        match Tuner::new(core::slice::from_raw_parts(model, model_len), core::slice::from_raw_parts(bundle, bundle_len)) {
            Ok(t) => {
                TUNER = Some(t);
                0
            }
            Err(e) => fail(e),
        }
    }

    unsafe fn pcm<'a>(p: *const u8, bytes: usize) -> Vec<i16> {
        core::slice::from_raw_parts(p, bytes).chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect::<Vec<_>>()
    }

    /// Words found in a recording of the wake word (16-bit samples), or -1.
    /// # Safety
    /// `p` holds `bytes` bytes.
    #[no_mangle]
    pub unsafe extern "C" fn take(p: *const u8, bytes: usize) -> i32 {
        match tuner() {
            Some(t) => t.add_take(&pcm(p, bytes)) as i32,
            None => fail("not started"),
        }
    }

    /// # Safety
    /// `p` holds `bytes` bytes.
    #[no_mangle]
    pub unsafe extern "C" fn talk(p: *const u8, bytes: usize) -> i32 {
        match tuner() {
            Some(t) => {
                t.add_talk(&pcm(p, bytes));
                0
            }
            None => fail("not started"),
        }
    }

    #[no_mangle]
    pub extern "C" fn train() -> i32 {
        match tuner().map(|t| t.train()) {
            Some(Ok(())) => 0,
            Some(Err(e)) => fail(e),
            None => fail("not started"),
        }
    }

    /// What to read after a call: 0 the report (JSON), 1 the tuned layers, 2 the last error.
    #[no_mangle]
    #[allow(static_mut_refs)]
    pub extern "C" fn result_ptr(which: i32) -> *const u8 {
        unsafe {
            match (which, tuner()) {
                (0, Some(t)) => t.report.as_ptr(),
                (1, Some(t)) => t.tail.as_ptr(),
                _ => ERROR.as_ptr(),
            }
        }
    }

    #[no_mangle]
    #[allow(static_mut_refs)]
    pub extern "C" fn result_len(which: i32) -> usize {
        unsafe {
            match (which, tuner()) {
                (0, Some(t)) => t.report.len(),
                (1, Some(t)) => t.tail.len(),
                _ => ERROR.len(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_found_between_the_pauses() {
        // a quiet hiss, with five half-second tones 1.5 s apart from 2 s on, and a click
        let mut seed = 1u32;
        let mut pcm: Vec<i16> = (0..RATE * 12)
            .map(|_| {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                ((seed >> 16) as i16) / 400
            })
            .collect();
        for w in 0..5 {
            let at = RATE * 2 + w * RATE * 3 / 2;
            for i in 0..RATE / 2 {
                pcm[at + i] += (2000.0 * (i as f32 * 0.3).sin()) as i16;
            }
        }
        pcm[RATE * 10] = 20000;
        let found = words(&pcm);
        assert_eq!(found.len(), 5, "{found:?}");
        for (w, &(a, b)) in found.iter().enumerate() {
            let at = (RATE * 2 + w * RATE * 3 / 2) / BLOCK;
            assert!(a.abs_diff(at) <= 3 && b.abs_diff(at + RATE / 2 / BLOCK) <= 3, "{found:?}");
        }
        // a word in the first second is too early to use
        pcm[RATE / 4..RATE * 3 / 4].iter_mut().enumerate().for_each(|(i, s)| *s += (2000.0 * (i as f32 * 0.3).sin()) as i16);
        assert_eq!(words(&pcm).len(), 5);
    }
}
