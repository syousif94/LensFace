//! M5Stack StopWatch power-up: the PMIC (M5PM1, 0x6E) and the IO expander (M5IOE1, 0x4F) both sit
//! on the system I2C bus (SDA G47 / SCL G48). The AMOLED's power rail and reset line are expander
//! pins, so they must be driven before the panel can be initialised.
//!
//! Register maps come from m5stack/M5PM1 and m5stack/M5IOE1; the power-up order follows the
//! StopWatch factory firmware (m5stack/M5StopWatch-UserDemo, `hal_pmic.cpp` / `hal_ioe.cpp`).

use anyhow::{anyhow, Result};
use embedded_hal::i2c::I2c;
use esp_idf_svc::hal::delay::{FreeRtos, BLOCK};
use esp_idf_svc::hal::i2c::I2cDriver;
use log::{info, warn};

const PMIC: u8 = 0x6E;
const PM_I2C_CFG: u8 = 0x09; // [3:0] I2C sleep timeout (0 = never sleep)
const PM_WDT_CNT: u8 = 0x0A; // 0 = watchdog off
const PM_PWR_CFG: u8 = 0x06; // also switches the charger and the power rails
const PWR_LED: u8 = 1 << 4;
const PM_HOLD_CFG: u8 = 0x07; // bit5 = hold the 3.3 V LDO on
const PM_VBAT_L: u8 = 0x22; // battery voltage in mV, 16-bit little-endian
const PM_VIN_L: u8 = 0x24; // USB input voltage, same format
const PM_GPIO_MODE: u8 = 0x10; // 1 = output, bit per pin
const PM_GPIO_IN: u8 = 0x12;
const PM_GPIO_PUPD0: u8 = 0x14; // two bits per pin, 0 = none
const PM_GPIO_FUNC0: u8 = 0x16; // two bits per pin, 0 = plain GPIO
const CHG_STAT: u8 = 2; // PMG2, low while charging

const IOE_ADDRS: [u8; 2] = [0x4F, 0x6F];
const IOE_REV: u8 = 0x02;
const IOE_MODE_L: u8 = 0x03; // 1 = output, 16-bit little-endian across L/H
const IOE_OUT_L: u8 = 0x05;
const IOE_IN_L: u8 = 0x07;
const IOE_PU_L: u8 = 0x09;
const IOE_PD_L: u8 = 0x0B;
const IOE_DRV_L: u8 = 0x13; // 1 = open-drain
const IOE_I2C_CFG: u8 = 0x23;

// Expander pin bits (PYGn is bit n-1)
const P_MUX_CTR: u16 = 1 << 0; // PYG1 USB/UART mux
const P_AU_EN: u16 = 1 << 2; // PYG3 codec + mic power
const P_TP_RST: u16 = 1 << 3; // PYG4 touch reset
const P_OLED_RST: u16 = 1 << 4; // PYG5 AMOLED reset
const P_L3B_EN: u16 = 1 << 7; // PYG8 AMOLED power rail
const P_MOTOR: u16 = 1 << 8; // PYG9 vibration motor
const P_SPK_EN: u16 = 1 << 9; // PYG10 speaker amplifier

pub struct Board {
    ioe: u8,
}

fn wr(i2c: &mut I2cDriver, addr: u8, reg: u8, val: u8) -> Result<()> {
    i2c.write(addr, &[reg, val], BLOCK).map_err(|e| anyhow!("i2c write {addr:#x}/{reg:#x}: {e}"))
}

fn rd(i2c: &mut I2cDriver, addr: u8, reg: u8) -> Result<u8> {
    let mut b = [0u8; 1];
    i2c.write_read(addr, &[reg], &mut b, BLOCK).map_err(|e| anyhow!("i2c read {addr:#x}/{reg:#x}: {e}"))?;
    Ok(b[0])
}

fn rd16(i2c: &mut I2cDriver, addr: u8, reg: u8) -> Result<u16> {
    Ok(rd(i2c, addr, reg)? as u16 | (rd(i2c, addr, reg + 1)? as u16) << 8)
}

fn wr16(i2c: &mut I2cDriver, addr: u8, reg: u8, v: u16) -> Result<()> {
    i2c.write(addr, &[reg, v as u8, (v >> 8) as u8], BLOCK)
        .map_err(|e| anyhow!("i2c write16 {addr:#x}/{reg:#x}: {e}"))
}

/// Both helper chips sleep on an idle bus; the first transfer wakes them and may be NACKed.
fn wake_and_read(i2c: &mut I2cDriver, addr: u8, reg: u8) -> Option<u8> {
    for attempt in 0..4 {
        if let Ok(v) = rd(i2c, addr, reg) {
            return Some(v);
        }
        FreeRtos::delay_ms(if attempt == 2 { 800 } else { 10 });
    }
    None
}

/// Smoothed battery level read from the PMIC.
pub struct Battery<B> {
    bus: B,
    mv: Option<f32>,
}

impl<B: I2c> Battery<B> {
    pub fn new(bus: B) -> Self {
        Self { bus, mv: None }
    }

    /// Charge in percent, using the factory firmware's linear 3.3-4.2 V scale and 1/8 smoothing.
    pub fn percent(&mut self) -> Option<u8> {
        let mut b = [0u8; 2];
        if self.bus.write_read(PMIC, &[PM_VBAT_L], &mut b).is_ok() {
            let new = u16::from_le_bytes(b) as f32;
            self.mv = Some(self.mv.map_or(new, |old| old + (new - old) / 8.0));
        }
        self.mv.map(|mv| ((mv - 3300.0) / 9.0).clamp(0.0, 100.0) as u8)
    }

    /// Where the power comes from, and the smoothed battery voltage. The board has no current sensor,
    /// so the actual draw can't be read.
    pub fn describe(&mut self) -> String {
        let (mut vin, mut pins) = ([0u8; 2], [0u8; 1]);
        let read = self.bus.write_read(PMIC, &[PM_VIN_L], &mut vin).is_ok() && self.bus.write_read(PMIC, &[PM_GPIO_IN], &mut pins).is_ok();
        let source = match read {
            false => "Unknown",
            true if u16::from_le_bytes(vin) < 4000 => "On battery",
            true if pins[0] & (1 << CHG_STAT) == 0 => "Charging",
            true => "USB power",
        };
        match self.mv {
            Some(mv) => format!("{source}, {:.2} V", mv / 1000.0),
            None => source.to_string(),
        }
    }
}

impl Board {
    pub fn power_up(i2c: &mut I2cDriver) -> Result<Board> {
        // --- PMIC: never sleep on I2C, watchdog off, hold the 3.3 V LDO on battery.
        if wake_and_read(i2c, PMIC, 0x00).is_some() {
            let cfg = rd(i2c, PMIC, PM_I2C_CFG).unwrap_or(0);
            let _ = wr(i2c, PMIC, PM_I2C_CFG, cfg & !0x0F);
            let _ = wr(i2c, PMIC, PM_WDT_CNT, 0);
            let hold = rd(i2c, PMIC, PM_HOLD_CFG).unwrap_or(0);
            let _ = wr(i2c, PMIC, PM_HOLD_CFG, hold | (1 << 5));
            if let Ok(v) = rd(i2c, PMIC, PM_PWR_CFG) {
                let _ = wr(i2c, PMIC, PM_PWR_CFG, v & !PWR_LED);
            }
            for (reg, mask) in [(PM_GPIO_FUNC0, 3 << (2 * CHG_STAT)), (PM_GPIO_MODE, 1 << CHG_STAT), (PM_GPIO_PUPD0, 3 << (2 * CHG_STAT))] {
                if let Ok(v) = rd(i2c, PMIC, reg) {
                    let _ = wr(i2c, PMIC, reg, v & !mask);
                }
            }
            info!("PMIC ok");
        } else {
            warn!("PMIC not responding at {PMIC:#x}; continuing (USB power keeps the board on)");
        }

        // --- IO expander
        let ioe = IOE_ADDRS
            .into_iter()
            .find(|&a| wake_and_read(i2c, a, IOE_REV).is_some())
            .ok_or_else(|| anyhow!("IO expander not found at 0x4F/0x6F"))?;
        info!("IO expander at {ioe:#x}");
        let cfg = rd(i2c, ioe, IOE_I2C_CFG).unwrap_or(0);
        wr(i2c, ioe, IOE_I2C_CFG, cfg & !0x0F)?;

        let outputs = P_MUX_CTR | P_AU_EN | P_TP_RST | P_OLED_RST | P_L3B_EN | P_MOTOR | P_SPK_EN;
        let mode = rd16(i2c, ioe, IOE_MODE_L)?;
        // pinMode(OUTPUT) in M5IOE1: push-pull, no pulls (the expander keeps state across ESP resets)
        for reg in [IOE_PU_L, IOE_PD_L, IOE_DRV_L] {
            let v = rd16(i2c, ioe, reg)?;
            wr16(i2c, ioe, reg, v & !outputs)?;
        }
        wr16(i2c, ioe, IOE_MODE_L, mode | outputs)?;

        let mut out = rd16(i2c, ioe, IOE_OUT_L)?;
        out |= P_L3B_EN | P_TP_RST | P_AU_EN;
        out &= !(P_MUX_CTR | P_SPK_EN | P_MOTOR);
        out &= !P_OLED_RST; // hold the panel in reset while its rail comes up
        wr16(i2c, ioe, IOE_OUT_L, out)?;

        // The factory firmware re-checks the panel rail until it reads back high.
        for retry in 0..20 {
            FreeRtos::delay_ms(80);
            if rd16(i2c, ioe, IOE_IN_L).map(|v| v & P_L3B_EN != 0).unwrap_or(false) {
                break;
            }
            warn!("AMOLED rail not up yet (retry {retry})");
            wr16(i2c, ioe, IOE_OUT_L, out)?;
        }

        // Release the panel reset.
        FreeRtos::delay_ms(10);
        wr16(i2c, ioe, IOE_OUT_L, out | P_OLED_RST)?;
        FreeRtos::delay_ms(120);
        Ok(Board { ioe })
    }

    /// Switch the green power LED.
    pub fn set_led(&self, bus: &mut impl I2c, on: bool) -> Result<()> {
        let mut b = [0u8];
        bus.write_read(PMIC, &[PM_PWR_CFG], &mut b).map_err(|e| anyhow!("power LED: {e:?}"))?;
        let v = if on { b[0] | PWR_LED } else { b[0] & !PWR_LED };
        bus.write(PMIC, &[PM_PWR_CFG, v]).map_err(|e| anyhow!("power LED: {e:?}"))
    }

    /// Switch the speaker amplifier.
    pub fn set_amp(&self, bus: &mut impl I2c, on: bool) -> Result<()> {
        self.set_out(bus, P_SPK_EN, on).map_err(|e| anyhow!("amplifier: {e}"))
    }

    /// Pulse the touch controller's reset line, which also wakes it from sleep.
    pub fn reset_touch(&self, bus: &mut impl I2c) -> Result<()> {
        self.set_out(bus, P_TP_RST, false).map_err(|e| anyhow!("touch reset: {e}"))?;
        FreeRtos::delay_ms(10);
        self.set_out(bus, P_TP_RST, true).map_err(|e| anyhow!("touch reset: {e}"))?;
        FreeRtos::delay_ms(50);
        Ok(())
    }

    /// Switch the vibration motor.
    pub fn set_motor(&self, bus: &mut impl I2c, on: bool) -> Result<()> {
        self.set_out(bus, P_MOTOR, on).map_err(|e| anyhow!("motor: {e}"))
    }

    fn set_out(&self, bus: &mut impl I2c, pin: u16, on: bool) -> Result<()> {
        let mut b = [0u8; 2];
        for (i, v) in b.iter_mut().enumerate() {
            let r = bus.write_read(self.ioe, &[IOE_OUT_L + i as u8], core::slice::from_mut(v));
            r.map_err(|e| anyhow!("{e:?}"))?;
        }
        let out = u16::from_le_bytes(b);
        let [lo, hi] = if on { out | pin } else { out & !pin }.to_le_bytes();
        bus.write(self.ioe, &[IOE_OUT_L, lo, hi]).map_err(|e| anyhow!("{e:?}"))
    }
}
