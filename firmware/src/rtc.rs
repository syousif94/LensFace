//! RX8130CE clock chip at 0x32 on the system I2C bus. It holds UTC, as with the factory firmware.

use anyhow::{anyhow, Result};
use embedded_hal::i2c::I2c;
use esp_idf_svc::sys::{settimeofday, timeval};
use face_core::clock::{from_registers, to_registers};
use std::time::{SystemTime, UNIX_EPOCH};

const ADDR: u8 = 0x32;
const SECONDS: u8 = 0x10;
const EXTENSION: u8 = 0x1C;
const FLAGS: u8 = 0x1D;
const CONTROL0: u8 = 0x1E;
const CONTROL1: u8 = 0x1F;
/// In `FLAGS`: power was lost, so the time is meaningless.
const VLF: u8 = 1 << 1;
/// In `CONTROL0`: hold the clock while it is being set.
const STOP: u8 = 1 << 6;

fn wr(bus: &mut impl I2c, bytes: &[u8]) -> Result<()> {
    bus.write(ADDR, bytes).map_err(|e| anyhow!("clock chip: {e:?}"))
}

fn rd<const N: usize>(bus: &mut impl I2c, reg: u8) -> Result<[u8; N]> {
    let mut b = [0; N];
    bus.write_read(ADDR, &[reg], &mut b).map_err(|e| anyhow!("clock chip: {e:?}"))?;
    Ok(b)
}

/// Unix time, once the clock chip or the network has set it.
pub fn now() -> Option<i64> {
    let t = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs() as i64;
    (t > 1_700_000_000).then_some(t)
}

/// Set the system time from the chip. False if the chip has lost its time.
pub fn load(bus: &mut impl I2c) -> Result<bool> {
    let [flags] = rd(bus, FLAGS)?;
    let Some(t) = from_registers(&rd(bus, SECONDS)?).filter(|_| flags & VLF == 0) else {
        return Ok(false);
    };
    let tv = timeval { tv_sec: t as _, tv_usec: 0 };
    unsafe { settimeofday(&tv, core::ptr::null()) };
    Ok(now().is_some())
}

/// Store the system time in the chip.
pub fn save(bus: &mut impl I2c) -> Result<()> {
    let Some(t) = now() else { return Ok(()) };
    // M5Unified's setup for this board: backup supply on and its capacitor charged, timer and interrupts off
    let [c1] = rd(bus, CONTROL1)?;
    wr(bus, &[CONTROL1, c1 | 0x30])?;
    wr(bus, &[0x30, 0])?;
    let [ext] = rd(bus, EXTENSION)?;
    wr(bus, &[EXTENSION, ext & !0x10])?;

    wr(bus, &[CONTROL0, STOP])?;
    let mut b = [SECONDS; 8];
    b[1..].copy_from_slice(&to_registers(t));
    wr(bus, &b)?;
    // flags are cleared by writing 0
    wr(bus, &[FLAGS, 0xAF & !VLF])?;
    wr(bus, &[CONTROL0, 0])
}
