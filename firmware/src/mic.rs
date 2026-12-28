//! Audio codec: ES8311 (I2C 0x18) on I2S0 (MCLK G18, BCLK G17, WS G15, DIN G16, DOUT G21), microphone
//! and speaker at once. Register sequence follows Espressif's esp_codec_dev ES8311 driver (slave mode,
//! MCLK = 256 x fs, 16-bit I2S) as used by the StopWatch factory firmware. A thread turns 32 ms blocks
//! into an RMS level and 8 band levels for the listening waveform.

use crate::voice::Voice;
use anyhow::{anyhow, Result};
use embedded_hal::i2c::I2c;
use esp_idf_svc::hal::delay::BLOCK;
use esp_idf_svc::hal::gpio::{InputPin, OutputPin};
use esp_idf_svc::hal::i2c::I2cDriver;
use esp_idf_svc::hal::i2s::config::{Config, DataBitWidth, SlotMode, StdClkConfig, StdConfig, StdGpioConfig, StdSlotConfig};
use esp_idf_svc::hal::i2s::{I2s, I2sBiDir, I2sDriver, I2sDriverRef, I2sRx, I2sTx};
use face_core::NB;
use log::{info, warn};
use std::sync::{Arc, Mutex};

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
}

/// The receive half of the I2S driver.
struct Rx(I2sDriverRef<'static, I2sRx>);
/// The transmit half, for the speaker thread.
pub struct Tx(I2sDriverRef<'static, I2sTx>);

// SAFETY: the driver is leaked, and each half only touches its own channel handle.
unsafe impl Send for Rx {}
unsafe impl Send for Tx {}

impl Tx {
    /// Play mono samples, blocking while the DMA buffers are full.
    pub fn play(&mut self, pcm: &[i16]) {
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

/// Start I2S, configure the codec and spawn the analysis thread.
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
) -> Result<(Arc<Mutex<Levels>>, Tx)> {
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
    crate::spawn_psram("mic", 6 * 1024, move || analyse(rx, out, voice))?;
    Ok((levels, tx))
}

fn analyse(mut rx: Rx, out: Arc<Mutex<Levels>>, voice: Voice) {
    let coeff: [f32; NB] = FREQS.map(|f| 2.0 * (2.0 * core::f32::consts::PI * f / RATE as f32).cos());
    let mut raw = vec![0u8; BLOCK_N * 4]; // stereo 16-bit frames
    let mut mono = vec![0f32; BLOCK_N];
    loop {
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
        // the ADC lands in one slot; take whichever channel carries the signal
        let s = |i: usize, ch: usize| i16::from_le_bytes([raw[i * 4 + ch * 2], raw[i * 4 + ch * 2 + 1]]) as f32;
        let energy = |ch: usize| (0..BLOCK_N).map(|i| s(i, ch) * s(i, ch)).sum::<f32>();
        let ch = if energy(0) >= energy(1) { 0 } else { 1 };
        let mean = (0..BLOCK_N).map(|i| s(i, ch)).sum::<f32>() / BLOCK_N as f32;
        for (i, m) in mono.iter_mut().enumerate() {
            *m = s(i, ch) - mean;
        }
        voice.push(mono.iter().map(|&v| v as i16));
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
        *out.lock().unwrap() = Levels { bands, db };
    }
}
