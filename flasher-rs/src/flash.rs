//! Writes a planned image to a face over its USB serial port, with espflash doing the talking.

use crate::image::{self, Plan};
use anyhow::{anyhow, Context, Result};
use espflash::connection::{Connection, ResetAfterOperation, ResetBeforeOperation};
use espflash::flasher::Flasher;
use espflash::image_format::Segment;
use espflash::target::{Chip, ProgressCallbacks};
use serialport::{FlowControl, SerialPortType, UsbPortInfo};
use std::borrow::Cow;

/// Espressif's USB vendor number; the ESP32-S3's built-in USB serial port reports it.
const ESPRESSIF: u16 = 0x303A;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Port {
    /// What to open: /dev/ttyACM0, COM5, /dev/cu.usbmodem101.
    pub name: String,
    pub label: String,
    /// Whether it looks like a face (an Espressif chip's own USB port).
    pub likely: bool,
}

/// The USB serial ports plugged in, likely faces first.
pub fn ports() -> Vec<Port> {
    let mut found: Vec<Port> = serialport::available_ports()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|p| {
            let SerialPortType::UsbPort(usb) = p.port_type else { return None };
            // macOS lists each port twice; the tty.* one blocks on open.
            if cfg!(target_os = "macos") && p.port_name.starts_with("/dev/tty.") {
                return None;
            }
            let likely = usb.vid == ESPRESSIF;
            let what = usb.product.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "USB serial port".into());
            Some(Port { label: format!("{} ({})", what.trim(), p.port_name), name: p.port_name, likely })
        })
        .collect();
    found.sort_by(|a, b| b.likely.cmp(&a.likely).then(a.name.cmp(&b.name)));
    found
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Step {
    Connecting,
    /// How much is written, 0 to 1.
    Writing(f32),
    Restarting,
}

struct Report<'a> {
    sizes: Vec<usize>,
    index: usize,
    done: usize,
    span: usize,
    tell: &'a mut dyn FnMut(Step),
}

impl Report<'_> {
    fn say(&mut self, part: f32) {
        let all: usize = self.sizes.iter().sum();
        let here = self.sizes.get(self.index).copied().unwrap_or(0) as f32;
        (self.tell)(Step::Writing(((self.done as f32 + here * part) / all.max(1) as f32).min(1.0)));
    }
}

impl ProgressCallbacks for Report<'_> {
    fn init(&mut self, _addr: u32, total: usize) {
        self.span = total;
        self.say(0.0);
    }
    fn update(&mut self, current: usize) {
        self.say((current as f32 / self.span.max(1) as f32).min(1.0));
    }
    fn verifying(&mut self) {}
    fn finish(&mut self, _skipped: bool) {
        self.done += self.sizes.get(self.index).copied().unwrap_or(0);
        self.index += 1;
        self.say(0.0);
    }
}

/// What the plan sends: its runs of the image, then blank blocks over the areas to erase.
pub fn segments<'a>(image: &'a [u8], plan: &Plan) -> Vec<Segment<'a>> {
    let written = plan.write.iter().map(|r| Segment { addr: r.start as u32, data: Cow::Borrowed(&image[r.clone()]) });
    let blank = plan.erase.iter().map(|r| Segment { addr: r.start as u32, data: Cow::Owned(vec![0xFF; r.len()]) });
    written.chain(blank).collect()
}

/// Write `image` to the face on `port` and restart it. Blocks for a minute or so.
pub fn flash(port: &str, image: &[u8], erase_settings: bool, tell: &mut dyn FnMut(Step)) -> Result<()> {
    let plan = image::plan(image, erase_settings)?;
    tell(Step::Connecting);

    let usb = serialport::available_ports()
        .unwrap_or_default()
        .into_iter()
        .find(|p| p.port_name == port)
        .and_then(|p| match p.port_type {
            SerialPortType::UsbPort(usb) => Some(usb),
            _ => None,
        })
        .unwrap_or(UsbPortInfo { vid: 0, pid: 0, serial_number: None, manufacturer: None, product: None });
    let serial = serialport::new(port, 115_200)
        .flow_control(FlowControl::None)
        .open_native()
        .map_err(|e| anyhow!("Could not open {port}: {e}. Close anything else using the port{}.", permission_hint()))?;
    let connection = Connection::new(serial, usb, ResetAfterOperation::HardReset, ResetBeforeOperation::DefaultReset, 115_200);
    let mut flasher = Flasher::connect(connection, true, true, true, None, None)
        .map_err(|e| anyhow!("Could not reach the face's bootloader: {e}. Unplug it, plug it back in and try again."))?;
    if flasher.chip() != Chip::Esp32s3 {
        anyhow::bail!("The device on {port} is an {}, not a LensFace (ESP32-S3).", flasher.chip());
    }

    let segments = segments(image, &plan);
    let mut report = Report { sizes: segments.iter().map(|s| s.data.len()).collect(), index: 0, done: 0, span: 0, tell };
    flasher.write_bins_to_flash(&segments, &mut report).map_err(|e| anyhow!("Writing failed: {e}. Leave the face plugged in and try again."))?;

    (report.tell)(Step::Restarting);
    flasher.connection().reset_after(true, Chip::Esp32s3).context("The firmware is written, but the face did not restart. Unplug it and plug it back in.")?;
    Ok(())
}

fn permission_hint() -> &'static str {
    if cfg!(target_os = "linux") {
        ", and make sure your user may use serial ports (see the README)"
    } else {
        ""
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments_cover_the_plan_at_their_flash_offsets() {
        let image = image::tests::image();
        let plan = image::plan(&image, true).unwrap();
        let segments = segments(&image, &plan);
        let at: Vec<(u32, usize)> = segments.iter().map(|s| (s.addr, s.data.len())).collect();
        assert_eq!(at, [(0, 0x6000), (0x8000, 0x1000), (0x20000, 0x4F37), (0x9000, 0x6000), (0x10000, 0x2000)]);
        assert_eq!(&segments[2].data[..], &image[0x20000..]);
        assert!(segments[3].data.iter().all(|&b| b == 0xFF));
    }
}
