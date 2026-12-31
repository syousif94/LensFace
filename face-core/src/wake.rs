//! Wake word: hears "lens" in the microphone, also while the face is talking.
//!
//! Each 16 ms block becomes 40 loudness values, one per band of pitch, with the face's own left-over
//! echo taken off and the level evened out (PCEN), and a small convolutional network looks at the last
//! second of them. The network is trained on a Mac from simulated rooms (see `wake/` in the
//! repository), with this same code making its inputs, and its weights are in `wake.bin`.

use crate::aec::BLOCK;
use crate::fft::RealFft;
use alloc::vec;
use alloc::vec::Vec;
use libm::{cosf, expf, log10f, powf, sqrtf};

pub const MELS: usize = 40;
const WIN: usize = 2 * BLOCK;
const BINS: usize = BLOCK + 1;
const RATE: f32 = 16_000.0;
/// PCEN: each band is divided by its own average over the last 0.4 s or so (smoothing per block), then
/// offset and square-rooted. The chip has no fast power function, hence the plain division and root.
const SMOOTH: f32 = 0.04;
const DELTA: f32 = 2.0;
/// How much of the estimated left-over echo is taken off, and the least that stays of a band.
const OVER: f32 = 2.0;
const FLOOR: f32 = 0.05;

/// The trained network.
pub static MODEL: &[u8] = include_bytes!("wake.bin");

/// Turns blocks of sound into the network's inputs.
pub struct Features {
    fft: RealFft,
    window: Vec<f32>,
    /// The last two blocks of the microphone and of the echo that was taken out of it.
    pcm: Vec<f32>,
    echo: Vec<f32>,
    echoing: u8,
    /// Triangular filters: first bin and weights.
    bands: Vec<(usize, Vec<f32>)>,
    level: [f32; MELS],
    started: bool,
    windowed: Vec<f32>,
    re: Vec<f32>,
    im: Vec<f32>,
}

impl Default for Features {
    fn default() -> Self {
        Self::new()
    }
}

impl Features {
    pub fn new() -> Self {
        let mel = |hz: f32| 2595.0 * log10f(1.0 + hz / 700.0);
        let hz = |mel: f32| 700.0 * (powf(10.0, mel / 2595.0) - 1.0);
        let (lo, hi) = (mel(100.0), mel(7500.0));
        let edge = |i: usize| hz(lo + (hi - lo) * i as f32 / (MELS + 1) as f32) * WIN as f32 / RATE;
        let bands = (0..MELS)
            .map(|m| {
                let (a, b, c) = (edge(m), edge(m + 1), edge(m + 2));
                let first = libm::ceilf(a) as usize;
                let w: Vec<f32> = (first..BINS).map(|k| k as f32).take_while(|&k| k < c).map(|k| if k <= b { (k - a) / (b - a) } else { (c - k) / (c - b) }).collect();
                (first, w)
            })
            .collect();
        Self {
            fft: RealFft::new(WIN),
            window: (0..WIN).map(|i| 0.5 - 0.5 * cosf(2.0 * core::f32::consts::PI * i as f32 / WIN as f32)).collect(),
            pcm: vec![0.0; WIN],
            echo: vec![0.0; WIN],
            echoing: 0,
            bands,
            level: [0.0; MELS],
            started: false,
            windowed: vec![0.0; WIN],
            re: vec![0.0; WIN / 2 + 1],
            im: vec![0.0; WIN / 2 + 1],
        }
    }

    fn spectrum(&mut self, echo: bool, out: &mut [f32; MELS]) {
        let x = if echo { &self.echo } else { &self.pcm };
        for i in 0..WIN {
            self.windowed[i] = x[i] * self.window[i];
        }
        self.fft.forward(&self.windowed, &mut self.re, &mut self.im);
        for (o, (first, w)) in out.iter_mut().zip(&self.bands) {
            *o = w.iter().enumerate().map(|(i, w)| w * (self.re[first + i] * self.re[first + i] + self.im[first + i] * self.im[first + i])).sum();
        }
    }

    /// One [`BLOCK`] of the microphone after echo cancellation. `echo` is what was cancelled and
    /// `leak` the share of it thought to be left ([`crate::aec::Aec::leak`]); pass `None` when nothing
    /// is playing.
    pub fn push(&mut self, pcm: &[i16], echo: Option<(&[f32], f32)>) -> [f32; MELS] {
        self.pcm.copy_within(BLOCK.., 0);
        for (d, s) in self.pcm[BLOCK..].iter_mut().zip(pcm) {
            *d = *s as f32;
        }
        self.echo.copy_within(BLOCK.., 0);
        match echo {
            Some((e, _)) => {
                self.echo[BLOCK..].copy_from_slice(e);
                self.echoing = 2;
            }
            None => {
                self.echo[BLOCK..].fill(0.0);
                self.echoing = self.echoing.saturating_sub(1);
            }
        }
        let mut out = [0.0; MELS];
        self.spectrum(false, &mut out);
        if self.echoing > 0 {
            let leak = echo.map_or(0.0, |e| e.1).max(0.005);
            let mut left = [0.0; MELS];
            self.spectrum(true, &mut left);
            for (o, l) in out.iter_mut().zip(left) {
                *o = (*o - OVER * leak * l).max(FLOOR * *o);
            }
        }
        if !self.started {
            self.started = true;
            self.level = out;
        }
        for (o, m) in out.iter_mut().zip(&mut self.level) {
            *m += SMOOTH * (*o - *m);
            *o = sqrtf(*o / (*m + 1e-3) + DELTA) - sqrtf(DELTA);
        }
        out
    }
}

struct Layer {
    depthwise: bool,
    k: usize,
    stride: usize,
    cin: usize,
    cout: usize,
    relu: bool,
    /// Weights in 8 bits each, to be multiplied by their output's `scale`: a quarter of the memory to
    /// read through, which is what the chip spends its time on.
    w: Vec<i8>,
    scale: Vec<f32>,
    b: Vec<f32>,
    /// The last `k` inputs, oldest first.
    ring: Vec<f32>,
    seen: usize,
    out: Vec<f32>,
}

impl Layer {
    /// Take one input; true when `self.out` holds a new output.
    fn push(&mut self, x: &[f32]) -> bool {
        self.ring.copy_within(self.cin.., 0);
        let at = (self.k - 1) * self.cin;
        self.ring[at..].copy_from_slice(x);
        self.seen += 1;
        if self.seen < self.k || (self.seen - self.k) % self.stride != 0 {
            return false;
        }
        if self.depthwise {
            for c in 0..self.cout {
                let w = &self.w[c * self.k..][..self.k];
                let mut y = 0.0;
                for (t, w) in w.iter().enumerate() {
                    y += *w as f32 * self.ring[t * self.cin + c];
                }
                self.out[c] = y * self.scale[c] + self.b[c];
            }
        } else {
            let n = self.k * self.cin;
            for ((o, scale), (w, b)) in self.out.iter_mut().zip(&self.scale).zip(self.w.chunks_exact(n).zip(&self.b)) {
                // four sums at once: the additions don't wait for each other
                let mut acc = [0.0f32; 4];
                let (w4, x4) = (w.chunks_exact(4), self.ring.chunks_exact(4));
                let tail: f32 = w4.remainder().iter().zip(x4.remainder()).map(|(w, x)| *w as f32 * x).sum();
                for (w, x) in w4.zip(x4) {
                    for i in 0..4 {
                        acc[i] += w[i] as f32 * x[i];
                    }
                }
                *o = b + scale * (tail + acc[0] + acc[1] + acc[2] + acc[3]);
            }
        }
        if self.relu {
            self.out.iter_mut().for_each(|v| *v = v.max(0.0));
        }
        true
    }
}

/// A stack of one-dimensional convolutions over time, fed one frame at a time.
pub struct Net {
    layers: Vec<Layer>,
    /// The score above which the word was said.
    pub threshold: f32,
}

impl Net {
    /// Read the weights written by `wake/train.py`: "LFW1", the number of layers, then for each layer
    /// its kind (1 is depthwise), width, stride, inputs, outputs, whether a ReLU follows, the weights
    /// and the biases, and last the threshold. All 32-bit little-endian.
    pub fn parse(blob: &[u8]) -> Option<Self> {
        let mut at = 4;
        let mut word = || {
            let b = blob.get(at..at + 4)?;
            at += 4;
            Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        };
        if blob.get(..4)? != b"LFW1" {
            return None;
        }
        let n = word()? as usize;
        let mut layers = Vec::with_capacity(n);
        for _ in 0..n {
            let (kind, k, stride, cin, cout, relu) = (word()?, word()? as usize, word()? as usize, word()? as usize, word()? as usize, word()?);
            let depthwise = kind == 1;
            if k == 0 || stride == 0 || cin == 0 || cout == 0 || k * cin * cout > 1 << 22 || (depthwise && cin != cout) {
                return None;
            }
            let mut floats = |n: usize| (0..n).map(|_| word().map(f32::from_bits)).collect::<Option<Vec<f32>>>();
            let per = if depthwise { k } else { k * cin };
            let (mut w, mut scale) = (Vec::with_capacity(cout * per), Vec::with_capacity(cout));
            for _ in 0..cout {
                let row = floats(per)?;
                let step = row.iter().fold(1e-12f32, |m, v| m.max(v.abs())) / 127.0;
                w.extend(row.iter().map(|v| libm::roundf(v / step) as i8));
                scale.push(step);
            }
            let b = floats(cout)?;
            layers.push(Layer { depthwise, k, stride, cin, cout, relu: relu != 0, w, scale, b, ring: vec![0.0; k * cin], seen: 0, out: vec![0.0; cout] });
        }
        let threshold = f32::from_bits(word()?);
        let chained = layers.windows(2).all(|l| l[0].cout == l[1].cin);
        (chained && layers.first()?.cin == MELS && layers.last()?.cout == 1).then_some(Self { layers, threshold })
    }

    /// Where the last two layers sit in a blob: the part that tuning to a voice replaces (see `tune/`).
    /// They must be plain 1-wide layers, so that what they see is one vector per score.
    pub fn tail(blob: &[u8]) -> Option<core::ops::Range<usize>> {
        let word = |at: usize| blob.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
        if blob.get(..4)? != b"LFW1" {
            return None;
        }
        let n = word(4)?;
        let (mut at, mut start) = (8, 0);
        for i in 0..n {
            let (kind, k, stride, cin, cout) = (word(at)?, word(at + 4)?, word(at + 8)?, word(at + 12)?, word(at + 16)?);
            if i + 2 == n {
                start = at;
            }
            if i + 2 >= n && (kind == 1 || k != 1 || stride != 1) {
                return None;
            }
            let per = if kind == 1 { k } else { k.checked_mul(cin)? };
            at = at.checked_add(24 + 4 * cout.checked_mul(per + 1)?)?;
        }
        (n >= 3 && at + 4 == blob.len()).then_some(start..at)
    }

    /// `blob` with its last two layers replaced by `tail`, which must have the same shape.
    pub fn with_tail(blob: &[u8], tail: &[u8]) -> Option<Vec<u8>> {
        let at = Self::tail(blob)?;
        let shape = |b: &[u8]| -> Option<Vec<u8>> {
            let second = 24 + 4 * (u32::from_le_bytes(b.get(12..16)?.try_into().ok()?) as usize + 1) * u32::from_le_bytes(b.get(16..20)?.try_into().ok()?) as usize;
            Some([b.get(..24)?, b.get(second..second + 24)?].concat())
        };
        if tail.len() != at.len() || shape(tail)? != shape(&blob[at.clone()])? {
            return None;
        }
        let mut out = blob.to_vec();
        out[at].copy_from_slice(tail);
        Some(out)
    }

    /// What the last two layers were given for the score that [`Net::push`] just returned.
    pub fn tail_input(&self) -> &[f32] {
        let n = self.layers.len();
        if n >= 3 { &self.layers[n - 3].out } else { &[] }
    }

    /// Frames the network looks at for one score.
    pub fn span(&self) -> usize {
        self.layers.iter().rev().fold(1, |need, l| (need - 1) * l.stride + l.k)
    }

    /// Take one frame; now and then there is a new score, 0..1.
    pub fn push(&mut self, frame: &[f32; MELS]) -> Option<f32> {
        let (first, rest) = self.layers.split_first_mut()?;
        if !first.push(frame) {
            return None;
        }
        let mut prev = first;
        for l in rest {
            if !l.push(&prev.out) {
                return None;
            }
            prev = l;
        }
        Some(1.0 / (1.0 + expf(-prev.out[0])))
    }
}

/// Blocks after the word during which it can't be heard again: 1.5 s.
const REST: u32 = 94;

/// Listens for the word in the microphone, block by block.
pub struct Wake {
    features: Features,
    net: Net,
    /// The network's own threshold, which [`Wake::set_sensitivity`] moves.
    base: f32,
    rest: u32,
    /// The latest score, 0..1.
    pub score: f32,
}

impl Wake {
    pub fn new(net: Net) -> Self {
        let base = net.threshold;
        Self { features: Features::new(), net, base, rest: 0, score: 0.0 }
    }

    /// The network shipped with the firmware.
    pub fn built_in() -> Option<Self> {
        Net::parse(MODEL).map(Self::new)
    }

    /// 0..1, 0.5 being the network's own threshold: higher wakes more easily (and more often by
    /// mistake), lower less. The ends are scores of about 0.65 and 0.9998 for a threshold of 0.99.
    pub fn set_sensitivity(&mut self, s: f32) {
        let base = self.base.clamp(1e-4, 1.0 - 1e-4);
        let logit = libm::logf(base / (1.0 - base)) + (0.5 - s.clamp(0.0, 1.0)) * 8.0;
        self.net.threshold = 1.0 / (1.0 + expf(-logit));
    }

    /// See [`Features::push`]. True when the word was just said.
    pub fn push(&mut self, pcm: &[i16], echo: Option<(&[f32], f32)>) -> bool {
        let frame = self.features.push(pcm, echo);
        self.rest = self.rest.saturating_sub(1);
        let Some(score) = self.net.push(&frame) else { return false };
        // the word lasts a few scores, most false alarms only one: ask for two in a row
        let both = score.min(self.score);
        self.score = score;
        if both < self.net.threshold || self.rest > 0 {
            return false;
        }
        self.rest = REST;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_shipped_network_has_a_tail_that_can_be_swapped() {
        let at = Net::tail(MODEL).expect("a tail");
        let mut tail = MODEL[at.clone()].to_vec();
        assert_eq!(Net::with_tail(MODEL, &tail).as_deref(), Some(MODEL));
        // a changed weight makes a different network of the same shape
        tail[24..28].copy_from_slice(&0.5f32.to_le_bytes());
        let changed = Net::with_tail(MODEL, &tail).expect("same shape");
        assert!(changed != MODEL && Net::parse(&changed).is_some());
        // another shape is refused
        tail[16] ^= 1;
        assert!(Net::with_tail(MODEL, &tail).is_none() && Net::with_tail(MODEL, &tail[4..]).is_none());
        let mut w = Wake::built_in().unwrap();
        w.set_sensitivity(0.5);
        assert!((w.net.threshold - w.base).abs() < 1e-4);
        w.set_sensitivity(1.0);
        assert!(w.net.threshold < w.base);
    }

    fn layer(depthwise: bool, k: u32, stride: u32, cin: u32, cout: u32, relu: u32, blob: &mut Vec<u8>, seed: &mut u32) {
        for v in [depthwise as u32, k, stride, cin, cout, relu] {
            blob.extend(v.to_le_bytes());
        }
        let n = if depthwise { cout * k } else { cout * k * cin } + cout;
        for _ in 0..n {
            *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            blob.extend(((*seed >> 8) as f32 / 8_388_608.0 - 1.0).to_le_bytes());
        }
    }

    #[test]
    fn a_score_depends_on_the_last_span_of_frames_only() {
        let mut blob = b"LFW1".to_vec();
        blob.extend(4u32.to_le_bytes());
        let mut seed = 1;
        layer(false, 5, 2, 40, 6, 1, &mut blob, &mut seed);
        layer(true, 3, 2, 6, 6, 1, &mut blob, &mut seed);
        layer(false, 1, 1, 6, 4, 1, &mut blob, &mut seed);
        layer(false, 2, 1, 4, 1, 0, &mut blob, &mut seed);
        blob.extend(0.5f32.to_le_bytes());
        let frames = |seed: u32, n: usize| (0..n).map(|i| core::array::from_fn(|m| (((i * 40 + m) as u32).wrapping_mul(seed) % 97) as f32 / 300.0)).collect::<Vec<[f32; MELS]>>();
        let run = |lead: &[[f32; MELS]], tail: &[[f32; MELS]]| {
            let mut net = Net::parse(&blob).unwrap();
            lead.iter().chain(tail).filter_map(|f| net.push(f)).last().unwrap()
        };
        let span = Net::parse(&blob).unwrap().span();
        assert_eq!(span, 5 + 2 * (3 + 2 * 1 - 1));
        let tail = frames(7, span);
        // total stride 4: the same tail after different beginnings, a whole number of outputs apart
        let (a, b) = (run(&frames(3, 8), &tail), run(&frames(5, 20), &tail));
        assert!((a - b).abs() < 1e-6 && a > 0.0 && a < 1.0, "{a} {b}");
        assert!(Net::parse(&blob[..blob.len() - 5]).is_none());
    }

    #[test]
    fn features_ignore_how_loud_the_room_is() {
        let tone = |amp: f32| (0..BLOCK * 80).map(|i| (amp * libm::sinf(i as f32 * 0.4) * if i / 4000 % 2 == 0 { 1.0 } else { 0.05 }) as i16).collect::<Vec<i16>>();
        let run = |amp: f32| {
            let mut f = Features::new();
            tone(amp).chunks_exact(BLOCK).map(|b| f.push(b, None)).last().unwrap()
        };
        let (quiet, loud) = (run(300.0), run(9000.0));
        let far = quiet.iter().zip(&loud).map(|(a, b)| (a - b).abs()).fold(0.0, f32::max);
        assert!(far < 0.15, "{far}");
    }
}
