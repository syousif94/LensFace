//! Audio codec: ES8311 (I2C 0x18) on I2S0 (MCLK G18, BCLK G17, WS G15, DIN G16, DOUT G21), microphone
//! and speaker at once. Register sequence follows Espressif's esp_codec_dev ES8311 driver (slave mode,
//! MCLK = 256 x fs, 16-bit I2S) as used by the StopWatch factory firmware.
//!
//! One thread does all the sound: for every 32 ms block it reads from the microphone it hands the codec
//! the next block for the speaker (silence when nothing plays), so the two stay a fixed distance apart
//! and the echo canceller (`face_core::aec`) can take the face's own voice out of what it hears. The
//! cleaned block goes to the wake word, to the chat, and into an RMS level and 8 band levels for the
//! listening waveform.

use crate::speaker::Speaker;
use crate::voice::Voice;
use anyhow::{anyhow, Result};
use embedded_hal::i2c::I2c;
use esp_idf_svc::hal::delay::BLOCK;
use esp_idf_svc::hal::gpio::{InputPin, OutputPin};
use esp_idf_svc::hal::i2c::I2cDriver;
use esp_idf_svc::hal::i2s::config::{Config, DataBitWidth, SlotMode, StdClkConfig, StdConfig, StdGpioConfig, StdSlotConfig};
use esp_idf_svc::hal::i2s::{I2s, I2sBiDir, I2sDriver, I2sDriverRef, I2sRx, I2sTx};
use face_core::aec::{EchoCanceller, BLOCK as HALF};
use face_core::wake::Wake;
use face_core::NB;
use log::{info, warn};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

const CODEC: u8 = 0x18;
pub const RATE: u32 = 16_000;
const BLOCK_N: usize = 512;
/// Band centres (Hz), roughly log-spaced over the speech range.
const FREQS: [f32; NB] = [180.0, 320.0, 520.0, 800.0, 1200.0, 1800.0, 2700.0, 4000.0];

#[derive(Clone, Copy, Debug, Default)]
pub struct Levels {
    /// 0..1 per band.
    pub bands: [f32; NB],
    /// RMS level in dBFS.
    pub db: f32,
    /// How sure the wake word is that it was just said, 0..1.
    pub wake: f32,
}

/// Whether hearing the wake word does anything (the setup page's switch).
static WAKE: AtomicBool = AtomicBool::new(true);

/// How easily it is heard, as the bits of a float (see `Wake::set_sensitivity`).
static SENSITIVITY: AtomicU32 = AtomicU32::new(0x3f00_0000); // 0.5
/// Set when the tuned network in flash has changed.
static RELOAD: AtomicBool = AtomicBool::new(false);

pub fn set_wake(on: bool, sensitivity: f32) {
    WAKE.store(on, Ordering::Release);
    SENSITIVITY.store(sensitivity.to_bits(), Ordering::Release);
}

/// Have the audio thread read the wake word's network again (after `tuned::save`).
pub fn reload_wake() {
    RELOAD.store(true, Ordering::Release);
}

/// Recording for the setup page's "teach it your voice": what the microphone hears, echo removed.
pub mod teach {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    /// While a recording runs the wake word starts no chat: the word is being said over and over.
    pub static ON: AtomicBool = AtomicBool::new(false);
    /// Samples still wanted, and those so far.
    static TAPE: Mutex<(usize, Vec<i16>)> = Mutex::new((0, Vec::new()));
    pub const MAX_SECS: u32 = 20;

    pub fn add(clean: &[i16]) {
        if ON.load(Ordering::Acquire) {
            let mut t = TAPE.lock().unwrap();
            let n = t.0.min(clean.len());
            t.1.extend_from_slice(&clean[..n]);
            t.0 -= n;
        }
    }

    /// Record `secs` seconds (at most 20). `None` if another recording is running or the microphone
    /// is off, as it is when the face sleeps.
    pub fn record(secs: u32) -> Option<Vec<i16>> {
        let want = (secs.clamp(1, MAX_SECS) * super::RATE) as usize;
        if ON.swap(true, Ordering::AcqRel) {
            return None;
        }
        *TAPE.lock().unwrap() = (want, Vec::with_capacity(want));
        let until = Instant::now() + Duration::from_secs(secs as u64 + 3);
        let done = loop {
            std::thread::sleep(Duration::from_millis(50));
            if TAPE.lock().unwrap().0 == 0 {
                break true;
            }
            if Instant::now() > until {
                break false;
            }
        };
        ON.store(false, Ordering::Release);
        let pcm = std::mem::take(&mut TAPE.lock().unwrap().1);
        done.then_some(pcm)
    }
}

/// Samples between handing a block to the codec and hearing it in the microphone, roughly; the echo
/// canceller finds the real figure.
const ECHO_DELAY: usize = 3400;

/// Whether the I2S channels are wanted off (for sleep), and whether the audio thread has switched them
/// off; the condition both sides wait on.
static PAUSED: (Mutex<(bool, bool)>, Condvar) = (Mutex::new((false, false)), Condvar::new());

/// Stop or restart the I2S channels, microphone and speaker. Running, they keep the chip from dozing.
/// Stopping returns once both are off, so the codec can be put in standby straight after.
pub fn pause(on: bool) {
    let mut p = PAUSED.0.lock().unwrap();
    p.0 = on;
    PAUSED.1.notify_all();
    if on {
        // the thread notices within a block; the limit is for a thread that never started
        let _ = PAUSED.1.wait_timeout_while(p, Duration::from_millis(500), |p| p.0 && !p.1).unwrap();
    }
}

/// Put the codec in its standby state (register sequence: esp_codec_dev's `es8311_suspend`).
/// [`codec_resume`] brings it back.
pub fn codec_suspend(bus: &mut impl I2c) -> Result<()> {
    for (r, v) in [(0x32, 0x00), (0x17, 0x00), (0x0E, 0xFF), (0x12, 0x02), (0x14, 0x00), (0x0D, 0xFA), (0x15, 0x00), (0x02, 0x10), (0x00, 0x00), (0x00, 0x1F), (0x01, 0x30), (0x01, 0x00), (0x45, 0x00), (0x0D, 0xFC), (0x02, 0x00)] {
        bus.write(CODEC, &[r, v]).map_err(|e| anyhow!("es8311 standby {r:#04x}: {e:?}"))?;
    }
    Ok(())
}

/// Set the codec up again after [`codec_suspend`]; the I2S clocks must be running. The volume is
/// back at the codec's default afterwards.
pub fn codec_resume(i2c: &mut I2cDriver) -> Result<()> {
    codec_init(i2c)
}

/// The receive half of the I2S driver.
struct Rx(I2sDriverRef<'static, I2sRx>);
/// The transmit half.
struct Tx(I2sDriverRef<'static, I2sTx>);

// SAFETY: the driver is leaked, and each half only touches its own channel handle.
unsafe impl Send for Rx {}
unsafe impl Send for Tx {}

impl Tx {
    /// Stop or restart the I2S clocks, which the codec runs on.
    fn enable(&mut self, on: bool) {
        if let Err(e) = if on { self.0.tx_enable() } else { self.0.tx_disable() } {
            warn!("speaker clocks: {e}");
        }
    }

    /// Play mono samples, blocking while the DMA buffers are full.
    fn play(&mut self, pcm: &[i16]) {
        let mut raw = [0u8; 1280];
        for part in pcm.chunks(raw.len() / 4) {
            for (f, s) in raw.chunks_exact_mut(4).zip(part) {
                let b = s.to_le_bytes();
                f.copy_from_slice(&[b[0], b[1], b[0], b[1]]);
            }
            if let Err(e) = self.0.write_all(&raw[..part.len() * 4], BLOCK) {
                warn!("speaker write: {e}");
            }
        }
    }
}

/// Set the DAC volume, 0..1, on the factory firmware's scale (-50 dB to 0 dB, 0 mutes).
pub fn set_volume(bus: &mut impl I2c, v: f32) -> Result<()> {
    let reg = if v <= 0.0 { 0 } else { ((95.5 - 50.0 * (1.0 - v)) * 2.0) as u8 };
    bus.write(CODEC, &[0x32, reg]).map_err(|e| anyhow!("es8311 volume: {e:?}"))
}

fn wr(i2c: &mut I2cDriver, reg: u8, v: u8) -> Result<()> {
    i2c.write(CODEC, &[reg, v], BLOCK).map_err(|e| anyhow!("es8311 write {reg:#04x}: {e}"))
}

fn rd(i2c: &mut I2cDriver, reg: u8) -> Result<u8> {
    let mut b = [0u8];
    i2c.write_read(CODEC, &[reg], &mut b, BLOCK).map_err(|e| anyhow!("es8311 read {reg:#04x}: {e}"))?;
    Ok(b[0])
}

fn codec_init(i2c: &mut I2cDriver) -> Result<()> {
    info!("ES8311 id {:#04x}{:02x}", rd(i2c, 0xFD)?, rd(i2c, 0xFE)?);
    // open
    if rd(i2c, 0x0D)? != 0xFA {
        wr(i2c, 0x0D, 0xFA)?;
    }
    wr(i2c, 0x44, 0x08)?; // the first write after power-up can be dropped; repeat it
    wr(i2c, 0x44, 0x08)?;
    for (r, v) in [(0x01, 0x30), (0x02, 0x00), (0x03, 0x10), (0x16, 0x24), (0x04, 0x10), (0x05, 0x00), (0x0B, 0x00), (0x0C, 0x00), (0x10, 0x1F), (0x11, 0x7F), (0x00, 0x80)] {
        wr(i2c, r, v)?;
    }
    let r0 = rd(i2c, 0x00)? & 0xBF; // slave
    wr(i2c, 0x00, r0)?;
    wr(i2c, 0x01, 0x3F)?; // clocks on, MCLK from the pin, not inverted
    let r6 = rd(i2c, 0x06)? & !0x20;
    wr(i2c, 0x06, r6)?;
    wr(i2c, 0x13, 0x10)?;
    wr(i2c, 0x1B, 0x0A)?;
    wr(i2c, 0x1C, 0x6A)?;
    // clocks for 16 kHz from a 4.096 MHz MCLK: pre_div 1, x1, adc_div 1, single speed,
    // LRCK = MCLK / 256, BCLK = MCLK / 4, ADC OSR 0x10, DAC OSR 0x20
    let r2 = rd(i2c, 0x02)? & 0x07;
    wr(i2c, 0x02, r2)?;
    wr(i2c, 0x05, 0x00)?;
    let r3 = rd(i2c, 0x03)? & 0x80;
    wr(i2c, 0x03, r3 | 0x10)?;
    let r4 = rd(i2c, 0x04)? & 0x80;
    wr(i2c, 0x04, r4 | 0x20)?;
    let r7 = rd(i2c, 0x07)? & 0xC0;
    wr(i2c, 0x07, r7)?;
    wr(i2c, 0x08, 0xFF)?;
    let r6 = rd(i2c, 0x06)? & 0xE0;
    wr(i2c, 0x06, r6 | 0x03)?;
    // 16-bit, standard I2S, ADC output unmuted
    let sdp_in = (rd(i2c, 0x09)? | 0x0C) & 0xFC & 0xBF;
    let sdp_out = (rd(i2c, 0x0A)? | 0x0C) & 0xFC & 0xBF;
    wr(i2c, 0x09, sdp_in)?;
    wr(i2c, 0x0A, sdp_out)?;
    // start the ADC and DAC paths, analog mic
    for (r, v) in [(0x17, 0xBF), (0x0E, 0x02), (0x12, 0x00), (0x14, 0x1A), (0x0D, 0x01), (0x15, 0x40), (0x37, 0x08), (0x45, 0x00)] {
        wr(i2c, r, v)?;
    }
    let r31 = rd(i2c, 0x31)? & 0x9F; // DAC unmuted
    wr(i2c, 0x31, r31)?;
    wr(i2c, 0x16, 0x05)?; // mic PGA +30 dB, as the factory firmware
    Ok(())
}

/// Start I2S, configure the codec and spawn the audio thread.
#[allow(clippy::too_many_arguments)]
pub fn start<I: I2s + 'static>(
    i2s: I,
    bclk: impl InputPin + OutputPin + 'static,
    din: impl InputPin + 'static,
    dout: impl OutputPin + 'static,
    mclk: impl InputPin + OutputPin + 'static,
    ws: impl InputPin + OutputPin + 'static,
    i2c: &mut I2cDriver,
    voice: Voice,
    speaker: Speaker,
) -> Result<Arc<Mutex<Levels>>> {
    // 4 x 62 ms: the I2S interrupt is held off while flash is erased, so each buffer must outlast that
    let cfg = StdConfig::new(
        // auto_clear: play silence, not the last buffer again, when nothing is queued
        Config::default().dma_buffer_count(4).frames_per_buffer(1000).auto_clear(true),
        StdClkConfig::from_sample_rate_hz(RATE),
        StdSlotConfig::philips_slot_default(DataBitWidth::Bits16, SlotMode::Stereo),
        StdGpioConfig::default(),
    );
    let mut io: I2sDriver<'static, I2sBiDir> = I2sDriver::new_std_bidir(i2s, &cfg, bclk, din, dout, Some(mclk), ws)?;
    io.tx_enable()?; // MCLK must run before the codec is clocked
    io.rx_enable()?;
    codec_init(i2c)?;
    let (rx, tx) = Box::leak(Box::new(io)).split();
    let (rx, tx) = (Rx(rx), Tx(tx));
    let levels = Arc::new(Mutex::new(Levels { db: -120.0, ..Default::default() }));
    let out = levels.clone();
    // Everything here lives in PSRAM: the data cache holds what the filter and the network touch, and
    // internal RAM is too scarce (Wi-Fi fails to start with 30 KB less of it).
    let canceller = EchoCanceller::new(ECHO_DELAY);
    let wake = crate::tuned::wake();
    if wake.is_none() {
        warn!("no wake word: its network didn't load");
    }
    // above the drawing and the chat, so the speaker and the microphone are never kept waiting
    crate::spawn_psram_at("audio", 10 * 1024, 12, move || run(rx, tx, out, voice, speaker, canceller, wake))?;
    Ok(levels)
}

fn run(mut rx: Rx, mut tx: Tx, out: Arc<Mutex<Levels>>, voice: Voice, speaker: Speaker, mut canceller: EchoCanceller, mut wake: Option<Wake>) {
    let coeff: [f32; NB] = FREQS.map(|f| 2.0 * (2.0 * core::f32::consts::PI * f / RATE as f32).cos());
    let mut raw = vec![0u8; BLOCK_N * 4]; // stereo 16-bit frames
    let mut heard = vec![0i16; BLOCK_N];
    let mut far = vec![0i16; BLOCK_N];
    let mut clean = vec![0i16; BLOCK_N];
    let mut echo = vec![0f32; HALF];
    let mut mono = vec![0f32; BLOCK_N];
    let (mut spent, mut blocks, mut since) = (Duration::ZERO, 0u32, Instant::now());
    let mut parts = [Duration::ZERO; 2];
    let (mut last, mut gap) = (Instant::now(), Duration::ZERO);
    let mut sensitivity = f32::NAN;
    loop {
        if RELOAD.swap(false, Ordering::AcqRel) {
            wake = crate::tuned::wake();
            sensitivity = f32::NAN;
        }
        let s = f32::from_bits(SENSITIVITY.load(Ordering::Acquire));
        if s != sensitivity {
            sensitivity = s;
            if let Some(w) = wake.as_mut() {
                w.set_sensitivity(s);
            }
        }
        if PAUSED.0.lock().unwrap().0 {
            if let Err(e) = rx.0.rx_disable() {
                warn!("mic stop: {e}");
            }
            tx.enable(false);
            let mut p = PAUSED.0.lock().unwrap();
            p.1 = true;
            PAUSED.1.notify_all();
            let mut p = PAUSED.1.wait_while(p, |p| p.0).unwrap();
            p.1 = false;
            drop(p);
            tx.enable(true);
            if let Err(e) = rx.0.rx_enable() {
                warn!("mic start: {e}");
            }
        }
        let mut got = 0;
        while got < raw.len() {
            match rx.0.read(&mut raw[got..], BLOCK) {
                Ok(n) => got += n,
                Err(e) => {
                    warn!("mic read: {e}");
                    return;
                }
            }
        }
        // a block out for every block in keeps the speaker a fixed distance behind the microphone
        speaker.pull(&mut far);
        tx.play(&far);
        let began = Instant::now();
        gap = gap.max(began - last);
        last = began;
        // the ADC lands in one slot; take whichever channel carries the signal
        let s = |i: usize, ch: usize| i16::from_le_bytes([raw[i * 4 + ch * 2], raw[i * 4 + ch * 2 + 1]]) as f32;
        let energy = |ch: usize| (0..BLOCK_N).map(|i| s(i, ch) * s(i, ch)).sum::<f32>();
        let ch = if energy(0) >= energy(1) { 0 } else { 1 };
        let mean = (0..BLOCK_N).map(|i| s(i, ch)).sum::<f32>() / BLOCK_N as f32;
        for (i, h) in heard.iter_mut().enumerate() {
            *h = (s(i, ch) - mean) as i16;
        }
        #[cfg(feature = "capture")]
        capture::mix(&mut heard);
        let mut score = 0.0;
        for ((h, f), c) in heard.chunks_exact(HALF).zip(far.chunks_exact(HALF)).zip(clean.chunks_exact_mut(HALF)) {
            let t0 = Instant::now();
            canceller.process(h, f, c, &mut echo);
            parts[0] += t0.elapsed();
            let t0 = Instant::now();
            if let Some(w) = wake.as_mut() {
                let said = w.push(c, (!canceller.idle()).then_some((&echo[..], canceller.leak())));
                score = w.score;
                if said && WAKE.load(Ordering::Acquire) && !teach::ON.load(Ordering::Acquire) {
                    info!("wake word, score {score:.2}");
                    voice.heard_name();
                } else if said && cfg!(feature = "capture") {
                    info!("wake word while switched off, score {score:.2}");
                }
            }
            parts[1] += t0.elapsed();
        }
        #[cfg(feature = "capture")]
        capture::add(&heard, &far, &clean);
        teach::add(&clean);
        voice.push(clean.iter().copied());
        for (m, c) in mono.iter_mut().zip(&clean) {
            *m = *c as f32;
        }
        let rms = (mono.iter().map(|v| v * v).sum::<f32>() / BLOCK_N as f32).sqrt();
        let db = 20.0 * (rms / 32768.0).max(1e-6).log10();
        let mut bands = [0f32; NB];
        for (b, &k) in bands.iter_mut().zip(&coeff) {
            let (mut s1, mut s2) = (0f32, 0f32);
            for &x in &mono {
                let s0 = x + k * s1 - s2;
                s2 = s1;
                s1 = s0;
            }
            let amp = (s1 * s1 + s2 * s2 - k * s1 * s2).max(0.0).sqrt() * 2.0 / BLOCK_N as f32;
            let band_db = 20.0 * (amp / 32768.0).max(1e-6).log10();
            // -65 dBFS (room hum) .. -20 dBFS (loud voice close up) -> 0..1
            *b = ((band_db + 65.0) / 45.0).clamp(0.0, 1.0);
        }
        *out.lock().unwrap() = Levels { bands, db, wake: score };
        spent += began.elapsed();
        blocks += 1;
        if since.elapsed() >= Duration::from_secs(10) {
            let ms = |d: Duration| d.as_secs_f32() * 1000.0 / blocks as f32;
            info!("audio: {:.1} ms of work per 32 ms block (echo {:.1}, wake word {:.1}), longest wait {:.0} ms, echo delay {} samples", ms(spent), ms(parts[0]), ms(parts[1]), gap.as_secs_f32() * 1000.0, canceller.delay());
            gap = Duration::ZERO;
            (spent, blocks, since) = (Duration::ZERO, 0, Instant::now());
            parts = [Duration::ZERO; 2];
        }
    }
}

/// For tuning the echo canceller and the wake word on a Mac (`--features capture`, never in a release):
/// record what the microphone heard, what the speaker was given and what was left after cancellation,
/// and play sound sent over Wi-Fi.
#[cfg(feature = "capture")]
pub mod capture {
    use std::sync::Mutex;

    /// Sound to add to the microphone, as if someone had spoken.
    static SAID: Mutex<std::collections::VecDeque<i16>> = Mutex::new(std::collections::VecDeque::new());

    /// Mix `pcm` into what the microphone hears from now on.
    pub fn say(pcm: &[i16]) {
        SAID.lock().unwrap().extend(pcm);
    }

    pub fn mix(heard: &mut [i16]) {
        let mut said = SAID.lock().unwrap();
        for h in heard.iter_mut() {
            match said.pop_front() {
                Some(s) => *h = h.saturating_add(s),
                None => break,
            }
        }
    }

    /// Blocks still wanted, and the three signals side by side.
    static TAPE: Mutex<(usize, Vec<i16>)> = Mutex::new((0, Vec::new()));

    pub fn add(heard: &[i16], far: &[i16], clean: &[i16]) {
        let mut t = TAPE.lock().unwrap();
        if t.0 > 0 {
            t.0 -= 1;
            for i in 0..heard.len() {
                t.1.extend([heard[i], far[i], clean[i]]);
            }
        }
    }

    /// Record `secs` seconds and return them as 16-bit samples: heard, played, cleaned, heard, ...
    pub fn record(secs: u32) -> Vec<i16> {
        let blocks = (secs.min(60) * super::RATE) as usize / super::BLOCK_N;
        *TAPE.lock().unwrap() = (blocks, Vec::with_capacity(blocks * super::BLOCK_N * 3));
        loop {
            std::thread::sleep(std::time::Duration::from_millis(100));
            let mut t = TAPE.lock().unwrap();
            if t.0 == 0 {
                return std::mem::take(&mut t.1);
            }
        }
    }
}
