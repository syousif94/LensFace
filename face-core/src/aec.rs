//! Echo cancellation: takes the face's own voice out of the microphone, so it can hear its name while
//! it talks.
//!
//! The speaker and the microphone share one codec and one clock, so what was played is known sample for
//! sample; only how it sounds at the microphone has to be learned. [`Aec`] learns that with a
//! frequency-domain adaptive filter after Speex's echo canceller (J.-M. Valin, "On adjusting the
//! learning rate in frequency domain echo cancellation with double-talk", 2007): the step size follows
//! how much echo is left, so someone talking over the face doesn't upset the filter, and a second copy
//! of the filter, only replaced when the adapting one does better, makes the output.
//! [`EchoCanceller`] adds the search for how long the sound takes from the speaker queue to the
//! microphone.

use crate::fft::RealFft;
use alloc::vec;
use alloc::vec::Vec;
use libm::{expf, sqrtf};

/// Samples per call of [`EchoCanceller::process`], 16 ms at 16 kHz.
pub const BLOCK: usize = 256;
/// The filter works in halves of that, which halves its memory; the chip's fast RAM is scarce.
const N: usize = 128;
const WIN: usize = 2 * N;
const BINS: usize = N + 1;
/// Filter length in those: 40 ms.
const PARTS: usize = 5;
const PREEMPH: f32 = 0.9;
const NOTCH: f32 = 0.982;
const MIN_LEAK: f32 = 0.005;
const RATE: f32 = 16_000.0;

/// Half spectra (bins 0..=N) of real signals, scaled by 1/WIN.
struct Spectrum {
    fft: RealFft,
    /// The signal that [`Spectrum::inverse`] made.
    re: Vec<f32>,
}

impl Spectrum {
    fn new() -> Self {
        Self { fft: RealFft::new(WIN), re: vec![0.0; WIN] }
    }

    fn forward(&mut self, x: &[f32], out_re: &mut [f32], out_im: &mut [f32]) {
        self.fft.forward(x, out_re, out_im);
        let k = 1.0 / WIN as f32;
        for i in 0..BINS {
            out_re[i] *= k;
            out_im[i] *= k;
        }
    }

    /// The signal is left in `self.re`.
    fn inverse(&mut self, in_re: &[f32], in_im: &[f32]) {
        self.fft.inverse(in_re, in_im, &mut self.re);
    }
}

pub struct Aec {
    s: Spectrum,
    /// The last two blocks of what was played.
    x: Vec<f32>,
    /// Spectra of `x` for the last PARTS + 1 blocks, newest at `head`.
    xr: Vec<f32>,
    xi: Vec<f32>,
    head: usize,
    /// The adapting filter and the one that makes the output.
    wr: Vec<f32>,
    wi: Vec<f32>,
    fr: Vec<f32>,
    fi: Vec<f32>,
    /// Error spectrum and step sizes from the previous block.
    er: Vec<f32>,
    ei: Vec<f32>,
    power: Vec<f32>,
    power_1: Vec<f32>,
    eh: Vec<f32>,
    yh: Vec<f32>,
    prop: [f32; PARTS],
    pey: f32,
    pyy: f32,
    davg: (f32, f32),
    dvar: (f32, f32),
    adapted: bool,
    sum_adapt: f32,
    count: usize,
    wrong: u32,
    notch: (f32, f32),
    mem_x: f32,
    mem_d: f32,
    mem_e: f32,
    mem_y: f32,
    leak: f32,
    // scratch
    d: Vec<f32>,
    yf: Vec<f32>,
    yb: Vec<f32>,
    tr: Vec<f32>,
    ti: Vec<f32>,
    t: Vec<f32>,
}

impl Default for Aec {
    fn default() -> Self {
        Self::new()
    }
}

impl Aec {
    pub fn new() -> Self {
        let decay = expf(-2.4 / PARTS as f32);
        let mut prop = [0.7; PARTS];
        for i in 1..PARTS {
            prop[i] = prop[i - 1] * decay;
        }
        let sum: f32 = prop.iter().sum();
        prop.iter_mut().for_each(|p| *p *= 0.8 / sum);
        Self {
            s: Spectrum::new(),
            x: vec![0.0; WIN],
            xr: vec![0.0; (PARTS + 1) * BINS],
            xi: vec![0.0; (PARTS + 1) * BINS],
            head: 0,
            wr: vec![0.0; PARTS * BINS],
            wi: vec![0.0; PARTS * BINS],
            fr: vec![0.0; PARTS * BINS],
            fi: vec![0.0; PARTS * BINS],
            er: vec![0.0; BINS],
            ei: vec![0.0; BINS],
            power: vec![0.0; BINS],
            power_1: vec![0.0; BINS],
            eh: vec![0.0; BINS],
            yh: vec![0.0; BINS],
            prop,
            pey: 1.0,
            pyy: 1.0,
            davg: (0.0, 0.0),
            dvar: (0.0, 0.0),
            adapted: false,
            sum_adapt: 0.0,
            count: 0,
            wrong: 0,
            notch: (0.0, 0.0),
            mem_x: 0.0,
            mem_d: 0.0,
            mem_e: 0.0,
            mem_y: 0.0,
            leak: MIN_LEAK,
            d: vec![0.0; N],
            yf: vec![0.0; N],
            yb: vec![0.0; N],
            tr: vec![0.0; BINS],
            ti: vec![0.0; BINS],
            t: vec![0.0; WIN],
        }
    }

    /// Forget the room, keeping the signal history.
    pub fn reset(&mut self) {
        let keep = (core::mem::take(&mut self.x), self.notch, self.mem_x, self.mem_d, self.mem_e, self.mem_y);
        *self = Self::new();
        (self.x, self.notch, self.mem_x, self.mem_d, self.mem_e, self.mem_y) = keep;
    }

    /// The share of the echo's power that the filter leaves behind, 0.005..1.
    pub fn leak(&self) -> f32 {
        self.leak
    }

    /// The filter has found the echo.
    pub fn adapted(&self) -> bool {
        self.adapted
    }

    /// The spectrum of block `j` back, 0 being the newest.
    fn xs(&self, j: usize) -> core::ops::Range<usize> {
        let at = (self.head + j) % (PARTS + 1) * BINS;
        at..at + BINS
    }

    /// Echo predicted by a filter, into `out` (one block).
    fn respond(s: &mut Spectrum, xr: &[f32], xi: &[f32], head: usize, wr: &[f32], wi: &[f32], tr: &mut [f32], ti: &mut [f32], out: &mut [f32]) {
        tr.fill(0.0);
        ti.fill(0.0);
        for j in 0..PARTS {
            let at = (head + j) % (PARTS + 1) * BINS;
            let (xr, xi) = (&xr[at..at + BINS], &xi[at..at + BINS]);
            let (wr, wi) = (&wr[j * BINS..][..BINS], &wi[j * BINS..][..BINS]);
            for i in 0..BINS {
                tr[i] += xr[i] * wr[i] - xi[i] * wi[i];
                ti[i] += xr[i] * wi[i] + xi[i] * wr[i];
            }
        }
        s.inverse(tr, ti);
        out.copy_from_slice(&s.re[N..]);
    }

    /// Cancel one block of 128 samples. `mic` and `far` (what was played, lined up with the microphone
    /// to within the filter's length) hold that many; `out` gets the microphone without the echo and `echo`
    /// the echo that was taken out.
    pub fn process(&mut self, mic: &[i16], far: &[i16], out: &mut [i16], echo: &mut [f32]) {
        self.count += 1;
        let ss = 0.35 / PARTS as f32;
        let den2 = NOTCH * NOTCH + 0.7 * (1.0 - NOTCH) * (1.0 - NOTCH);
        let mut saturated = false;
        for i in 0..N {
            let vin = mic[i] as f32;
            saturated |= mic[i].unsigned_abs() >= 32_000;
            let vout = self.notch.0 + vin;
            self.notch.0 = self.notch.1 + 2.0 * (-vin + NOTCH * vout);
            self.notch.1 = vin - den2 * vout;
            let v = NOTCH * vout;
            self.d[i] = v - PREEMPH * self.mem_d;
            self.mem_d = v;
        }
        self.x.copy_within(N.., 0);
        let mut sxx = 0.0;
        for i in 0..N {
            let v = far[i] as f32;
            let p = v - PREEMPH * self.mem_x;
            self.mem_x = v;
            self.x[N + i] = p;
            sxx += p * p;
        }
        self.head = (self.head + PARTS) % (PARTS + 1);
        let at = self.xs(0);
        self.s.forward(&self.x, &mut self.xr[at.clone()], &mut self.xi[at]);

        // what the output filter predicts
        Self::respond(&mut self.s, &self.xr, &self.xi, self.head, &self.fr, &self.fi, &mut self.tr, &mut self.ti, &mut self.yf);
        let sff: f32 = self.d.iter().zip(&self.yf).map(|(d, y)| (d - y) * (d - y)).sum();

        // adapt the other one with the previous block's error
        if self.adapted {
            let mut max = 1.0f32;
            for j in 0..PARTS {
                let e: f32 = self.wr[j * BINS..][..BINS].iter().zip(&self.wi[j * BINS..][..BINS]).map(|(r, i)| r * r + i * i).sum();
                self.prop[j] = sqrtf(1.0 + e);
                max = max.max(self.prop[j]);
            }
            let mut sum = 1.0;
            for p in &mut self.prop {
                *p += 0.1 * max;
                sum += *p;
            }
            self.prop.iter_mut().for_each(|p| *p *= 0.99 / sum);
        }
        if !saturated {
            for j in 0..PARTS {
                let x = self.xs(j + 1);
                let (xr, xi) = (&self.xr[x.clone()], &self.xi[x]);
                let (wr, wi) = (&mut self.wr[j * BINS..][..BINS], &mut self.wi[j * BINS..][..BINS]);
                for i in 0..BINS {
                    let g = self.power_1[i] * self.prop[j];
                    wr[i] += g * (xr[i] * self.er[i] + xi[i] * self.ei[i]);
                    wi[i] += g * (xr[i] * self.ei[i] - xi[i] * self.er[i]);
                }
            }
        }
        // keep the filter to one block per part; one part each turn is enough
        for j in 0..PARTS {
            if self.count % PARTS == j {
                let (wr, wi) = (&mut self.wr[j * BINS..][..BINS], &mut self.wi[j * BINS..][..BINS]);
                self.s.inverse(wr, wi);
                self.t[..N].copy_from_slice(&self.s.re[..N]);
                self.t[N..].fill(0.0);
                self.s.forward(&self.t, wr, wi);
            }
        }
        Self::respond(&mut self.s, &self.xr, &self.xi, self.head, &self.wr, &self.wi, &mut self.tr, &mut self.ti, &mut self.yb);
        let mut see: f32 = self.d.iter().zip(&self.yb).map(|(d, y)| (d - y) * (d - y)).sum();
        let dbf: f32 = 10.0 + self.yf.iter().zip(&self.yb).map(|(f, b)| (f - b) * (f - b)).sum::<f32>();

        // the adapting filter takes over when it is reliably better, and is put back when reliably worse
        let diff = sff - see;
        self.davg = (0.6 * self.davg.0 + 0.4 * diff, 0.85 * self.davg.1 + 0.15 * diff);
        self.dvar = (0.36 * self.dvar.0 + 0.16 * sff * dbf, 0.7225 * self.dvar.1 + 0.0225 * sff * dbf);
        let sq = |v: f32| v * v.abs();
        if sq(diff) > sff * dbf || sq(self.davg.0) > 0.5 * self.dvar.0 || sq(self.davg.1) > 0.25 * self.dvar.1 {
            (self.davg, self.dvar) = ((0.0, 0.0), (0.0, 0.0));
            self.fr.copy_from_slice(&self.wr);
            self.fi.copy_from_slice(&self.wi);
            for i in 0..N {
                let a = (i as f32 + 0.5) / N as f32;
                self.yf[i] = (1.0 - a) * self.yf[i] + a * self.yb[i];
            }
        } else if -sq(diff) > 4.0 * sff * dbf || -sq(self.davg.0) > 4.0 * self.dvar.0 || -sq(self.davg.1) > 4.0 * self.dvar.1 {
            (self.davg, self.dvar) = ((0.0, 0.0), (0.0, 0.0));
            self.wr.copy_from_slice(&self.fr);
            self.wi.copy_from_slice(&self.fi);
            self.yb.copy_from_slice(&self.yf);
            see = sff;
        }

        let (mut sdd, mut sout) = (0.0, 0.0);
        for i in 0..N {
            let e = self.d[i] - self.yf[i];
            let v = e + PREEMPH * self.mem_e;
            self.mem_e = v;
            out[i] = v.clamp(-32768.0, 32767.0) as i16;
            let y = self.yf[i] + PREEMPH * self.mem_y;
            self.mem_y = y;
            echo[i] = y;
            sdd += self.d[i] * self.d[i];
            sout += e * e;
        }

        // spectra of the adapting filter's error and echo
        let (mut sey, mut syy) = (0.0, 0.0);
        self.t[..N].fill(0.0);
        for i in 0..N {
            let e = self.d[i] - self.yb[i];
            self.t[N + i] = e;
            sey += e * self.yb[i];
            syy += self.yb[i] * self.yb[i];
        }
        self.s.forward(&self.t, &mut self.er, &mut self.ei);
        self.t[N..].copy_from_slice(&self.yb);
        self.s.forward(&self.t, &mut self.tr, &mut self.ti);

        if !(syy >= 0.0 && sxx >= 0.0 && see >= 0.0) || !syy.is_finite() || !see.is_finite() {
            self.wrong += 50;
        } else if sout > sdd + WIN as f32 * 10_000.0 {
            self.wrong += 1;
        } else {
            self.wrong = 0;
        }
        if self.wrong >= 50 {
            self.reset();
            out.copy_from_slice(mic);
            echo.fill(0.0);
            return;
        }
        let see = see.max(1.0);

        let x0 = self.xs(0);
        let (mut pey, mut pyy) = (0.0f32, 0.0f32);
        let avg = N as f32 / RATE;
        for i in 0..BINS {
            let xf = self.xr[x0.start + i] * self.xr[x0.start + i] + self.xi[x0.start + i] * self.xi[x0.start + i];
            self.power[i] = (1.0 - ss) * self.power[i] + 1.0 + ss * xf;
            let rf = self.er[i] * self.er[i] + self.ei[i] * self.ei[i];
            let yf = self.tr[i] * self.tr[i] + self.ti[i] * self.ti[i];
            let (eh, yh) = (rf - self.eh[i], yf - self.yh[i]);
            pey += eh * yh;
            pyy += yh * yh;
            self.eh[i] = (1.0 - avg) * self.eh[i] + avg * rf;
            self.yh[i] = (1.0 - avg) * self.yh[i] + avg * yf;
            // kept for the step sizes below
            self.tr[i] = rf;
            self.ti[i] = yf;
        }
        let pyy = sqrtf(pyy);
        let pey = pey / pyy.max(1e-9);
        let alpha = (2.0 * avg * syy).min(0.5 * avg * see) / see;
        self.pey = (1.0 - alpha) * self.pey + alpha * pey;
        self.pyy = ((1.0 - alpha) * self.pyy + alpha * pyy).max(1.0);
        self.pey = self.pey.clamp(MIN_LEAK * self.pyy, self.pyy);
        self.leak = self.pey / self.pyy;
        let rer = ((0.0001 * sxx + 3.0 * self.leak * syy) / see).max(sey * sey / (1.0 + see * syy)).min(0.5);
        if !self.adapted && self.sum_adapt > PARTS as f32 && self.leak * syy > 0.03 * syy {
            self.adapted = true;
        }
        if self.adapted {
            for i in 0..BINS {
                let e = self.tr[i] + 1.0;
                let r = (self.leak * self.ti[i]).min(0.5 * e);
                self.power_1[i] = (0.7 * r + 0.3 * rer * e) / (e * (self.power[i] + 10.0));
            }
        } else {
            let rate = if sxx > WIN as f32 * 1000.0 { (0.25 * sxx).min(0.25 * see) / see } else { 0.0 };
            for i in 0..BINS {
                self.power_1[i] = rate / (self.power[i] + 10.0);
            }
            self.sum_adapt += rate;
        }
    }
}

/// Steps of the loudness curves that the delay search compares, 4 ms.
const STEP: usize = 64;
/// Curve compared at a time: 2 s.
const SPAN: usize = 500;
/// Longest delay looked for: 440 ms.
const LAGS: usize = 110;
/// The search runs this often, in steps.
const EVERY: usize = 125;
/// Where the filter should find the first echo: 12 ms in. The audio stalls now and then (a write to
/// flash stops everything), which moves the delay by up to that much either way; the filter then learns
/// the new place within its own length, far sooner than the search would find it.
const LEAD: usize = 192;

/// [`Aec`] with the search for the delay between the speaker queue and the microphone. The I2S buffers
/// make that delay a fifth of a second or so, set when playback starts and again whenever the audio
/// stalls, which is longer than the filter can learn by itself.
pub struct EchoCanceller {
    aec: Aec,
    /// What was played, as a ring; long enough for the largest delay.
    far: Vec<i16>,
    at: usize,
    delay: usize,
    /// Loudness of what was heard and what was played, as rings of [`STEP`]s.
    mic_env: Vec<f32>,
    far_env: Vec<f32>,
    env_at: usize,
    since: usize,
    /// A delay found once, waiting to be found again.
    pending: Option<usize>,
    silent: usize,
    block: Vec<i16>,
    /// For the search.
    scratch: (Vec<f32>, Vec<f32>),
}

const FAR: usize = 8192;
const ENV: usize = SPAN + LAGS + 4;

impl EchoCanceller {
    /// `delay` is the expected delay in samples, used until the search finds the real one.
    pub fn new(delay: usize) -> Self {
        Self::around(Aec::new(), delay)
    }

    /// As [`EchoCanceller::new`], around a filter made elsewhere: the filter's buffers are the ones
    /// read all the time, so a small computer may want to choose where they live.
    pub fn around(aec: Aec, delay: usize) -> Self {
        Self {
            aec,
            far: vec![0; FAR],
            at: 0,
            delay: delay.min(LAGS * STEP),
            mic_env: vec![0.0; ENV],
            far_env: vec![0.0; ENV],
            env_at: 0,
            since: 0,
            pending: None,
            silent: usize::MAX / 2,
            block: vec![0; BLOCK],
            scratch: (vec![0.0; SPAN], vec![0.0; SPAN + LAGS]),
        }
    }

    /// Samples between queueing a sound and hearing it, as currently believed.
    pub fn delay(&self) -> usize {
        self.delay
    }

    pub fn leak(&self) -> f32 {
        self.aec.leak()
    }

    /// Nothing has been played for a while, so there is no echo to take out.
    pub fn idle(&self) -> bool {
        self.silent > 40
    }

    /// One [`BLOCK`]: `far` is what was queued for the speaker while `mic` was recorded.
    pub fn process(&mut self, mic: &[i16], far: &[i16], out: &mut [i16], echo: &mut [f32]) {
        for (i, &s) in far.iter().enumerate() {
            self.far[(self.at + i) % FAR] = s;
        }
        self.at = (self.at + BLOCK) % FAR;
        let quiet = !far.iter().any(|&s| s.unsigned_abs() > 8);
        self.silent = if quiet { self.silent.saturating_add(1) } else { 0 };
        // long after the last sound there is nothing to learn the delay from
        if self.silent < SPAN * STEP / BLOCK {
            let level = |pcm: &[i16]| sqrtf(pcm.iter().map(|&s| s as f32 * s as f32).sum::<f32>() / pcm.len() as f32);
            for (m, f) in mic.chunks_exact(STEP).zip(far.chunks_exact(STEP)) {
                self.mic_env[self.env_at] = level(m);
                self.far_env[self.env_at] = level(f);
                self.env_at = (self.env_at + 1) % ENV;
            }
            self.since += BLOCK / STEP;
            if self.since >= EVERY {
                self.since = 0;
                self.search();
            }
        }
        let from = (self.at + 2 * FAR - BLOCK - self.delay) % FAR;
        let mut any = false;
        for (i, b) in self.block.iter_mut().enumerate() {
            *b = self.far[(from + i) % FAR];
            any |= *b != 0;
        }
        if self.idle() && !any {
            // nothing to cancel; the filter keeps what it knows about the room
            out.copy_from_slice(mic);
            echo.fill(0.0);
            return;
        }
        for i in (0..BLOCK).step_by(N) {
            self.aec.process(&mic[i..i + N], &self.block[i..i + N], &mut out[i..i + N], &mut echo[i..i + N]);
        }
    }

    /// Slide the played loudness along the heard loudness and take the best fit.
    fn search(&mut self) {
        // oldest first: SPAN steps of the microphone, and of the speaker reaching LAGS further back
        let (mic, far) = (&mut self.scratch.0, &mut self.scratch.1);
        for (i, m) in mic.iter_mut().enumerate() {
            *m = self.mic_env[(self.env_at + 2 * ENV - SPAN + i) % ENV];
        }
        for (i, f) in far.iter_mut().enumerate() {
            *f = self.far_env[(self.env_at + 2 * ENV - SPAN - LAGS + i) % ENV];
        }
        let active = far[LAGS..].iter().filter(|&&v| v > 100.0).count();
        if active < SPAN / 5 {
            return;
        }
        let mm = mic.iter().sum::<f32>() / SPAN as f32;
        mic.iter_mut().for_each(|m| *m -= mm);
        let mvar: f32 = mic.iter().map(|m| m * m).sum();
        // sums over the window of the speaker's curve, slid along with the lag
        let (mut sum, mut squares) = (0.0f32, 0.0f32);
        for f in &far[LAGS..] {
            sum += f;
            squares += f * f;
        }
        let mut best = (0.0f32, 0);
        for lag in 0..LAGS {
            let f = &far[LAGS - lag..][..SPAN];
            if lag > 0 {
                let (new, old) = (f[0], far[LAGS - lag + SPAN]);
                sum += new - old;
                squares += new * new - old * old;
            }
            // the microphone's curve has no mean left, so the speaker's mean drops out of the product
            let cov: f32 = mic.iter().zip(f).map(|(a, b)| a * b).sum();
            let fvar = squares - sum * sum / SPAN as f32;
            let r = cov / sqrtf(mvar * fvar.max(0.0)).max(1e-9);
            if r > best.0 {
                best = (r, lag);
            }
        }
        if best.0 < 0.6 {
            self.pending = None;
            return;
        }
        let found = (best.1 * STEP).saturating_sub(LEAD);
        if found.abs_diff(self.delay) <= 2 * STEP {
            self.pending = None;
        } else if self.pending.is_some_and(|p| p.abs_diff(found) <= STEP) {
            self.delay = found;
            self.pending = None;
            self.aec.reset();
        } else {
            self.pending = Some(found);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Speech-like noise: bursts with a changing spectrum.
    pub fn babble(seed: u32, n: usize, amp: f32) -> Vec<i16> {
        let mut s = seed;
        let mut rnd = || {
            s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (s >> 8) as f32 / 8_388_608.0 - 1.0
        };
        let (mut lp, mut env, mut k) = (0.0f32, 0.0f32, 0.3f32);
        (0..n)
            .map(|i| {
                if i % 1600 == 0 {
                    env = if rnd() > -0.4 { 0.3 + 0.7 * rnd().abs() } else { 0.0 };
                    k = 0.1 + 0.6 * rnd().abs();
                }
                lp += k * (rnd() - lp);
                (lp * env * amp * 3.0).clamp(-32000.0, 32000.0) as i16
            })
            .collect()
    }

    /// A small speaker next to the microphone in a room: a strong direct path and a decaying tail.
    fn room(seed: u32) -> Vec<f32> {
        let mut s = seed;
        let mut rnd = || {
            s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (s >> 8) as f32 / 8_388_608.0 - 1.0
        };
        let mut h = vec![0.0f32; 600];
        h[4] = 0.5;
        h[5] = -0.3;
        for (i, v) in h.iter_mut().enumerate().skip(6) {
            *v = 0.08 * rnd() * expf(-(i as f32) / 120.0);
        }
        h
    }

    fn convolve(x: &[i16], h: &[f32], delay: usize) -> Vec<f32> {
        (0..x.len()).map(|n| h.iter().enumerate().filter(|(k, _)| n >= k + delay).map(|(k, h)| h * x[n - k - delay] as f32).sum()).collect()
    }

    fn power(x: impl Iterator<Item = f32>) -> f32 {
        let (mut sum, mut n) = (0.0, 0);
        for v in x {
            sum += v * v;
            n += 1;
        }
        10.0 * libm::log10f(sum / n as f32 + 1e-9)
    }

    fn run(c: &mut EchoCanceller, mic: &[i16], far: &[i16]) -> Vec<i16> {
        let mut out = vec![0i16; mic.len()];
        let mut echo = [0.0; BLOCK];
        for ((m, f), o) in mic.chunks_exact(BLOCK).zip(far.chunks_exact(BLOCK)).zip(out.chunks_exact_mut(BLOCK)) {
            c.process(m, f, o, &mut echo);
        }
        out
    }

    #[test]
    fn takes_out_the_echo_and_keeps_the_talker() {
        let n = 16_000 * 12;
        let far = babble(1, n, 6000.0);
        let echo = convolve(&far, &room(7), 40);
        let near = babble(99, n, 1500.0);
        let from = 16_000 * 8;
        // echo alone at first, then someone talks over it
        let mic: Vec<i16> = (0..n).map(|i| (echo[i] + if i >= from { near[i] as f32 } else { 0.0 } + (i % 7) as f32 - 3.0) as i16).collect();
        let mut c = EchoCanceller::new(0);
        let out = run(&mut c, &mic, &far);
        let before = power(echo[16_000 * 5..from].iter().copied());
        let after = power(out[16_000 * 5..from].iter().map(|&v| v as f32));
        assert!(before - after > 25.0, "echo only {:.1} dB down", before - after);
        std::println!("echo {:.1} dB down", before - after);
        // with both talking, what is left is the talker
        let left = power(out[from + 16_000..].iter().zip(&near[from + 16_000..]).map(|(o, v)| (o - v) as f32));
        let talker = power(near[from + 16_000..].iter().map(|&v| v as f32));
        std::println!("talker {:.1} dB above the rest", talker - left);
        assert!(talker - left > 10.0, "talker only {:.1} dB above what is left of the echo", talker - left);
    }

    #[test]
    fn finds_the_delay_again_after_a_stall() {
        let n = 16_000 * 16;
        let far = babble(3, n, 6000.0);
        let h = room(11);
        let (a, b) = (convolve(&far, &h, 3000), convolve(&far, &h, 4100));
        let half = n / 2;
        let mic: Vec<i16> = (0..n).map(|i| if i < half { a[i] } else { b[i] } as i16).collect();
        let mut c = EchoCanceller::new(0);
        let out = run(&mut c, &mic, &far);
        for (name, at, delay) in [("start", half - 16_000 * 2, 3000), ("stall", n - 16_000 * 2, 4100usize)] {
            let before = power(mic[at..at + 32_000].iter().map(|&v| v as f32));
            let after = power(out[at..at + 32_000].iter().map(|&v| v as f32));
            assert!(before - after > 20.0, "after the {name}: {:.1} dB", before - after);
            let _ = delay;
            std::println!("{name}: {:.1} dB", before - after);
        }
        assert!((4100 - LEAD - 128..=4100).contains(&c.delay()), "delay {}", c.delay());
    }

    #[test]
    fn leaves_the_microphone_alone_when_nothing_plays() {
        let near = babble(5, BLOCK * 60, 2000.0);
        let mut c = EchoCanceller::new(3000);
        let out = run(&mut c, &near, &vec![0; near.len()]);
        assert!(out == near);
    }
}
