//! BMI270 → the face's pitch / yaw / roll, by way of [`Gaze`]'s guess at where the viewer is.

use crate::input::Bus;
use anyhow::{anyhow, Result};
use bmi2::config::BMI270_CONFIG_FILE;
use bmi2::interface::I2cInterface;
use bmi2::types::*;
use bmi2::{Bmi2, I2cAddr};
use esp_idf_svc::hal::delay::Delay;
use face_core::gaze::Gaze;
use face_core::Imu;

const ACC_LSB_PER_G: f32 = 8192.0; // ±4 g
const GYR_LSB_PER_DPS: f32 = 16.4; // ±2000 °/s

type Dev = Bmi2<I2cInterface<Bus>, Delay, 256>;

pub struct ImuReader {
    dev: Dev,
    pub gaze: Gaze,
    last: Imu,
    /// Acceleration in g and turning in degrees a second, as last read, for scripts.
    pub raw: ([f32; 3], [f32; 3]),
}

/// Sensor axes to screen right / up / out, as mounted on the StopWatch (from the factory firmware's
/// `hal_imu.cpp` and its watch-face auto-rotation).
fn to_screen(v: AxisData, scale: f32) -> [f32; 3] {
    [v.y as f32 / scale, -(v.x as f32) / scale, v.z as f32 / scale]
}

impl ImuReader {
    pub fn new(i2c: Bus) -> Result<Self> {
        // Busy-wait short delays: the post-reset wait must really be >= 2 ms, not a rounded tick.
        let mut dev: Dev = Bmi2::new_i2c(i2c, Delay::new(20_000), I2cAddr::Default, Burst::new(256));
        let id = dev.get_chip_id().map_err(|e| anyhow!("BMI270 chip id: {e:?}"))?;
        log::info!("IMU chip id {id:#x}");
        dev.init(&BMI270_CONFIG_FILE).map_err(|e| anyhow!("BMI270 init: {e:?}"))?;
        dev.set_pwr_conf(PwrConf { power_save: false, fifo_self_wake_up: false, fup_en: false })
            .map_err(|e| anyhow!("{e:?}"))?;
        dev.set_acc_conf(AccConf { odr: Odr::Odr100, bwp: AccBwp::NormAvg4, filter_perf: PerfMode::Perf })
            .map_err(|e| anyhow!("{e:?}"))?;
        dev.set_acc_range(AccRange::Range4g).map_err(|e| anyhow!("{e:?}"))?;
        dev.set_gyr_conf(GyrConf { odr: Odr::Odr100, bwp: GyrBwp::Norm, noise_perf: PerfMode::Perf, filter_perf: PerfMode::Perf })
            .map_err(|e| anyhow!("{e:?}"))?;
        dev.set_gyr_range(GyrRange { range: GyrRangeVal::Range2000, ois_range: OisRange::Range2000 })
            .map_err(|e| anyhow!("{e:?}"))?;
        dev.set_pwr_ctrl(PwrCtrl { aux_en: false, gyr_en: true, acc_en: true, temp_en: false })
            .map_err(|e| anyhow!("{e:?}"))?;
        Ok(Self { dev, gaze: Gaze::new(), last: Imu::default(), raw: ([0.0, 0.0, 1.0], [0.0; 3]) })
    }

    /// Suspend the sensor (a few microamps) or bring it back.
    pub fn sleep(&mut self, on: bool) -> Result<()> {
        let conf = |dev: &mut Dev| dev.set_pwr_conf(PwrConf { power_save: on, fifo_self_wake_up: false, fup_en: false }).map_err(|e| anyhow!("BMI270 power: {e:?}"));
        let ctrl = |dev: &mut Dev| dev.set_pwr_ctrl(PwrCtrl { aux_en: false, gyr_en: !on, acc_en: !on, temp_en: false }).map_err(|e| anyhow!("BMI270 power: {e:?}"));
        if on {
            ctrl(&mut self.dev)?;
            conf(&mut self.dev)
        } else {
            conf(&mut self.dev)?;
            // the sensor needs 450 us after leaving power-save before other writes
            esp_idf_svc::hal::delay::FreeRtos::delay_ms(2);
            ctrl(&mut self.dev)
        }
    }

    /// `level`: the face is drawn counter-rotated to stay upright.
    pub fn read(&mut self, dt: f32, level: bool) -> Imu {
        if let Ok(d) = self.dev.get_data() {
            self.raw = (to_screen(d.acc, ACC_LSB_PER_G), to_screen(d.gyr, GYR_LSB_PER_DPS));
            self.last = self.gaze.update(dt, self.raw.0, self.raw.1, level);
        }
        self.last
    }
}
