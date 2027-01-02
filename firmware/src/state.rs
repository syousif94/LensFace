//! State shared between the render thread, the network thread and HTTP handlers.

use crate::store::{Settings, Store};
use anyhow::Result;
use face_core::{AlertIcon, FaceConfig};
use serde::Serialize;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Mutex;

/// Things the web page (or the network thread) asks the face to do.
#[derive(Debug, Clone)]
pub enum Cmd {
    Expr(String),
    Overlay(String),
    Listen(bool),
    Speak(String),
    StopSpeaking,
    Loading(String),
    /// Live transcript under the face; empty hides it.
    Caption(String),
    /// Spinner with what the assistant is doing, which may be empty; `None` hides it.
    Working(Option<String>),
    /// badge glyph, title, body, auto-dismiss seconds (None = stays until replaced)
    Alert(AlertIcon, String, String, Option<f32>),
    /// Sleep (true) or wake, as the left button does.
    Sleep(bool),
}

#[derive(Debug, Clone, Copy)]
pub enum NetCmd {
    Reconnect,
    Scan,
    /// Write the memories to flash, for threads whose stack is in PSRAM and can't.
    SaveMemories,
    /// The same for the notes, timers and reminders.
    SavePlanner,
    /// The same for the time zone.
    SaveZone,
    /// The same for the chosen models, once a voice was picked for a speech model saved without one.
    SaveModels,
    /// The link to the saved network dropped or a join failed (from the Wi-Fi driver).
    Dropped,
    /// The saved network gave the face an address.
    GotIp,
    /// The face went to sleep or woke; the radio follows.
    Power,
    /// The face was renamed, so the hotspot has to be started again under the new name.
    Renamed,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct NetStatus {
    /// The face's name, which is also what its setup hotspot is called.
    pub ap_ssid: String,
    /// What it answers to on the network, before ".local".
    pub host: String,
    /// The name it came with, `LensFace-` and the end of its address.
    #[serde(skip)]
    pub default_name: String,
    pub ap_ip: String,
    pub ap_on: bool,
    pub sta_ssid: String,
    pub sta_ip: Option<String>,
    pub connecting: bool,
    pub error: Option<String>,
}

pub struct Shared {
    pub store: Store,
    face: Mutex<serde_json::Value>,
    face_ver: AtomicU32,
    cmds: Mutex<Vec<Cmd>>,
    pub net: Mutex<NetStatus>,
    pub settings: Mutex<Settings>,
    pub net_tx: Mutex<Option<Sender<NetCmd>>>,
    /// Latest scan requested from the device's own Wi-Fi screen: (ssid, rssi, secure).
    pub scan: Mutex<Option<Vec<(String, i8, bool)>>>,
    /// The network has just set the system time, so the clock chip needs it too.
    pub time_synced: AtomicBool,
    /// In a chat, or a timer is ringing: not the moment to install an update.
    pub busy: AtomicBool,
    /// New firmware is being written, so a chat can't start.
    pub updating: AtomicBool,
    /// The speaker, for the tuning endpoints.
    #[cfg(feature = "capture")]
    pub speaker: Mutex<Option<crate::speaker::Speaker>>,
    /// The wake word was said while no chat was on; the render loop starts one.
    pub woken: AtomicBool,
    /// A chat went hands-free (the wake word started or interrupted it); the render loop buzzes once.
    pub buzz: AtomicBool,
    /// The screen is asleep, so everything that can be is switched off (see `power.rs`).
    pub asleep: AtomicBool,
    pub update: Mutex<crate::ota::Update>,
    /// The chip's address as twelve hex digits: what LensFlash knows this face by.
    pub id: String,
    /// A Mac that asked to pair and waits for the button.
    pub pairing: Mutex<Option<crate::mac::Pairing>>,
    pub script: crate::script::Runtime,
    /// A question typed in LensFlash; the render loop starts a chat with it.
    pub ask: Mutex<Option<String>>,
    pub shot: Shot,
    pub remote: Remote,
}

/// A touch or a button press sent by the paired Mac or its iPhone app: the web server leaves it
/// here, and the render loop takes it as if it came from the screen and the buttons themselves.
#[derive(Default)]
pub struct Remote {
    state: Mutex<RemoteState>,
}

#[derive(Default)]
struct RemoteState {
    button: Option<crate::input::BtnEv>,
    /// One finger's way across the screen: x, y, and the milliseconds since it came down.
    path: Vec<(u16, u16, u32)>,
    /// When the render loop first saw the path, which is when the finger came down.
    began: Option<std::time::Instant>,
}

impl Remote {
    /// The longest touch that is played, in milliseconds.
    pub const LONGEST_MS: u32 = 8000;
    pub const MOST_POINTS: usize = 64;

    pub fn press(&self, button: crate::input::BtnEv) {
        self.state.lock().unwrap().button = Some(button);
    }

    pub fn take_button(&self) -> Option<crate::input::BtnEv> {
        self.state.lock().unwrap().button.take()
    }

    /// A touch to play from its start; it replaces one still being played.
    pub fn touch(&self, path: Vec<(u16, u16, u32)>) {
        let mut s = self.state.lock().unwrap();
        s.path = path;
        s.began = None;
    }

    pub fn clear_touch(&self) {
        let mut s = self.state.lock().unwrap();
        s.path.clear();
        s.began = None;
    }

    /// Where the played finger is now: `(down, x, y)`, or `None` when no touch is being played.
    /// The finger is down the first time this is asked, however late that is, and between two
    /// points it is on the line from one to the other. The answer after the last point is the
    /// finger lifting there, and ends the touch.
    pub fn finger(&self) -> Option<(bool, u16, u16)> {
        let mut s = self.state.lock().unwrap();
        let (&(x0, y0, _), &(xn, yn, tn)) = (s.path.first()?, s.path.last()?);
        let Some(began) = s.began else {
            s.began = Some(std::time::Instant::now());
            return Some((true, x0, y0));
        };
        let at = began.elapsed().as_millis().min(u32::MAX as u128) as u32;
        if at > tn {
            s.path.clear();
            s.began = None;
            return Some((false, xn, yn));
        }
        let next = s.path.iter().position(|p| p.2 > at).unwrap_or(s.path.len() - 1);
        let (a, b) = (s.path[next.saturating_sub(1)], s.path[next]);
        let f = if b.2 > a.2 { (at.saturating_sub(a.2)) as f32 / (b.2 - a.2) as f32 } else { 1.0 };
        let mix = |from: u16, to: u16| (from as f32 + (to as f32 - from as f32) * f.clamp(0.0, 1.0)) as u16;
        Some((true, mix(a.0, b.0), mix(a.1, b.1)))
    }
}

/// A picture of the screen for LensFlash: the web server asks, the render loop takes it.
#[derive(Default)]
pub struct Shot {
    state: Mutex<(bool, Option<Vec<u8>>)>,
    taken: std::sync::Condvar,
}

impl Shot {
    /// Ask for a picture and wait for it. `None` if the render loop didn't come round in time.
    pub fn take(&self, wait: std::time::Duration) -> Option<Vec<u8>> {
        let mut s = self.state.lock().unwrap();
        s.0 = true;
        s.1 = None;
        let (mut s, _) = self.taken.wait_timeout_while(s, wait, |s| s.1.is_none()).unwrap();
        s.0 = false;
        s.1.take()
    }

    pub fn wanted(&self) -> bool {
        self.state.lock().unwrap().0
    }

    pub fn give(&self, picture: Vec<u8>) {
        let mut s = self.state.lock().unwrap();
        s.0 = false;
        s.1 = Some(picture);
        self.taken.notify_all();
    }
}

fn chip_id() -> String {
    let mut mac = [0u8; 6];
    unsafe { esp_idf_svc::sys::esp_efuse_mac_get_default(mac.as_mut_ptr()) };
    mac.iter().map(|b| format!("{b:02x}")).collect()
}

impl Shared {
    pub fn new(store: Store, settings: Settings) -> Self {
        let face = if settings.face.is_object() { settings.face.clone() } else { serde_json::json!({}) };
        Self {
            store,
            face: Mutex::new(face),
            face_ver: AtomicU32::new(1),
            cmds: Mutex::new(Vec::new()),
            net: Mutex::new(NetStatus::default()),
            settings: Mutex::new(settings),
            net_tx: Mutex::new(None),
            scan: Mutex::new(None),
            time_synced: AtomicBool::new(false),
            busy: AtomicBool::new(false),
            updating: AtomicBool::new(false),
            #[cfg(feature = "capture")]
            speaker: Mutex::new(None),
            woken: AtomicBool::new(false),
            buzz: AtomicBool::new(false),
            asleep: AtomicBool::new(false),
            update: Mutex::new(Default::default()),
            id: chip_id(),
            pairing: Mutex::new(None),
            script: Default::default(),
            ask: Mutex::new(None),
            shot: Shot::default(),
            remote: Remote::default(),
        }
    }

    pub fn face_json(&self) -> serde_json::Value {
        self.face.lock().unwrap().clone()
    }

    pub fn face_config(&self) -> FaceConfig {
        serde_json::from_value(self.face_json()).unwrap_or_default()
    }

    pub fn face_version(&self) -> u32 {
        self.face_ver.load(Ordering::Acquire)
    }

    /// Merge `patch` (an object of web-page keys) into the stored config, persist it, and bump the
    /// version so the render thread picks it up. Keys the page doesn't send are kept.
    pub fn merge_face(&self, patch: serde_json::Value) -> Result<()> {
        self.merge_face_as(patch, true)
    }

    /// The same, written to flash only if `save`: a slider being dragged in an app is shown at
    /// once and saved when the finger lifts. The next save keeps what was only shown.
    pub fn merge_face_as(&self, patch: serde_json::Value, save: bool) -> Result<()> {
        let obj = patch.as_object().ok_or_else(|| anyhow::anyhow!("config must be a JSON object"))?;
        // reject anything that can't be parsed into a FaceConfig
        let mut merged = self.face_json();
        if let Some(m) = merged.as_object_mut() {
            for (k, v) in obj {
                m.insert(k.clone(), v.clone());
            }
        }
        let _: FaceConfig = serde_json::from_value(merged.clone())?;
        if save {
            self.store.save_face(&merged)?;
        }
        *self.face.lock().unwrap() = merged;
        self.face_ver.fetch_add(1, Ordering::AcqRel);
        Ok(())
    }

    /// Put the face's name, the user's or the one it came with, where the network code reads it.
    pub fn apply_name(&self) {
        let mut name = self.settings.lock().unwrap().name.clone();
        let mut n = self.net.lock().unwrap();
        if name.is_empty() {
            name = n.default_name.clone();
        }
        n.host = face_core::mdns::host_of(&name).or_else(|| face_core::mdns::host_of(&n.default_name)).unwrap_or_else(|| "lensface".into());
        n.ap_ssid = name;
    }

    /// Call the face something else: its hotspot and its `.local` address follow. A blank name
    /// goes back to the one it came with. Returns the name and the host name it has now.
    pub fn rename(&self, name: &str) -> Result<(String, String)> {
        let name = match name.trim() {
            "" => "",
            given => face_core::mdns::face_name(given).ok_or_else(|| anyhow::anyhow!("The name must be 1 to 32 characters, with no dot in it"))?,
        };
        self.store.save_name(name)?;
        self.settings.lock().unwrap().name = name.to_string();
        self.apply_name();
        self.net_cmd(NetCmd::Renamed);
        let n = self.net.lock().unwrap();
        Ok((n.ap_ssid.clone(), n.host.clone()))
    }

    pub fn push(&self, c: Cmd) {
        self.cmds.lock().unwrap().push(c);
    }

    pub fn take_cmds(&self) -> Vec<Cmd> {
        std::mem::take(&mut *self.cmds.lock().unwrap())
    }

    pub fn reconnect(&self) {
        self.net_cmd(NetCmd::Reconnect);
    }

    pub fn net_cmd(&self, c: NetCmd) {
        if let Some(tx) = self.net_tx.lock().unwrap().as_ref() {
            let _ = tx.send(c);
        }
    }

    /// Save Wi-Fi credentials; call [`Shared::reconnect`] to join. A blank password for the saved
    /// network keeps the saved one.
    pub fn set_wifi(&self, ssid: &str, pass: &str) -> Result<()> {
        if ssid.is_empty() || ssid.len() > 32 || pass.len() > 64 {
            anyhow::bail!("SSID must be 1-32 characters and the password at most 64");
        }
        let (pass, same) = {
            let st = self.settings.lock().unwrap();
            (if pass.is_empty() && st.ssid == ssid { st.pass.clone() } else { pass.to_string() }, st.ssid == ssid)
        };
        self.store.save_wifi(ssid, &pass, same)?;
        {
            let mut st = self.settings.lock().unwrap();
            st.ssid = ssid.to_string();
            st.pass = pass;
            if !same {
                st.channel = None;
            }
        }
        Ok(())
    }
}
