//! The log goes to the serial port as always, and its last lines are kept for LensFlash to show.

use esp_idf_svc::log::{EspIdfLogFilter, EspLogger};
use log::{Log, Metadata, Record};
use std::collections::VecDeque;
use std::sync::Mutex;

const KEPT: usize = 24 * 1024;

static SERIAL: EspLogger = EspLogger::new(EspIdfLogFilter::new());
static LINES: Mutex<VecDeque<u8>> = Mutex::new(VecDeque::new());
static TEE: Tee = Tee;

struct Tee;

impl Log for Tee {
    fn enabled(&self, m: &Metadata) -> bool {
        Log::enabled(&SERIAL, m)
    }

    fn log(&self, r: &Record) {
        if !self.enabled(r.metadata()) {
            return;
        }
        Log::log(&SERIAL, r);
        let ms = unsafe { esp_idf_svc::sys::esp_log_timestamp() };
        let line = format!("{} ({ms}) {}: {}\n", &r.level().as_str()[..1], r.target().trim_start_matches("lensface_fw::"), r.args());
        // a thread that failed while logging must not take the log with it
        let mut kept = LINES.lock().unwrap_or_else(|e| e.into_inner());
        if kept.capacity() == 0 {
            kept.reserve(KEPT + 512);
        }
        kept.extend(line.bytes());
        let over = kept.len().saturating_sub(KEPT);
        kept.drain(..over);
    }

    fn flush(&self) {}
}

pub fn start() {
    let _ = log::set_logger(&TEE);
    SERIAL.filter().initialize();
}

/// The last lines, oldest first, starting at a whole line.
pub fn recent() -> Vec<u8> {
    let kept = LINES.lock().unwrap_or_else(|e| e.into_inner());
    let all: Vec<u8> = kept.iter().copied().collect();
    let start = if all.len() >= KEPT { all.iter().position(|&b| b == b'\n').map_or(0, |i| i + 1) } else { 0 };
    all[start..].to_vec()
}
