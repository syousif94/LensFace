//! Sleep: what the left button's press puts the face into. The screen, codec, microphone, motion
//! sensor and touch controller are switched off (`main.rs`), the hotspot goes away and the radio
//! wakes only for every third beacon (`net.rs`), and here the chip is allowed to slow down and to
//! doze ("light sleep") whenever no task has work. It stays on the saved network and reachable; a
//! button, a timer or a reminder wakes it.
//!
//! Dozing stops the chip's USB port until the next restart, so ESP-IDF is set up not to doze while
//! a computer is on the other end of the cable (`CONFIG_USJ_NO_AUTO_LS_ON_CONNECTION`). Everything
//! else about sleep still applies then.

use esp_idf_svc::sys::*;
use log::warn;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Mutex;
use std::time::Instant;

/// Milliseconds spent dozing since the start.
static DOZED_MS: AtomicU32 = AtomicU32::new(0);

struct Stats {
    /// When this sleep began, and the dozing counter then.
    began: Option<(Instant, u32)>,
    /// How long the last finished sleep was, in seconds, and the share of it spent dozing.
    last: Option<(u64, u32)>,
}

static STATS: Mutex<Stats> = Mutex::new(Stats { began: None, last: None });

unsafe extern "C" fn dozed(slept_us: i64, _: *mut core::ffi::c_void) -> esp_err_t {
    DOZED_MS.fetch_add((slept_us / 1000) as u32, Ordering::Relaxed);
    ESP_OK
}

/// Start counting the time spent dozing. The board has no current sensor, so this share is the
/// measure of how well a sleep went.
pub fn init() {
    let cbs = esp_pm_sleep_cbs_register_config_t { exit_cb: Some(dozed), ..Default::default() };
    if let Err(e) = esp!(unsafe { esp_pm_light_sleep_register_cbs(&cbs as *const _ as *mut _) }) {
        warn!("can't count dozing time: {e}");
    }
    configure(false);
}

fn share(began: Instant, dozed_then: u32) -> (u64, u32) {
    let ms = began.elapsed().as_millis().max(1) as u64;
    let dozed = DOZED_MS.load(Ordering::Relaxed).wrapping_sub(dozed_then) as u64;
    (ms / 1000, (dozed * 100 / ms).min(100) as u32)
}

/// Asleep: run at 80 MHz at most and doze when idle. Awake: full speed all the time, as the
/// renderer needs.
pub fn doze(on: bool) {
    configure(on);
    let mut s = STATS.lock().unwrap();
    match s.began.take() {
        _ if on => s.began = Some((Instant::now(), DOZED_MS.load(Ordering::Relaxed))),
        Some((began, then)) => s.last = Some(share(began, then)),
        None => {}
    }
}

fn configure(on: bool) {
    let cfg = esp_pm_config_t {
        max_freq_mhz: if on { 80 } else { 240 },
        min_freq_mhz: if on { 40 } else { 240 },
        light_sleep_enable: on,
    };
    if let Err(e) = esp!(unsafe { esp_pm_configure(&cfg as *const _ as *const core::ffi::c_void) }) {
        warn!("can't switch power saving: {e}");
    }
}

/// For `/api/state`: whether the face is asleep, for how long, and the share of that time the chip
/// spent dozing (also for the last sleep, once awake).
pub fn report() -> Value {
    let s = STATS.lock().unwrap();
    let entry = |(secs, pct): (u64, u32)| json!({ "secs": secs, "dozing_pct": pct });
    json!({
        "asleep": s.began.is_some(),
        "now": s.began.map(|(began, then)| entry(share(began, then))),
        "last_sleep": s.last.map(entry),
    })
}
