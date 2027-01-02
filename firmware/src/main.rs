//! Lensed robot face for the M5Stack StopWatch (ESP32-S3).
//!
//! Boot: power rails (PMIC + IO expander) → AMOLED → IMU → setup hotspot + captive portal → join the
//! saved Wi-Fi. A render thread on core 1 animates the face (face-core) and pushes changed rows to
//! the panel; the web page edits the same config JSON as the browser prototype.

mod agent;
mod board;
mod bonjour;
mod disk;
mod display;
mod dns;
mod heap;
mod icons;
mod imu;
mod input;
mod library;
mod logs;
mod mac;
mod mic;
mod net;
mod openrouter;
mod ota;
mod power;
mod rtc;
mod script;
mod speaker;
mod state;
mod store;
mod tuned;
mod voice;
mod web;

use anyhow::Result;
use esp_idf_svc::eventloop::EspSystemEventLoop;
use esp_idf_svc::hal::cpu::Core;
use esp_idf_svc::hal::delay::FreeRtos;
use esp_idf_svc::hal::i2c::{I2cConfig, I2cDriver};
use esp_idf_svc::hal::peripherals::Peripherals;
use esp_idf_svc::hal::delay::TickType;
use esp_idf_svc::hal::task::notification::Notification;
use esp_idf_svc::hal::task::thread::{MallocCap, ThreadSpawnConfiguration};
use esp_idf_svc::hal::units::Hertz;
use esp_idf_svc::nvs::EspDefaultNvsPartition;
use esp_idf_svc::sntp::{EspSntp, SntpConf};
use face_core::clock::minute_of_day;
use face_core::gesture::{Ev, Gesture};
use face_core::canvas::Canvas;
use face_core::lists::{Cards, ListUi, Row};
use face_core::pager::PagerUi;
use face_core::menu::{Act, Menu, MenuInfo, MenuItem};
use face_core::planner::Due;
use face_core::raster::Raster;
use face_core::wifi_ui::{bars, Action, Net, WifiUi};
use face_core::{AlertIcon, DeviceStatus, Expr, Face, Frame, Imu, Overlay, Rgb};
use input::BtnEv;
use log::{error, info, warn};
use state::{Cmd, NetCmd, Shared};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[global_allocator]
static HEAP: heap::Heap = heap::Heap;

const FRAME_TIME: Duration = Duration::from_millis(33); // ~30 fps cap
/// Changed rows of a script's frame this far apart are sent to the panel as strips of their own.
const SEND_APART: usize = 24;
/// The longest the screen waits for a script's next frame before it looks at the buttons again.
const SCRIPT_WAIT: Duration = Duration::from_millis(66);
/// How long a script's screen says how to leave it.
const EXIT_HINT: Duration = Duration::from_secs(3);
const STATUS_PERIOD: Duration = Duration::from_secs(1);
/// Internal RAM, because this thread saves settings to flash; about 9 KB is used.
const RENDER_STACK: usize = 20 * 1024;
/// Below this charge the power LED blinks; otherwise it stays off.
const LOW_BATTERY: u8 = 10;
const BLINK_EVERY: u128 = 4000;
const BLINK_MS: u128 = 700;
/// How long a timer or reminder rings, how often it chimes, and how long it buzzes each time.
const RING_FOR: Duration = Duration::from_secs(60);
const RING_EVERY: u128 = 2000;
const BUZZ_MS: u128 = 400;
/// The buzz when the wake word is heard; the motor is switched once a frame, so it runs a little longer.
const NUDGE: Duration = Duration::from_millis(90);

#[derive(Clone, Copy, PartialEq)]
enum Screen {
    Face,
    Wifi,
    Menu,
    Timers,
    Notes,
    /// A script is drawing.
    Script,
    /// The saved scripts, to pick one to run.
    Scripts,
    /// The last chats, to read.
    History,
}

/// A swipe this long in one direction is one, for scripts.
const SWIPE: f32 = 60.0;

/// A timer or reminder that is going off.
struct Ring {
    due: Due,
    since: Instant,
    chimes: u128,
    /// The screen was off, so it goes off again if nobody reacts.
    woke: bool,
}

/// Two soft bell notes for the speaker.
fn chime() -> Vec<i16> {
    let rate = mic::RATE as f32;
    let bell = |t: f32, hz: f32| if t < 0.0 { 0.0 } else { (t * 200.0).min(1.0) * (-t * 7.0).exp() * (t * hz * std::f32::consts::TAU).sin() };
    (0..mic::RATE * 9 / 10).map(|i| i as f32 / rate).map(|t| ((bell(t, 880.0) + bell(t - 0.18, 1174.7)) * 11_000.0) as i16).collect()
}

fn main() -> Result<()> {
    esp_idf_svc::sys::link_patches();
    logs::start();
    info!("LensFace {}", env!("CARGO_PKG_VERSION"));

    let p = Peripherals::take()?;
    let sysloop = EspSystemEventLoop::take()?;
    let nvs = EspDefaultNvsPartition::take()?;

    let store = store::Store::new(nvs.clone())?;
    let settings = store.load();
    let shared = Arc::new(Shared::new(store, settings));
    // chats, skills and scripts; their names are read once the volume is up
    disk::start();
    library::load();

    // --- power rails, then the panel
    let mut i2c = I2cDriver::new(p.i2c0, p.pins.gpio47, p.pins.gpio48, &I2cConfig::new().baudrate(Hertz(100_000)))?; // PMIC's default speed; the factory firmware runs the bus at 100 kHz
    let board = board::Board::power_up(&mut i2c)?;
    match rtc::load(&mut i2c) {
        Ok(true) => info!("time set from the clock chip"),
        Ok(false) => info!("the clock chip has no time yet"),
        Err(e) => warn!("{e}"),
    }
    let display = display::Display::new()?;
    let speaker = speaker::Speaker::default();
    let voice = voice::start(shared.clone(), speaker.clone())?;
    icons::start(shared.clone());
    #[cfg(feature = "capture")]
    {
        *shared.speaker.lock().unwrap() = Some(speaker.clone());
    }
    let mic = match mic::start(p.i2s0, p.pins.gpio17, p.pins.gpio16, p.pins.gpio21, p.pins.gpio18, p.pins.gpio15, &mut i2c, voice.clone(), speaker.clone()) {
        Ok(m) => Some(m),
        Err(e) => {
            warn!("audio unavailable: {e}");
            None
        }
    };
    let buttons = match input::Buttons::new(p.pins.gpio2, p.pins.gpio1) {
        Ok(b) => Some(b),
        Err(e) => {
            warn!("buttons unavailable: {e}");
            None
        }
    };

    // --- render thread, pinned to core 1 (Wi-Fi lives on core 0)
    ThreadSpawnConfiguration {
        name: Some(c"render"),
        stack_size: RENDER_STACK,
        priority: 5,
        pin_to_core: Some(Core::Core1),
        ..Default::default()
    }
    .set()?;
    let sh = shared.clone();
    // std's Builder stack size wins over ThreadSpawnConfiguration's
    std::thread::Builder::new().stack_size(RENDER_STACK).spawn(move || render_loop(display, board, i2c, buttons, mic, voice, sh))?;
    ThreadSpawnConfiguration::default().set()?;

    // --- network: hotspot + captive portal + saved Wi-Fi
    power::init();
    let wifi = Arc::new(Mutex::new(net::create(p.modem, sysloop.clone(), nvs)?));
    net::spawn(wifi.clone(), shared.clone(), sysloop)?;
    let sh = shared.clone();
    match EspSntp::new_with_callback(&SntpConf::default(), move |_| sh.time_synced.store(true, Ordering::Release)) {
        Ok(sntp) => std::mem::forget(sntp),
        Err(e) => warn!("no network time: {e}"),
    }
    if let Err(e) = dns::spawn(net::AP_IP) {
        error!("captive DNS failed to start: {e}");
    }
    if let Err(e) = bonjour::spawn(shared.clone()) {
        warn!("LensFlash won't find this face by itself: {e}");
    }
    let web = web::start(shared.clone(), wifi);
    let (free, block) = unsafe {
        use esp_idf_svc::sys::{heap_caps_get_free_size, heap_caps_get_largest_free_block, MALLOC_CAP_INTERNAL};
        (heap_caps_get_free_size(MALLOC_CAP_INTERNAL), heap_caps_get_largest_free_block(MALLOC_CAP_INTERNAL))
    };
    info!("internal RAM: {free} bytes free, largest block {block}");
    match web {
        Ok(server) => {
            info!("setup page at http://{}/", net::AP_IP);
            std::mem::forget(server);
        }
        Err(e) => {
            error!("setup page failed to start: {e}");
            shared.push(Cmd::Alert(AlertIcon::Bang, "No setup page".into(), "Try restarting".into(), Some(10.0)));
        }
    }
    // everything came up, so firmware that arrived as an update gets to stay
    ota::confirm();
    // returning frees this task's stack; the other threads keep running
    Ok(())
}

/// Spawn a thread with its stack in PSRAM, since internal RAM is scarce. It must never write flash.
fn spawn_psram(name: &str, stack: usize, f: impl FnOnce() + Send + 'static) -> Result<()> {
    spawn_psram_at(name, stack, 5, f)
}

/// As [`spawn_psram`] with a FreeRTOS priority; the others run at 5.
fn spawn_psram_at(name: &str, stack: usize, priority: u8, f: impl FnOnce() + Send + 'static) -> Result<()> {
    spawn_psram_on(name, stack, priority, None, f)
}

/// As [`spawn_psram_at`], kept to one core when `core` is given.
fn spawn_psram_on(name: &str, stack: usize, priority: u8, core: Option<Core>, f: impl FnOnce() + Send + 'static) -> Result<()> {
    ThreadSpawnConfiguration { stack_alloc_caps: MallocCap::Spiram | MallocCap::Cap8bit, priority, pin_to_core: core, ..Default::default() }.set()?;
    let spawned = std::thread::Builder::new().name(name.into()).stack_size(stack).spawn(f);
    ThreadSpawnConfiguration::default().set()?;
    spawned?;
    Ok(())
}

/// Frame timing for the debug HUD, averaged over half-second windows.
struct HudStats {
    since: Instant,
    frames: u32,
    draw: Duration,
    flush: Duration,
    shown: (f32, f32, f32),
}

impl HudStats {
    fn new() -> Self {
        Self { since: Instant::now(), frames: 0, draw: Duration::ZERO, flush: Duration::ZERO, shown: (0.0, 0.0, 0.0) }
    }

    fn frame(&mut self, draw: Duration, flush: Duration) {
        self.frames += 1;
        self.draw += draw;
        self.flush += flush;
    }

    fn due(&mut self) -> bool {
        let el = self.since.elapsed();
        if el < Duration::from_millis(500) || self.frames == 0 {
            return false;
        }
        let n = self.frames as f32;
        self.shown = (n / el.as_secs_f32(), self.draw.as_secs_f32() * 1000.0 / n, self.flush.as_secs_f32() * 1000.0 / n);
        *self = Self { shown: self.shown, ..Self::new() };
        true
    }

    fn lines(&self, shared: &Shared, touch: &input::Touch, (a, b): (bool, bool), imu: Imu, taps: u32, mic: Option<mic::Levels>, listening: bool) -> Vec<String> {
        use esp_idf_svc::sys::{heap_caps_get_free_size, MALLOC_CAP_INTERNAL, MALLOC_CAP_SPIRAM};
        let n = shared.net.lock().unwrap().clone();
        let t = touch.last;
        let (int, ext) = unsafe { (heap_caps_get_free_size(MALLOC_CAP_INTERNAL), heap_caps_get_free_size(MALLOC_CAP_SPIRAM)) };
        let (fps, draw, flush) = self.shown;
        vec![
            format!("{fps:4.1} fps  draw {draw:3.0}  push {flush:3.0} ms"),
            format!("touch {} {:3},{:3} taps {} err {}", if t.down { "DOWN" } else { "up  " }, t.x, t.y, taps, touch.errors),
            match mic {
                Some(m) => format!("mic {:6.1} dBFS  wake {:.2} {}", m.db, m.wake, if listening { "LISTENING" } else { "" }),
                None => "mic unavailable".to_string(),
            },
            format!("btn A {}  B {}", if a { "DOWN" } else { "up" }, if b { "DOWN" } else { "up" }),
            format!("imu p{:6.1} y{:6.1} r{:6.1}", imu.pitch, imu.yaw, imu.roll),
            format!("heap {}k int  {}k psram", int / 1024, ext / 1024),
            match &n.sta_ip {
                Some(ip) => format!("wifi {ip}"),
                None if n.connecting => format!("wifi joining {}", n.sta_ssid),
                None if n.sta_ssid.is_empty() => "wifi not set up".to_string(),
                None => format!("wifi offline ({})", n.sta_ssid),
            },
            if n.ap_on { format!("ap   {} {}", n.ap_ip, n.ap_ssid) } else { "ap   off".to_string() },
        ]
    }
}

fn apply(face: &mut Face, cmd: Cmd) {
    match cmd {
        Cmd::Expr(e) => {
            if let Some(e) = Expr::from_name(&e) {
                face.set_expr(e)
            }
        }
        Cmd::Overlay(o) => {
            if let Some(o) = Overlay::from_name(&o) {
                face.set_overlay(o)
            }
        }
        Cmd::Listen(on) => face.set_listening(on),
        Cmd::Speak(t) => face.speak(&t),
        Cmd::StopSpeaking => face.stop_speaking(),
        Cmd::Loading(t) => face.loading(&t),
        Cmd::Caption(t) => face.set_caption(&t),
        Cmd::Working(t) => face.set_working(t.as_deref()),
        Cmd::Alert(icon, t, b, Some(secs)) => face.notify_with(icon, &t, &b, secs),
        Cmd::Alert(icon, t, b, None) => face.alert_with(icon, &t, &b),
        // handled by the render loop
        Cmd::Sleep(_) => {}
    }
}

/// The line under *Update* in the menu.
fn update_line(shared: &Shared, online: bool) -> String {
    use ota::Phase;
    let u = shared.update.lock().unwrap();
    let latest = u.latest.as_deref().unwrap_or("");
    match u.phase {
        Phase::Checking => "Looking...".into(),
        Phase::Installing => format!("Installing {latest}, {}%", u.percent),
        _ if !online => "Needs Wi-Fi".into(),
        Phase::Idle => concat!("Version ", env!("CARGO_PKG_VERSION")).into(),
        Phase::Current => concat!(env!("CARGO_PKG_VERSION"), " is the newest").into(),
        Phase::Available => format!("{latest} is ready, tap to install"),
        Phase::Failed => "Failed, tap to try again".into(),
    }
}

fn menu_info(shared: &Shared, battery: &mut board::Battery<input::Bus>) -> MenuInfo {
    let n = shared.net.lock().unwrap();
    let kept = library::catalog();
    let count = |n: usize, one: &str, many: &str| match n {
        0 => format!("No {many} yet"),
        1 => format!("1 {one}"),
        n => format!("{n} {many}"),
    };
    MenuInfo {
        scripts: count(kept.scripts.len(), "script", "scripts"),
        history: count(kept.chats, "chat", "chats"),
        battery: battery.percent().map_or("Unknown".into(), |p| format!("{p}%")),
        power: battery.describe(),
        ip: match &n.sta_ip {
            Some(ip) => ip.clone(),
            None if n.connecting => "Connecting...".into(),
            None => "Not connected".into(),
        },
        update: update_line(shared, n.sta_ip.is_some()),
    }
}

/// How long the panel needs between leaving sleep mode and being switched on.
const PANEL_WAKE: Duration = Duration::from_millis(150);

/// The parts of the board that sleep and wake together with the screen.
struct Parts<'a> {
    display: &'a mut display::Display,
    board: &'a board::Board,
    bus: &'a mut input::Bus,
    imu: &'a mut Option<imu::ImuReader>,
    touch: &'a mut input::Touch,
    /// The codec and its threads started.
    audio: bool,
    shared: &'a Shared,
}

impl Parts<'_> {
    /// Screen off, and everything not needed to stay on Wi-Fi stopped (see `power.rs`).
    fn sleep(self) {
        if let Err(e) = self.display.sleep() {
            error!("display sleep: {e}");
        }
        if self.audio {
            // their clocks would keep the chip from dozing
            mic::pause(true);
            if let Err(e) = mic::codec_suspend(self.bus) {
                warn!("{e}");
            }
        }
        if let Some(Err(e)) = self.imu.as_mut().map(|i| i.sleep(true)) {
            warn!("{e}");
        }
        self.touch.sleep();
        self.shared.asleep.store(true, Ordering::Release);
        self.shared.net_cmd(NetCmd::Power);
        power::doze(true);
    }

    /// Undo [`sleep`](Self::sleep). The codec's volume has to be set again afterwards.
    fn wake(self) {
        power::doze(false);
        self.shared.asleep.store(false, Ordering::Release);
        self.shared.net_cmd(NetCmd::Power);
        let began = Instant::now();
        if let Err(e) = self.display.wake_start() {
            error!("display wake: {e}");
        }
        if self.audio {
            mic::pause(false);
            if let Err(e) = mic::codec_resume(&mut self.bus.0.borrow_mut()) {
                warn!("{e}");
            }
        }
        if let Some(Err(e)) = self.imu.as_mut().map(|i| i.sleep(false)) {
            warn!("{e}");
        }
        match self.board.reset_touch(self.bus) {
            Ok(()) => self.touch.wake(),
            Err(e) => warn!("{e}"),
        }
        std::thread::sleep(PANEL_WAKE.saturating_sub(began.elapsed()));
        if let Err(e) = self.display.wake_finish() {
            error!("display wake: {e}");
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_loop(
    mut display: display::Display,
    board: board::Board,
    i2c: I2cDriver<'static>,
    mut buttons: Option<input::Buttons>,
    mic: Option<Arc<Mutex<mic::Levels>>>,
    voice: voice::Voice,
    shared: Arc<Shared>,
) {
    // IMU, touch, PMIC, amplifier, codec and clock chip share the bus; all live on this thread
    let mut bus = input::Bus(Rc::new(RefCell::new(i2c)));
    let mut imu = match imu::ImuReader::new(bus.clone()) {
        Ok(i) => Some(i),
        Err(e) => {
            warn!("IMU unavailable, the eyes won't follow tilt: {e}");
            None
        }
    };
    let mut battery = board::Battery::new(bus.clone());
    let mut status_at: Option<Instant> = None;
    let mut touch = input::Touch::new(bus.clone());
    let mut amp = false;
    let mut volume = None;
    let mut hud_on = false;
    let mut hud = HudStats::new();
    let mut gesture = Gesture::new();
    let mut taps = 0u32;
    let mut wifi_ui = WifiUi::new();
    let mut screen = Screen::Face;
    let mut wifi_from_menu = false;
    let mut menu = Menu::new();
    let mut ui_raster = Raster::new();
    let mut led = false;
    let mut motor = false;
    let mut nudge: Option<Instant> = None;
    let mut level = None;
    let mut level_at: Option<Instant> = None;
    let mut ring: Option<Ring> = None;
    let chime = chime();
    let mut list = ListUi::new();
    let mut pager = PagerUi::new();
    let mut canvas = Canvas::new();
    // when the running script got the screen, whether its frames carry the hint on leaving, and
    // whether this turn of the loop drew one
    let (mut script_began, mut hinted, mut drew_script) = (None::<Instant>, false, false);
    // what a script sees of a swipe: how far the finger has gone since it came down
    let mut dragged = (0.0f32, 0.0f32);
    // the names behind the cards of the script list
    let mut script_names: Vec<String> = Vec::new();
    let mut pairing_shown = false;
    let booted = Instant::now();
    let mut asleep = false;
    let mut frame = Frame::new(display::W, display::H); // ~650 KB, lands in PSRAM
    let mut face = Face::new(shared.face_config());
    mic::set_wake(face.cfg.wake, face.cfg.sens);
    let mut version = shared.face_version();
    let mut last = Instant::now();
    let mut stats = (0u32, Duration::ZERO, Instant::now());
    let mut parts = [Duration::ZERO; 3];
    // a button press ends the wait of a sleeping face
    let pressed = Notification::new();
    if let Some(Err(e)) = buttons.as_mut().map(|b| b.on_press(pressed.notifier())) {
        warn!("buttons won't wake a sleeping face at once: {e}");
    }
    macro_rules! board_parts {
        () => {
            Parts { display: &mut display, board: &board, bus: &mut bus, imu: &mut imu, touch: &mut touch, audio: mic.is_some(), shared: &shared }
        };
    }

    loop {
        let start = Instant::now();
        let dt = (start - last).as_secs_f32();
        last = start;

        let v = shared.face_version();
        if v != version {
            version = v;
            face.set_config(shared.face_config());
            mic::set_wake(face.cfg.wake, face.cfg.sens);
        }
        let mut sleep_asked = None;
        for c in shared.take_cmds() {
            match c {
                Cmd::Sleep(on) => sleep_asked = Some(on),
                c => apply(&mut face, c),
            }
        }

        if volume != Some(face.cfg.volume) {
            volume = Some(face.cfg.volume);
            if let Err(e) = mic::set_volume(&mut bus, face.cfg.volume) {
                warn!("{e}");
            }
        }
        if amp != voice.speaker.playing() {
            amp = !amp;
            if let Err(e) = board.set_amp(&mut bus, amp) {
                warn!("{e}");
            }
        }
        shared.busy.store(voice.busy() || ring.is_some(), Ordering::Release);
        face.set_voice(if ring.is_some() && !voice.busy() { None } else { voice.speaker.mouth() });

        if level_at.map_or(true, |t| t.elapsed() >= STATUS_PERIOD) {
            level_at = Some(Instant::now());
            level = battery.percent();
        }
        let led_on = level.is_some_and(|p| p < LOW_BATTERY) && booted.elapsed().as_millis() % BLINK_EVERY < BLINK_MS;
        // a script may have the light
        let led_on = shared.script.outputs().led.unwrap_or(led_on);
        if led != led_on {
            led = led_on;
            if let Err(e) = board.set_led(&mut bus, led) {
                warn!("{e}");
            }
        }

        let now = rtc::now();
        let zone = {
            let mut s = shared.settings.lock().unwrap();
            let zone = s.zone;
            if let Some(t) = now {
                if ring.is_none() {
                    if let Some(due) = s.planner.due(t, zone.unwrap_or(0)) {
                        info!("ringing: {}", due.title);
                        shared.net_cmd(NetCmd::SavePlanner);
                        ring = Some(Ring { due, since: Instant::now(), chimes: 0, woke: asleep });
                    }
                }
                face.set_timer(s.planner.next_timer(t));
            }
            zone
        };

        let mut bev = buttons.as_mut().map(|b| b.poll()).unwrap_or(BtnEv::None);
        // a press sent from LensFlash or the iPhone app counts as one of the buttons' own
        let remote = shared.remote.take_button();
        if bev == BtnEv::None {
            bev = remote.unwrap_or(BtnEv::None);
        }
        if asleep {
            // the touch screen is off while asleep, for a touch sent from afar too
            shared.remote.clear_touch();
            let held = |b: &Option<input::Buttons>| b.as_ref().is_some_and(|b| b.state() != (false, false));
            // read twice, so a bouncing contact doesn't count
            let press = held(&buttons) && {
                FreeRtos::delay_ms(10);
                held(&buttons)
            };
            let wanted = shared.script.wanted() || shared.pairing_asked().is_some() || shared.ask.lock().unwrap().is_some();
            // like a press of a button, one sent from afar only wakes the screen
            if !press && remote.is_none() && ring.is_none() && sleep_asked != Some(false) && !wanted {
                // Wait for a button, or for the next look at the timers and the battery light. The chip
                // dozes meanwhile.
                let phase = booted.elapsed().as_millis() % BLINK_EVERY;
                let blink = if phase < BLINK_MS { BLINK_MS - phase } else { BLINK_EVERY - phase };
                let wait = if level.is_some_and(|p| p < LOW_BATTERY) { blink.min(1000) as u64 + 1 } else { 1000 };
                if let Some(b) = buttons.as_mut() {
                    b.watch();
                }
                pressed.wait(TickType::new_millis(wait).ticks());
                continue;
            }
            // this press only wakes the screen
            if let Some(b) = buttons.as_mut().filter(|_| press) {
                b.swallow();
            }
            asleep = false;
            board_parts!().wake();
            volume = None;
            face.invalidate();
            if let Some(i) = imu.as_mut() {
                i.gaze.facing_user();
            }
            last = Instant::now();
            continue;
        }
        if sleep_asked == Some(true) && !voice.busy() && ring.is_none() && !shared.script.active() {
            asleep = true;
            board_parts!().sleep();
            continue;
        }

        let angles = imu.as_mut().map(|i| i.read(dt, face.cfg.level)).unwrap_or_default();

        if status_at.map_or(true, |t| t.elapsed() >= STATUS_PERIOD) {
            status_at = Some(Instant::now());
            let (online, connecting) = {
                let n = shared.net.lock().unwrap();
                (n.sta_ip.is_some(), n.connecting)
            };
            let rssi = if online { net::sta_rssi() } else { None };
            face.set_device_status(Some(DeviceStatus { battery: level, wifi_bars: rssi.map_or(0, bars), connecting }));
            if screen == Screen::Menu {
                menu.set_info(menu_info(&shared, &mut battery));
            }
            if shared.time_synced.swap(false, Ordering::AcqRel) {
                match rtc::save(&mut bus) {
                    Ok(()) => info!("clock chip set from the network"),
                    Err(e) => warn!("{e}"),
                }
            }
            face.set_clock(now.zip(zone).map(|(t, z)| minute_of_day(t, z)));
        }

        let tp = touch.poll();
        // a finger on the screen comes before a touch played from LensFlash or the iPhone app
        let tp = match shared.remote.finger() {
            Some((down, x, y)) if !tp.down => input::TouchPoint { down, x, y },
            _ => tp,
        };
        let mut ev = gesture.feed(tp.down, tp.x as f32, tp.y as f32, dt);
        if matches!(ev, Ev::Tap { .. }) {
            taps += 1;
        }
        if tp.down || bev != BtnEv::None {
            if let Some(i) = imu.as_mut() {
                i.gaze.facing_user();
            }
        }
        // --- scripts: one that was asked for starts once no chat is on, and has the screen while it runs
        if !voice.busy() && ring.is_none() {
            if let Some(name) = shared.script.take_wanted() {
                if let Err(e) = script::launch(&shared, &voice.speaker, &name) {
                    warn!("script {name}: {e}");
                    face.notify("Can't run the script", &e.to_string(), 4.0);
                }
            }
        }
        #[cfg(feature = "autorun")]
        {
            // for measuring on the bench: start a saved script by itself, and stop it again
            static AT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let secs = booted.elapsed().as_secs() as u32;
            if secs >= 30 && AT.load(Ordering::Relaxed) == 0 {
                AT.store(1, Ordering::Relaxed);
                shared.script.want(env!("AUTORUN"));
            }
            if secs >= 75 && AT.load(Ordering::Relaxed) == 1 {
                AT.store(2, Ordering::Relaxed);
                info!("autorun: stopping");
                shared.script.stop();
            }
        }
        let scripting = shared.script.active();
        if scripting && ring.is_none() && screen != Screen::Script {
            screen = Screen::Script;
            script_began = Some(Instant::now());
            hinted = false;
            canvas.invalidate();
            dragged = (0.0, 0.0);
        } else if !scripting && screen == Screen::Script {
            screen = Screen::Face;
            face.invalidate();
            if let Some(why) = shared.script.take_error() {
                face.notify("The script stopped", &why, 6.0);
            }
        }
        let wants = shared.script.outputs();
        if screen == Screen::Script {
            let swipe = match ev {
                Ev::Drag { dx, dy, .. } => {
                    dragged = (dragged.0 + dx, dragged.1 + dy);
                    None
                }
                Ev::Release { .. } => {
                    let (dx, dy) = std::mem::take(&mut dragged);
                    if dx.abs().max(dy.abs()) < SWIPE {
                        None
                    } else if dx.abs() > dy.abs() {
                        Some(if dx < 0.0 { "left" } else { "right" })
                    } else {
                        Some(if dy < 0.0 { "up" } else { "down" })
                    }
                }
                _ => None,
            };
            if matches!(bev, BtnEv::HoldA | BtnEv::BothHeld) {
                shared.script.stop();
            }
            shared.script.feed(script::Inputs {
                touch: (tp.down, tp.x as f32, tp.y as f32),
                tap: if let Ev::Tap { x, y } = ev { Some((x, y)) } else { None },
                swipe,
                held: buttons.as_ref().map(|b| b.state()).unwrap_or_default(),
                click: match bev {
                    BtnEv::ClickA => Some(lens_script::Button::A),
                    BtnEv::ClickB => Some(lens_script::Button::B),
                    _ => None,
                },
                tilt: [angles.pitch, angles.yaw, angles.roll],
                motion: imu.as_ref().map_or(([0.0, 0.0, 1.0], [0.0; 3]), |i| i.raw),
                battery: level,
                mic: mic.as_ref().map_or(-96.0, |m| m.lock().unwrap().db),
            });
            for job in shared.script.take_bus() {
                use embedded_hal::i2c::I2c;
                let mut read = vec![0u8; job.read];
                let done = if job.read == 0 { bus.write(job.addr, &job.write) } else { bus.write_read(job.addr, &job.write, &mut read) };
                shared.script.bus_done(&job, done.map(|()| read).map_err(|e| format!("I2C: {e:?}")));
            }
        }

        // --- a Mac asks to pair: the right button says yes
        match shared.pairing_asked() {
            Some((name, code)) if !voice.busy() && ring.is_none() && !scripting => {
                if screen != Screen::Face {
                    screen = Screen::Face;
                    face.invalidate();
                }
                pairing_shown = true;
                face.alert(&format!("Pair with {name}?"), &format!("Code {code}. Right button: yes"));
                if matches!(bev, BtnEv::ClickA | BtnEv::ClickB | BtnEv::HoldA) {
                    let yes = bev == BtnEv::ClickB;
                    match shared.answer_pairing(yes) {
                        Ok(()) if yes => face.notify("Paired", &name, 3.0),
                        Ok(()) => face.set_overlay(Overlay::None),
                        Err(e) => face.notify("Can't pair", &e.to_string(), 4.0),
                    }
                    pairing_shown = false;
                    // this press only answers
                    (bev, ev) = (BtnEv::None, Ev::None);
                }
            }
            Some(_) => {}
            None if pairing_shown => {
                // nobody answered in time
                pairing_shown = false;
                face.set_overlay(Overlay::None);
            }
            None => {}
        }

        // "lens" starts a chat as the right button does; said during one, `voice` has dealt with it
        if shared.woken.swap(false, Ordering::AcqRel) && screen == Screen::Face && !voice.busy() && ring.is_none() && !shared.updating.load(Ordering::Acquire) {
            match voice.ready() {
                Ok(()) => voice.begin_hands_free(),
                Err(why) => face.notify("Can't chat yet", why, 2.5),
            }
        }
        // a question typed in LensFlash starts a chat of its own
        if !voice.busy() && ring.is_none() && !scripting && !shared.updating.load(Ordering::Acquire) {
            if let Some(question) = shared.ask.lock().unwrap().take() {
                if screen != Screen::Face {
                    screen = Screen::Face;
                    face.invalidate();
                }
                match voice.ready() {
                    Ok(()) => voice.ask(question),
                    Err(why) => face.notify("Can't chat yet", why, 2.5),
                }
            }
        }
        // a short buzz says the wake word was heard; it lasts until the next frame
        if shared.buzz.swap(false, Ordering::AcqRel) {
            nudge = Some(Instant::now());
        }
        let mut buzz = nudge.is_some_and(|at| at.elapsed() < NUDGE) || wants.buzz;
        if !buzz {
            nudge = None;
        }
        if let Some(r) = &mut ring {
            let seen = bev != BtnEv::None || matches!(ev, Ev::Tap { .. } | Ev::HoldStart { .. });
            let ms = r.since.elapsed().as_millis();
            if seen || r.since.elapsed() >= RING_FOR {
                if let Some(key) = r.due.key.filter(|_| seen) {
                    shared.settings.lock().unwrap().planner.remove(key);
                    shared.net_cmd(NetCmd::SavePlanner);
                }
                if !voice.busy() {
                    voice.speaker.stop();
                }
                face.set_overlay(Overlay::None);
                let sleep = r.woke && !seen;
                ring = None;
                // this press or tap only silences it
                (bev, ev) = (BtnEv::None, Ev::None);
                if sleep {
                    asleep = true;
                    board_parts!().sleep();
                }
            } else {
                if screen != Screen::Face {
                    screen = Screen::Face;
                    face.invalidate();
                }
                // repeated so the chat's captions can't replace it
                face.alert(r.due.title, &r.due.body);
                buzz |= ms % RING_EVERY < BUZZ_MS;
                if ms / RING_EVERY >= r.chimes {
                    r.chimes = ms / RING_EVERY + 1;
                    if mic.is_some() && !voice.busy() {
                        voice.speaker.begin();
                        voice.speaker.push(&chime);
                        voice.speaker.finish();
                    }
                }
            }
        }
        if motor != buzz {
            motor = buzz;
            if let Err(e) = board.set_motor(&mut bus, motor) {
                warn!("{e}");
            }
        }
        if asleep {
            continue;
        }
        if bev == BtnEv::BothHeld && screen != Screen::Script {
            hud_on = !hud_on;
            info!("debug HUD {}", if hud_on { "on" } else { "off" });
            if !hud_on {
                face.set_hud(Vec::new());
            }
        }
        let levels = mic.as_ref().map(|m| *m.lock().unwrap());
        if let Some(l) = levels {
            face.set_audio_bands(Some(l.bands));
        }

        if screen == Screen::Face {
            match bev {
                BtnEv::ClickA | BtnEv::HoldA if voice.busy() => voice.cancel(),
                BtnEv::ClickB if voice.busy() => voice.next(),
                BtnEv::ClickB if shared.updating.load(Ordering::Acquire) => face.notify("Updating", "Chat again after the restart", 2.5),
                BtnEv::ClickB if mic.is_none() => face.notify("Can't listen", "The microphone didn't start", 2.0),
                BtnEv::ClickB => match voice.ready() {
                    Ok(()) => voice.begin(),
                    Err(why) => {
                        let offline = shared.net.lock().unwrap().sta_ip.is_none();
                        face.notify_with(if offline { AlertIcon::Wifi } else { AlertIcon::Bang }, "Can't chat yet", why, 2.5)
                    }
                },
                BtnEv::ClickA => {
                    asleep = true;
                    board_parts!().sleep();
                    continue;
                }
                BtnEv::HoldA => {
                    menu.set_info(menu_info(&shared, &mut battery));
                    menu.open(hud_on, &face.cfg);
                    screen = Screen::Menu;
                }
                _ => {}
            }
        }
        match screen {
            Screen::Wifi => {
                if let Some(list) = shared.scan.lock().unwrap().take() {
                    wifi_ui.set_networks(list.into_iter().map(|(ssid, rssi, secure)| Net { ssid, rssi, secure }).collect());
                }
                if bev == BtnEv::HoldA {
                    screen = Screen::Face;
                    face.invalidate();
                } else {
                    let mut act = wifi_ui.on_event(ev);
                    match bev {
                        BtnEv::ClickA => act = wifi_ui.back(),
                        BtnEv::ClickB => act = wifi_ui.confirm(),
                        _ => {}
                    }
                    match act {
                        Action::None => {}
                        Action::Scan => shared.net_cmd(NetCmd::Scan),
                        Action::Home if wifi_from_menu => {
                            menu.refresh(hud_on, &face.cfg);
                            screen = Screen::Menu;
                        }
                        Action::Home => {
                            screen = Screen::Face;
                            face.invalidate();
                        }
                        Action::Join { ssid, pass } => match shared.set_wifi(&ssid, &pass) {
                            Ok(()) => {
                                info!("joining {ssid} from the device");
                                shared.reconnect();
                                screen = Screen::Face;
                                face.invalidate();
                            }
                            Err(e) => warn!("can't save Wi-Fi: {e}"),
                        },
                    }
                }
            }
            Screen::Menu => {
                let act = menu.on_event(ev);
                // the left button leaves the colour wheel first, then the menu
                if bev == BtnEv::ClickA && !menu.back() {
                    screen = Screen::Face;
                    face.invalidate();
                }
                // a level follows the finger at once and is saved when the finger lifts
                let keep = |key: &str, value: serde_json::Value| {
                    if let Err(e) = shared.merge_face(serde_json::json!({ key: value })) {
                        warn!("can't save {key}: {e}");
                    }
                };
                let hundredths = |v: f32| serde_json::json!((v as f64 * 100.0).round() / 100.0);
                let item = match act {
                    Some(Act::Open(item)) => Some(item),
                    Some(Act::Brightness(v, done)) => {
                        face.cfg.brightness = v;
                        if done {
                            keep("brightness", hundredths(v));
                        }
                        None
                    }
                    Some(Act::Volume(v, done)) => {
                        face.cfg.volume = v;
                        if done {
                            keep("volume", hundredths(v));
                        }
                        None
                    }
                    Some(Act::Background(c, done)) => {
                        if done {
                            keep("cBg", format!("#{:02x}{:02x}{:02x}", c.0, c.1, c.2).into());
                        }
                        None
                    }
                    None => None,
                };
                match item {
                    Some(MenuItem::Scripts) => {
                        let kept = library::catalog().scripts;
                        let names: Vec<String> = kept.iter().map(|s| s.0.clone()).collect();
                        list.open_with_icons("Scripts", ["No scripts yet.", "Ask me to make one."], icons::shown(&names));
                        list.set_rows(kept.iter().enumerate().map(|(i, (name, what))| Row { key: face_core::planner::Key::Note(i as u32), text: name.clone(), sub: what.clone(), tint: Rgb(142, 142, 147) }).collect());
                        script_names = names;
                        screen = Screen::Scripts;
                    }
                    Some(MenuItem::History) => {
                        let mut rows = Vec::new();
                        for t in library::recent(12) {
                            let key = face_core::planner::Key::Note(rows.len() as u32);
                            rows.push(Row { key, text: t.q, sub: "You".into(), tint: Rgb(10, 132, 255) });
                            let did = if t.tools.is_empty() { "Lens".to_string() } else { format!("Lens - {}", t.tools.join(", ")) };
                            rows.push(Row { key: face_core::planner::Key::Note(rows.len() as u32), text: t.a, sub: did, tint: Rgb(142, 142, 147) });
                        }
                        list.open_as("History", ["No chats yet.", "Press the right button to talk."], Cards::Read);
                        list.set_rows(rows);
                        list.to_end();
                        screen = Screen::History;
                    }
                    Some(MenuItem::Wifi) => {
                        wifi_from_menu = true;
                        screen = Screen::Wifi;
                        {
                            let s = shared.settings.lock().unwrap();
                            wifi_ui.set_saved(&s.ssid, &s.pass);
                        }
                        if wifi_ui.open() == Action::Scan {
                            shared.net_cmd(NetCmd::Scan);
                        }
                    }
                    Some(MenuItem::Hud) => {
                        hud_on = !hud_on;
                        if !hud_on {
                            face.set_hud(Vec::new());
                        }
                        menu.refresh(hud_on, &face.cfg);
                    }
                    Some(MenuItem::Update) => {
                        let online = shared.net.lock().unwrap().sta_ip.is_some();
                        if online && !shared.busy.load(Ordering::Acquire) {
                            if let Err(e) = ota::start(&shared) {
                                warn!("update: {e}");
                            }
                            menu.set_info(menu_info(&shared, &mut battery));
                        }
                    }
                    Some(MenuItem::Restart) => esp_idf_svc::hal::reset::restart(),
                    // the menu works these itself
                    Some(MenuItem::Brightness | MenuItem::Volume | MenuItem::Background) | None => {}
                }
            }
            Screen::Timers | Screen::Notes => {
                let removed = if screen == Screen::Notes { pager.on_event(ev) } else { list.on_event(ev) };
                if let Some(key) = removed {
                    shared.settings.lock().unwrap().planner.remove(key);
                    shared.net_cmd(NetCmd::SavePlanner);
                }
                if matches!(bev, BtnEv::ClickA | BtnEv::HoldA) {
                    screen = Screen::Face;
                    face.invalidate();
                }
            }
            Screen::Scripts | Screen::History => {
                let picked = list.on_event(ev);
                if let Some(name) = picked.and_then(|k| if let face_core::planner::Key::Note(i) = k { script_names.get(i as usize) } else { None }).filter(|_| screen == Screen::Scripts) {
                    shared.script.want(name);
                    screen = Screen::Face;
                    face.invalidate();
                } else if matches!(bev, BtnEv::ClickA | BtnEv::HoldA) {
                    menu.set_info(menu_info(&shared, &mut battery));
                    menu.refresh(hud_on, &face.cfg);
                    screen = Screen::Menu;
                }
            }
            // the script has the touch screen and the buttons
            Screen::Script => {}
            Screen::Face if matches!(ev, Ev::Tap { x, y } if face.timer_hit(x, y)) => {
                list.open("Timers", ["No timers running.", ""], true);
                screen = Screen::Timers;
            }
            // other touches are ignored so a stray one can't leave the screen mid-chat
            Screen::Face if voice.busy() => {}
            Screen::Face => match ev {
                Ev::Tap { .. } if face.overlay() == Overlay::Alert => {
                    // the setup prompt opens the network list until the face is online
                    if shared.net.lock().unwrap().sta_ip.is_some() {
                        face.set_overlay(Overlay::None);
                    } else {
                        wifi_from_menu = false;
                        screen = Screen::Wifi;
                        {
                            let s = shared.settings.lock().unwrap();
                            wifi_ui.set_saved(&s.ssid, &s.pass);
                        }
                        if wifi_ui.open() == Action::Scan {
                            shared.net_cmd(NetCmd::Scan);
                        }
                    }
                }
                Ev::HoldStart { .. } => {
                    pager.open("Notes & reminders", ["Nothing here yet.", "Ask me to note something."]);
                    screen = Screen::Notes;
                }
                _ => {}
            },
        }
        if hud_on && hud.due() {
            let btn = buttons.as_ref().map(|b| b.state()).unwrap_or_default();
            face.set_hud(hud.lines(&shared, &touch, btn, angles, taps, levels, face.listening()));
        }

        let t0 = Instant::now();
        let rows = match screen {
            Screen::Wifi => {
                wifi_ui.update(dt);
                wifi_ui.render(&mut frame, &mut ui_raster)
            }
            Screen::Menu => {
                menu.update(dt);
                menu.render(&mut frame, &mut ui_raster)
            }
            Screen::Timers => {
                let rows = now.map_or(Vec::new(), |t| shared.settings.lock().unwrap().planner.timer_rows(t));
                list.set_rows(rows);
                list.update(dt);
                list.render(&mut frame, &mut ui_raster)
            }
            Screen::Notes => {
                let rows = shared.settings.lock().unwrap().planner.note_rows(now.unwrap_or(0) + zone.unwrap_or(0) as i64);
                pager.set_rows(rows);
                pager.update(dt);
                pager.render(&mut frame, &mut ui_raster)
            }
            Screen::Scripts | Screen::History => {
                list.update(dt);
                list.render(&mut frame, &mut ui_raster)
            }
            Screen::Script => {
                // how to leave, over the first few seconds
                let hint = script_began.is_some_and(|t| t.elapsed() < EXIT_HINT);
                match shared.script.take_frame() {
                    Some(mut shapes) => {
                        // the script goes on to its next frame while this one is drawn and sent: done one
                        // after the other, a frame took the script's time and the drawing's added up
                        shared.script.shown();
                        if hint {
                            use face_core::canvas::{ink, round_rect, Align, Draw};
                            shapes.push(Draw::Poly(round_rect(113.0, 396.0, 240.0, 30.0, 15.0), ink("#000000cc")));
                            shapes.push(Draw::Text { s: "Hold left button to exit".into(), x: 233.0, y: 411.0, size: 14, bold: false, align: Align::Center, ink: ink("#d0d0d5") });
                        }
                        hinted = hint;
                        drew_script = true;
                        canvas.render(shapes, &mut frame, &mut ui_raster)
                    }
                    None if hinted && !hint => {
                        hinted = false;
                        canvas.drop_last(2, &mut frame, &mut ui_raster)
                    }
                    None => None,
                }
            }
            Screen::Face => {
                face.update(dt, angles);
                face.render(&mut frame)
            }
        };
        let t1 = t0;
        let t2 = Instant::now();
        if rows.is_some() && screen == Screen::Script {
            // a ball high up and a paddle low down are two strips, not everything between them
            for run in canvas.changed(SEND_APART) {
                if let Err(e) = display.flush(&frame, run) {
                    error!("display: {e}");
                }
            }
        } else if let Some(rows) = rows {
            if let Err(e) = display.flush(&frame, rows) {
                error!("display: {e}");
            }
        }
        let t3 = Instant::now();
        if shared.shot.wanted() {
            shared.shot.give(frame.packed());
        }
        parts[0] += t1 - t0;
        parts[1] += t2 - t1;
        parts[2] += t3 - t2;
        hud.frame(t2 - t1, t3 - t2);
        // panel starts dark; brightness follows the config once the first frame is on screen
        let _ = display.set_brightness((wants.brightness.filter(|_| screen == Screen::Script).unwrap_or(face.cfg.brightness) * 255.0) as u8);

        // frame pacing; always yield at least one tick
        let el = start.elapsed();
        stats.0 += 1;
        stats.1 += el;
        if stats.2.elapsed() > Duration::from_secs(10) {
            let ms = |d: Duration| d.as_secs_f32() * 1000.0 / stats.0 as f32;
            info!(
                "render: {:.1} ms/frame avg (update {:.1}, draw {:.1}, flush {:.1}); mic {}",
                ms(stats.1),
                ms(parts[0]),
                ms(parts[1]),
                ms(parts[2]),
                mic.as_ref().map(|m| format!("{:.1} dBFS", m.lock().unwrap().db)).unwrap_or_else(|| "off".into())
            );
            if screen == Screen::Script {
                let (frames, each) = shared.script.pace();
                info!("script: {frames} frames in that time, {each:.1} ms of its own work on each");
            }
            stats = (0, Duration::ZERO, Instant::now());
            parts = [Duration::ZERO; 3];
        }
        if screen == Screen::Script && std::mem::take(&mut drew_script) {
            // The script is working on its next frame, on this core. Going round again before it is
            // ready would take that time from it, so wait for the frame, and no less than a frame's time.
            shared.script.wait_frame(SCRIPT_WAIT.saturating_sub(el));
            let el = start.elapsed();
            if el < FRAME_TIME {
                std::thread::sleep(FRAME_TIME - el);
            }
        } else if el < FRAME_TIME && screen == Screen::Script {
            // the script's next frame is shown as soon as it is ready, not a whole frame later
            shared.script.wait_frame(FRAME_TIME - el);
        } else if el < FRAME_TIME {
            std::thread::sleep(FRAME_TIME - el);
        } else {
            FreeRtos::delay_ms(1);
        }
    }
}
