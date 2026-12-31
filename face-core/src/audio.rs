//! Speech helpers for the voice pipeline. Recorded audio is 16-bit little-endian mono at 16 kHz.

use alloc::vec;
use alloc::vec::Vec;
use libm::{ceilf, cosf, floorf, log10f, sinf, sqrtf};

const PI: f32 = core::f32::consts::PI;
/// 100 ms of 16 kHz audio, in bytes.
const WIN: usize = 3200;

fn rms(pcm: impl Iterator<Item = i16>) -> f32 {
    let (mut sum, mut n) = (0f32, 0u32);
    for s in pcm {
        sum += s as f32 * s as f32;
        n += 1;
    }
    sqrtf(sum / n.max(1) as f32)
}

fn samples(pcm: &[u8]) -> impl Iterator<Item = i16> + '_ {
    pcm.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]))
}

/// Tells speech from room noise in 100 ms steps, to know when someone starts and stops talking.
pub struct Talk {
    hp: (f32, f32),
    sum: f32,
    n: usize,
    floor: f32,
    /// Recent steps, newest in bit 0, set when louder than the room.
    recent: u32,
    heard: bool,
    quiet: u32,
    /// The last second of steps, and how many there have been.
    levels: [f32; 10],
    steps: usize,
    /// The loudest step so far.
    loudest: f32,
}

impl Default for Talk {
    fn default() -> Self {
        Self { hp: (0.0, 0.0), sum: 0.0, n: 0, floor: -57.0, recent: 0, heard: false, quiet: 0, levels: [0.0; 10], steps: 0, loudest: -120.0 }
    }
}

impl Talk {
    /// As the default, but knowing how loud the room is (dBFS, see [`Talk::floor`]) instead of
    /// finding out over the first half minute, during which a noisy room counts as speech.
    pub fn in_room(floor: f32) -> Self {
        Self { floor: floor.clamp(-75.0, -39.0), ..Default::default() }
    }

    /// The level of the room without speech, as far as it has been heard.
    pub fn floor(&self) -> f32 {
        self.floor
    }

    pub fn feed(&mut self, pcm: &[u8]) {
        for s in samples(pcm) {
            // 200 Hz high-pass: most of the room noise is rumble below the voice
            let y = 0.9245 * (self.hp.1 + s as f32 - self.hp.0);
            self.hp = (s as f32, y);
            self.sum += y * y;
            self.n += 1;
            if self.n == WIN / 2 {
                let db = 10.0 * log10f((self.sum / self.n as f32 / (32768.0 * 32768.0)).max(1e-12));
                (self.sum, self.n) = (0.0, 0);
                self.step(db);
            }
        }
    }

    fn step(&mut self, db: f32) {
        let above = |floor: f32| (floor + 9.0).clamp(-48.0, -30.0);
        self.levels[self.steps % 10] = db;
        self.steps += 1;
        self.loudest = self.loudest.max(db);
        // A voice rises and falls with every syllable. A level that holds for a whole second is the
        // room (a fan that came on, a hum that swelled), however much louder than before.
        let (lo, hi) = self.levels.iter().fold((f32::MAX, f32::MIN), |(lo, hi), &l| (lo.min(l), hi.max(l)));
        if self.steps >= 10 && hi - lo < 4.0 && lo > self.floor + 2.0 {
            self.floor = lo;
            self.recent = 0;
            // and what passed for speech on the way up was the room too, unless something was louder still
            self.heard &= self.loudest > above(lo);
        }
        self.floor = db.min(self.floor + 0.05).max(-75.0);
        let loud = db > above(self.floor);
        self.recent = self.recent << 1 | loud as u32;
        // a click or knock is one or two steps; a word is longer
        self.heard |= (self.recent & 0b11111).count_ones() >= 3;
        self.quiet = if self.talking() { 0 } else { self.quiet + 1 };
    }

    /// Someone has spoken since the start.
    pub fn heard(&self) -> bool {
        self.heard
    }

    pub fn talking(&self) -> bool {
        (self.recent & 0b111).count_ones() >= 2
    }

    /// Seconds since the last speech.
    pub fn quiet_secs(&self) -> f32 {
        self.quiet as f32 / 10.0
    }
}

/// Byte offset in the middle of the quietest 200 ms within `from..to`, so a cut there misses words.
pub fn quiet_cut(pcm: &[u8], from: usize, to: usize) -> usize {
    let to = to.min(pcm.len());
    let mut best = (f32::MAX, to & !1);
    let mut at = from & !1;
    while at + 2 * WIN <= to {
        let level = rms(samples(&pcm[at..at + 2 * WIN]));
        if level < best.0 {
            best = (level, at + WIN);
        }
        at += WIN / 2;
    }
    best.1
}

/// What the mouth needs to know about a few milliseconds of speech.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VoiceLevel {
    /// Loudness, 0..1.
    pub open: f32,
    /// 0 for round vowels .. 1 for hissing consonants.
    pub bright: f32,
}

impl VoiceLevel {
    pub fn of(pcm: &[i16]) -> Self {
        let db = 20.0 * log10f((rms(pcm.iter().copied()) / 32768.0).max(1e-6));
        let crossings = pcm.windows(2).filter(|w| (w[0] < 0) != (w[1] < 0)).count();
        let zcr = crossings as f32 / pcm.len().max(1) as f32;
        Self { open: ((db + 42.0) / 28.0).clamp(0.0, 1.0), bright: ((zcr - 0.06) / 0.3).clamp(0.0, 1.0) }
    }
}

/// Streaming sample-rate converter (polyphase windowed sinc).
pub struct Resampler {
    up: usize,
    down: usize,
    taps: usize,
    table: Vec<f32>,
    hist: Vec<f32>,
    phase: usize,
    /// Inputs still needed before the next output.
    wait: usize,
}

impl Resampler {
    pub fn new(from: u32, to: u32) -> Self {
        let g = gcd(from, to);
        let (up, down) = ((to / g) as usize, (from / g) as usize);
        let ratio = from as f32 / to as f32;
        let half = ceilf(8.0 * ratio.max(1.0)) as usize;
        let taps = 2 * half;
        let fc = 0.92 / ratio.max(1.0);
        let mut table = vec![0f32; up * taps];
        for (p, row) in table.chunks_exact_mut(taps).enumerate() {
            let frac = p as f32 / up as f32;
            for (j, h) in row.iter_mut().enumerate() {
                let d = j as f32 - (half - 1) as f32 - frac;
                let x = PI * fc * d;
                let sinc = if x.abs() < 1e-4 { 1.0 } else { sinf(x) / x };
                *h = sinc * (0.5 + 0.5 * cosf(PI * d / half as f32));
            }
            let sum: f32 = row.iter().sum();
            row.iter_mut().for_each(|h| *h /= sum);
        }
        Self { up, down, taps, table, hist: vec![0.0; taps], phase: 0, wait: half + 1 }
    }

    pub fn push(&mut self, x: i16, mut out: impl FnMut(i16)) {
        self.hist.copy_within(1.., 0);
        self.hist[self.taps - 1] = x as f32;
        self.wait -= 1;
        while self.wait == 0 {
            let row = &self.table[self.phase * self.taps..][..self.taps];
            let y: f32 = row.iter().zip(&self.hist).map(|(h, s)| h * s).sum();
            out(floorf(y + 0.5).clamp(-32768.0, 32767.0) as i16);
            self.phase += self.down;
            self.wait = self.phase / self.up;
            self.phase %= self.up;
        }
    }
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 {
        a
    } else {
        gcd(b, a % b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hz: f32, rate: f32, amp: f32, n: usize) -> Vec<i16> {
        (0..n).map(|i| (amp * sinf(2.0 * PI * hz * i as f32 / rate)) as i16).collect()
    }

    fn bytes(pcm: &[i16]) -> Vec<u8> {
        pcm.iter().flat_map(|s| s.to_le_bytes()).collect()
    }

    fn convert(from: u32, hz: f32) -> Vec<i16> {
        let mut r = Resampler::new(from, 16_000);
        let mut out = Vec::new();
        for s in tone(hz, from as f32, 10_000.0, from as usize) {
            r.push(s, |y| out.push(y));
        }
        out
    }

    #[test]
    fn resampling_keeps_speech_and_drops_what_would_alias() {
        for from in [24_000, 44_100, 16_000, 8_000] {
            let out = convert(from, 1000.0);
            assert!((out.len() as i32 - 16_000).abs() < 40, "{from}: {} samples", out.len());
            let level = rms(out[1000..15_000].iter().copied());
            assert!((level - 7071.0).abs() < 150.0, "{from}: rms {level}");
        }
        for from in [24_000, 44_100] {
            let level = rms(convert(from, 10_500.0)[1000..15_000].iter().copied());
            assert!(level < 100.0, "{from}: alias rms {level}");
        }
    }

    #[test]
    fn cuts_land_in_the_pause() {
        let mut pcm = tone(300.0, 16_000.0, 5000.0, 48_000);
        pcm[30_000..36_000].fill(0);
        let cut = quiet_cut(&bytes(&pcm), 32_000, 96_000);
        assert_eq!(cut % 2, 0);
        assert!((60_000..72_000).contains(&cut), "cut at {cut}");
    }

    fn talk(levels: &[(f32, usize)]) -> Talk {
        let mut t = Talk::default();
        for &(db, steps) in levels {
            let amp = libm::powf(10.0, db / 20.0) * 32768.0 * core::f32::consts::SQRT_2;
            t.feed(&bytes(&tone(1000.0, 16_000.0, amp, steps * 1600)));
        }
        t
    }

    #[test]
    fn hears_speech_but_not_the_room_or_a_button() {
        // levels measured on the device
        assert!(!talk(&[(-57.0, 50)]).heard());
        assert!(!talk(&[(-57.0, 10), (-20.0, 1), (-57.0, 10), (-20.0, 2), (-57.0, 10)]).heard());
        let t = talk(&[(-57.0, 20), (-25.0, 6), (-57.0, 5), (-38.0, 8)]);
        assert!(t.heard() && t.talking() && t.quiet_secs() == 0.0);
    }

    #[test]
    fn notices_the_pause_after_speech() {
        let t = talk(&[(-57.0, 10), (-25.0, 20), (-56.0, 15)]);
        assert!(t.heard() && !t.talking());
        assert!((1.2..=1.6).contains(&t.quiet_secs()), "{}", t.quiet_secs());
        // a click in the pause doesn't restart it
        assert!(talk(&[(-25.0, 20), (-56.0, 8), (-20.0, 1), (-56.0, 6)]).quiet_secs() > 1.2);
    }

    #[test]
    fn adapts_to_a_noisy_room() {
        let t = talk(&[(-44.0, 300), (-22.0, 10), (-44.0, 15)]);
        assert!(t.heard() && t.quiet_secs() > 1.2, "{}", t.quiet_secs());
    }

    #[test]
    fn a_hum_that_swells_is_not_speech() {
        // a fan coming on over a second and staying on, as recorded at a desk
        let mut steps = vec![(-52.0, 30)];
        steps.extend((0..10).map(|i| (-52.0 + 1.3 * i as f32, 1)));
        steps.extend((0..80).map(|i| (-39.0 - (i % 3) as f32, 1)));
        let t = talk(&steps);
        assert!(!t.heard() && !t.talking());
        // someone speaking over it is still heard, and their pause noticed
        steps.extend([(-24.0, 3), (-39.0, 1), (-22.0, 4), (-33.0, 1), (-25.0, 3), (-39.0, 14)]);
        let t = talk(&steps);
        assert!(t.heard() && t.quiet_secs() > 1.2, "{}", t.quiet_secs());
    }

    #[test]
    fn mouth_follows_loudness_and_tone() {
        assert_eq!(VoiceLevel::of(&[0; 320]).open, 0.0);
        let vowel = VoiceLevel::of(&tone(400.0, 16_000.0, 9000.0, 320));
        let hiss = VoiceLevel::of(&tone(5500.0, 16_000.0, 9000.0, 320));
        assert!(vowel.open > 0.7 && vowel.bright < 0.1, "{vowel:?}");
        assert!(hiss.bright > 0.9, "{hiss:?}");
    }
}
