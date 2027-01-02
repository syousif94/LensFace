//! A running script: its thread, and what it and the render thread pass each other.
//!
//! The script has a thread of its own with a large stack in PSRAM (`lens-script` recurses deeply),
//! and the render thread has the screen, the buttons and the I2C bus. So the script hands over whole
//! frames and reads a copy of the inputs, and what it wants from the bus is done for it between frames.
//! Holding the left button always ends a script, whatever it is doing.

use crate::library;
use crate::mic::RATE;
use crate::openrouter::{self, Session};
use crate::speaker::Speaker;
use crate::state::Shared;
use anyhow::{bail, Result};
use face_core::audio::Resampler;
use face_core::canvas::Draw;
use lens_script::{Button, Host, Touch};
use log::{info, warn};
use serde_json::json;
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Checking is short; running needs room for a script that calls itself.
const CHECK_STACK: usize = 96 * 1024;
const RUN_STACK: usize = 192 * 1024;
const LOG_LINES: usize = 40;
/// A frame not shown within this (the screen is showing a timer that rings, say) is dropped.
const FRAME_WAIT: Duration = Duration::from_millis(500);
const MAX_REPLY: usize = 256 * 1024;

/// Something for the I2C bus, which only the render thread may use.
pub struct BusJob {
    id: u32,
    pub addr: u8,
    pub write: Vec<u8>,
    pub read: usize,
}

#[derive(Default)]
struct State {
    running: Option<String>,
    /// Asked for, and started once no chat is on.
    wanted: Option<String>,
    stop: bool,
    error: Option<String>,
    log: VecDeque<String>,
    frame: Option<Vec<Draw>>,
    shown: u32,
    touch: Touch,
    /// Where the finger that is down came down, and where it was last seen.
    press: Option<((f32, f32), (f32, f32))>,
    /// Fingers that have lifted: where each came down and where it left.
    lifts: VecDeque<((f32, f32), (f32, f32))>,
    taps: VecDeque<(f32, f32)>,
    swipes: VecDeque<&'static str>,
    held: (bool, bool),
    clicks: (u32, u32),
    tilt: [f32; 3],
    motion: ([f32; 3], [f32; 3]),
    battery: Option<u8>,
    mic: f32,
    buzz_until: Option<Instant>,
    led: Option<bool>,
    brightness: Option<f32>,
    bus: Vec<BusJob>,
    bus_done: Vec<(u32, Result<Vec<u8>, String>)>,
    next_job: u32,
    /// Frames shown and the time the script took over them, since last asked (for the log).
    paced: (u32, Duration),
    /// When the script went on after its last frame.
    went_on: Option<Instant>,
}

/// What the script reads of the board, as the render thread saw it this frame.
pub struct Inputs {
    pub touch: (bool, f32, f32),
    pub tap: Option<(f32, f32)>,
    pub swipe: Option<&'static str>,
    pub held: (bool, bool),
    pub click: Option<Button>,
    pub tilt: [f32; 3],
    pub motion: ([f32; 3], [f32; 3]),
    pub battery: Option<u8>,
    pub mic: f32,
}

/// What the script wants of the board this frame.
pub struct Outputs {
    pub buzz: bool,
    pub led: Option<bool>,
    pub brightness: Option<f32>,
}

#[derive(Default)]
pub struct Runtime(Mutex<State>, Condvar, std::sync::atomic::AtomicBool);

impl Runtime {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap()
    }

    pub fn active(&self) -> bool {
        self.lock().running.is_some()
    }

    /// Start `name` as soon as the face is free: no chat, nothing ringing. A script that is running
    /// is ended first.
    pub fn want(&self, name: &str) {
        let mut s = self.lock();
        s.wanted = Some(name.to_string());
        s.stop = s.running.is_some();
        self.2.store(s.stop, std::sync::atomic::Ordering::Release);
        self.1.notify_all();
    }

    pub fn wanted(&self) -> bool {
        self.lock().wanted.is_some()
    }

    /// The script to start now, once the one before it has ended.
    pub fn take_wanted(&self) -> Option<String> {
        let mut s = self.lock();
        if s.running.is_some() {
            return None;
        }
        s.wanted.take()
    }

    pub fn stop(&self) {
        let mut s = self.lock();
        s.wanted = None;
        s.stop = s.running.is_some();
        self.2.store(s.stop, std::sync::atomic::Ordering::Release);
        self.1.notify_all();
    }

    /// Why the last script ended, if it failed; told once.
    pub fn take_error(&self) -> Option<String> {
        self.lock().error.take()
    }

    /// For the app: what is running, the last failure and what the script printed.
    pub fn report(&self) -> serde_json::Value {
        let s = self.lock();
        json!({ "running": s.running, "error": s.error, "log": s.log })
    }

    fn note(&self, line: &str) {
        let mut s = self.lock();
        if s.log.len() >= LOG_LINES {
            s.log.pop_front();
        }
        s.log.push_back(line.chars().take(200).collect());
    }

    // --- the render thread's side

    pub fn feed(&self, i: Inputs) {
        let mut s = self.lock();
        s.touch = Touch { down: i.touch.0, x: i.touch.1, y: i.touch.2 };
        // followed here, at the screen's pace, so a short press isn't lost on a slow script
        let at = (i.touch.1, i.touch.2);
        match (i.touch.0, s.press) {
            (true, None) => s.press = Some((at, at)),
            (true, Some((began, _))) => s.press = Some((began, at)),
            (false, Some(lift)) => {
                s.press = None;
                if s.lifts.len() < 8 {
                    s.lifts.push_back(lift);
                }
            }
            (false, None) => {}
        }
        // a script that never asks must not collect them without end
        if let Some(t) = i.tap.filter(|_| s.taps.len() < 8) {
            s.taps.push_back(t);
        }
        if let Some(d) = i.swipe.filter(|_| s.swipes.len() < 8) {
            s.swipes.push_back(d);
        }
        s.held = i.held;
        match i.click {
            Some(Button::A) => s.clicks.0 = (s.clicks.0 + 1).min(8),
            Some(Button::B) => s.clicks.1 = (s.clicks.1 + 1).min(8),
            None => {}
        }
        if i.click.is_some() {
            // a click is felt, whatever the script does with it
            let until = Instant::now() + Duration::from_millis(lens_script::PRESS_BUZZ as u64);
            s.buzz_until = Some(s.buzz_until.map_or(until, |t| t.max(until)));
        }
        (s.tilt, s.motion, s.battery, s.mic) = (i.tilt, i.motion, i.battery, i.mic);
    }

    /// The frame to show, if the script made a new one.
    pub fn take_frame(&self) -> Option<Vec<Draw>> {
        self.lock().frame.take()
    }

    /// Wait until the script has a frame ready, or has ended, for at most `wait`.
    pub fn wait_frame(&self, wait: Duration) {
        let s = self.lock();
        let _ = self.1.wait_timeout_while(s, wait, |s| s.frame.is_none() && s.running.is_some() && !s.stop);
    }

    /// The frame was taken to be drawn; the script goes on.
    pub fn shown(&self) {
        let mut s = self.lock();
        s.shown = s.shown.wrapping_add(1);
        self.1.notify_all();
    }

    pub fn outputs(&self) -> Outputs {
        let s = self.lock();
        Outputs { buzz: s.buzz_until.is_some_and(|t| Instant::now() < t), led: s.led, brightness: s.brightness }
    }

    /// Frames since the last call, and how long the script took to make each, in milliseconds.
    pub fn pace(&self) -> (u32, f32) {
        let (n, took) = std::mem::take(&mut self.lock().paced);
        (n, if n == 0 { 0.0 } else { took.as_secs_f32() * 1000.0 / n as f32 })
    }

    pub fn take_bus(&self) -> Vec<BusJob> {
        std::mem::take(&mut self.lock().bus)
    }

    pub fn bus_done(&self, job: &BusJob, result: Result<Vec<u8>, String>) {
        self.lock().bus_done.push((job.id, result));
        self.1.notify_all();
    }
}

/// The board as the script's thread reaches it.
struct Board {
    shared: Arc<Shared>,
    speaker: Speaker,
    name: String,
}

impl Board {
    fn rt(&self) -> &Runtime {
        &self.shared.script
    }

    fn key_and_models(&self) -> Result<(String, crate::store::Models), String> {
        let s = self.shared.settings.lock().unwrap();
        if s.or_key.is_empty() {
            return Err("There is no OpenRouter key".into());
        }
        Ok((s.or_key.clone(), s.models.clone()))
    }

    fn bus(&self, addr: u8, write: Vec<u8>, read: usize) -> Result<Vec<u8>, String> {
        let rt = self.rt();
        let mut s = rt.lock();
        let id = s.next_job;
        s.next_job = id.wrapping_add(1);
        s.bus.push(BusJob { id, addr, write, read });
        let until = Instant::now() + Duration::from_secs(1);
        loop {
            if let Some(i) = s.bus_done.iter().position(|d| d.0 == id) {
                return s.bus_done.swap_remove(i).1;
            }
            let left = until.saturating_duration_since(Instant::now());
            if s.stop || left.is_zero() {
                return Err("the I2C bus didn't answer".into());
            }
            s = rt.1.wait_timeout(s, left).unwrap().0;
        }
    }
}

fn or<'a>(chosen: &'a str, default: &'a str) -> &'a str {
    if chosen.is_empty() { default } else { chosen }
}

impl Host for Board {
    fn stopped(&self) -> bool {
        // asked after every few steps of the script, so without the lock
        self.rt().2.load(std::sync::atomic::Ordering::Acquire)
    }

    fn short_of_memory(&self) -> bool {
        // the face itself needs this much left for a chat
        unsafe { esp_idf_svc::sys::heap_caps_get_free_size(esp_idf_svc::sys::MALLOC_CAP_SPIRAM) < 768 * 1024 }
    }

    fn breathe(&self) {
        // a script that never waits for a frame would keep the idle task from running
        std::thread::sleep(Duration::from_millis(1));
    }

    fn present(&self, list: Vec<Draw>) {
        let rt = self.rt();
        let mut s = rt.lock();
        if let Some(t) = s.went_on.take() {
            s.paced = (s.paced.0 + 1, s.paced.1 + t.elapsed());
        }
        s.frame = Some(list);
        rt.1.notify_all();
        let (at, until) = (s.shown, Instant::now() + FRAME_WAIT);
        while s.shown == at && !s.stop {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            s = rt.1.wait_timeout(s, left).unwrap().0;
        }
        s.went_on = Some(Instant::now());
    }

    fn touch(&self) -> Touch {
        self.rt().lock().touch
    }

    fn tap(&self) -> Option<(f32, f32)> {
        self.rt().lock().taps.pop_front()
    }

    fn swipe(&self) -> Option<&'static str> {
        self.rt().lock().swipes.pop_front()
    }

    fn press(&self) -> Option<(f32, f32)> {
        self.rt().lock().press.map(|p| p.0)
    }

    fn lift(&self) -> Option<((f32, f32), (f32, f32))> {
        self.rt().lock().lifts.pop_front()
    }

    fn button(&self, b: Button) -> bool {
        let held = self.rt().lock().held;
        if b == Button::A { held.0 } else { held.1 }
    }

    fn pressed(&self, b: Button) -> bool {
        let mut s = self.rt().lock();
        let n = if b == Button::A { &mut s.clicks.0 } else { &mut s.clicks.1 };
        let was = *n > 0;
        *n = n.saturating_sub(1);
        was
    }

    fn motion(&self) -> ([f32; 3], [f32; 3]) {
        self.rt().lock().motion
    }

    fn tilt(&self) -> [f32; 3] {
        self.rt().lock().tilt
    }

    fn battery(&self) -> Option<u8> {
        self.rt().lock().battery
    }

    fn mic(&self) -> f32 {
        self.rt().lock().mic
    }

    fn buzz(&self, ms: u32) {
        self.rt().lock().buzz_until = Some(Instant::now() + Duration::from_millis(ms as u64));
    }

    fn led(&self, on: bool) {
        self.rt().lock().led = Some(on);
    }

    fn brightness(&self, level: f32) {
        self.rt().lock().brightness = Some(level);
    }

    fn tone(&self, hz: f32, ms: u32) {
        let n = (RATE as u64 * ms as u64 / 1000) as usize;
        let fade = (RATE as usize / 200).min(n / 2).max(1) as f32;
        let wave = (0..n).map(|i| {
            // faded in and out, or it would click
            let edge = (i.min(n - 1 - i) as f32 / fade).min(1.0);
            ((i as f32 * hz * std::f32::consts::TAU / RATE as f32).sin() * edge * 9000.0) as i16
        });
        self.speaker.begin();
        self.speaker.push(&wave.collect::<Vec<i16>>());
        self.speaker.finish();
    }

    fn say(&self, text: &str) -> Result<(), String> {
        let (key, m) = self.key_and_models()?;
        let voice = if m.tts.is_empty() { openrouter::DEFAULT_VOICE } else { m.voice.as_str() };
        let (mut resampler, mut out) = (None, Vec::new());
        let spoken = Session::new(&key).speak(or(&m.tts, openrouter::DEFAULT_TTS), voice, text, |rate, pcm| {
            if self.stopped() {
                return false;
            }
            let r = resampler.get_or_insert_with(|| {
                self.speaker.begin();
                Resampler::new(rate, RATE)
            });
            out.clear();
            for b in pcm.chunks_exact(2) {
                r.push(i16::from_le_bytes([b[0], b[1]]), |s| out.push(s));
            }
            self.speaker.push(&out)
        });
        self.speaker.finish();
        if self.stopped() {
            self.speaker.stop();
        } else {
            self.speaker.wait();
        }
        spoken.map_err(|e| e.to_string())
    }

    fn listen(&self, secs: u32) -> Result<String, String> {
        let (key, m) = self.key_and_models()?;
        let pcm = crate::mic::teach::record(secs).ok_or("The microphone is busy or off")?;
        let bytes: Vec<u8> = pcm.iter().flat_map(|s| s.to_le_bytes()).collect();
        Session::new(&key).transcribe(or(&m.stt, openrouter::DEFAULT_STT), &bytes).map_err(|e| e.to_string())
    }

    fn http(&self, method: &str, url: &str, body: &str) -> Result<String, String> {
        if self.shared.net.lock().unwrap().sta_ip.is_none() {
            return Err("The face isn't on Wi-Fi".into());
        }
        let (status, reply) = openrouter::request(method, url, body.as_bytes(), MAX_REPLY).map_err(|e| e.to_string())?;
        let text = String::from_utf8_lossy(&reply).into_owned();
        if status >= 400 {
            return Err(format!("The server answered with error {status}: {}", text.chars().take(200).collect::<String>()));
        }
        Ok(text)
    }

    fn ask(&self, question: &str) -> Result<String, String> {
        let (key, m) = self.key_and_models()?;
        let input = [json!({ "role": "user", "content": question })];
        let items = Session::new(&key)
            .respond(or(&m.chat, openrouter::DEFAULT_CHAT), "Answer briefly, in plain text without markdown.", &input, &json!([]), |_| !self.stopped())
            .map_err(|e| e.to_string())?
            .ok_or("stopped")?;
        let last = items.iter().rfind(|i| i["type"] == "message");
        let parts = last.and_then(|m| m["content"].as_array()).into_iter().flatten();
        Ok(parts.filter_map(|p| p["text"].as_str()).collect::<String>().trim().to_string())
    }

    fn mac(&self, command: &str) -> Result<String, String> {
        crate::mac::run(&self.shared, command, false, "", &format!("script {}", self.name), || {}, || !self.stopped()).map_err(|e| e.to_string())
    }

    fn load(&self, key: &str) -> Option<String> {
        library::saved(&self.name, key)
    }

    fn save(&self, key: &str, json: &str) -> Result<(), String> {
        library::keep(&self.name, key, json).map_err(|e| e.to_string())
    }

    fn now(&self) -> (i64, i32) {
        (crate::rtc::now().unwrap_or(0), self.shared.settings.lock().unwrap().zone.unwrap_or(0))
    }

    fn pause(&self, ms: u32) {
        let rt = self.rt();
        let until = Instant::now() + Duration::from_millis(ms as u64);
        let mut s = rt.lock();
        loop {
            let left = until.saturating_duration_since(Instant::now());
            if s.stop || left.is_zero() {
                return;
            }
            s = rt.1.wait_timeout(s, left).unwrap().0;
        }
    }

    fn i2c_read(&self, addr: u8, reg: u8, n: usize) -> Result<Vec<u8>, String> {
        self.bus(addr, vec![reg], n)
    }

    fn i2c_write(&self, addr: u8, bytes: &[u8]) -> Result<(), String> {
        self.bus(addr, bytes.to_vec(), 0).map(|_| ())
    }

    fn log(&self, line: &str) {
        if cfg!(feature = "autorun") {
            info!("script says: {line}");
        }
        self.rt().note(line);
    }
}

/// Whether `code` would start, found out on a stack deep enough for the parser.
pub fn check(code: &str) -> Result<(), String> {
    let (tx, rx) = std::sync::mpsc::channel();
    let code = code.to_string();
    let spawned = crate::spawn_psram("check", CHECK_STACK, move || {
        let result = {
            let _psram = crate::heap::psram();
            lens_script::check(&code)
        };
        let _ = tx.send(result);
    });
    spawned.map_err(|e| e.to_string())?;
    rx.recv().unwrap_or_else(|_| Err("the script couldn't be checked".into()))
}

/// Start the script called `name` on a thread of its own.
pub fn launch(shared: &Arc<Shared>, speaker: &Speaker, name: &str) -> Result<()> {
    #[allow(unused_mut)]
    let mut script = library::script(name)?;
    #[cfg(feature = "autorun")]
    if let Some(code) = option_env!("AUTORUN_CODE") {
        // the bench build can run a file from the Mac under a saved script's name
        script.code = code.to_string();
    }
    let name = library::name_of(name)?;
    {
        let mut s = shared.script.lock();
        if s.running.is_some() {
            bail!("another script is still running");
        }
        let wanted = s.wanted.take();
        *s = State { running: Some(name.clone()), wanted, ..Default::default() };
        shared.script.2.store(false, std::sync::atomic::Ordering::Release);
    }
    let (sh, sp, n) = (shared.clone(), speaker.clone(), name.clone());
    // Below the render and audio threads, so a script that never rests can't stall them. On the render
    // thread's core: the two take turns there. Side by side on two cores they push each other's code
    // out of the one small instruction cache, and a script then runs at half the speed.
    let spawned = crate::spawn_psram_on("script", RUN_STACK, 4, Some(esp_idf_svc::hal::cpu::Core::Core1), move || {
        info!("script {n}: started");
        let result = {
            // the engine and everything the script makes is gone before this is
            let _psram = crate::heap::psram();
            let host: Rc<dyn Host> = Rc::new(Board { shared: sh.clone(), speaker: sp, name: n.clone() });
            lens_script::run(&script.code, host)
        };
        if let Err(e) = &result {
            warn!("script {n}: {e}");
            sh.script.note(&format!("Stopped: {e}"));
        }
        let mut s = sh.script.lock();
        s.running = None;
        s.stop = false;
        sh.script.2.store(false, std::sync::atomic::Ordering::Release);
        s.error = result.err();
        (s.frame, s.led, s.brightness, s.buzz_until) = (None, None, None, None);
        sh.script.1.notify_all();
    });
    if let Err(e) = spawned {
        shared.script.lock().running = None;
        return Err(e);
    }
    Ok(())
}
