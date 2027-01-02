//! Settings in NVS flash: the face config JSON (exactly what the web page sends, merged), Wi-Fi
//! credentials, the OpenRouter key, the chosen models (chat, speech both ways and icons), and the assistant's memories, notes, timers
//! and reminders.

use anyhow::Result;
use esp_idf_svc::nvs::{EspDefaultNvsPartition, EspNvs, NvsDefault};
use face_core::memory::Memories;
use face_core::planner::Planner;
use serde::Serialize;
use std::sync::Mutex;

const NS: &str = "lensed";

#[derive(Clone, Debug, Default, Serialize)]
pub struct Models {
    pub chat: String,
    pub stt: String,
    pub tts: String,
    /// Voice for the `tts` model.
    pub voice: String,
    /// Draws the scripts' icons. Empty: scripts get no icons.
    pub image: String,
}

#[derive(Clone, Debug, Default)]
pub struct Settings {
    /// Face config as a JSON object (web keys).
    pub face: serde_json::Value,
    pub ssid: String,
    pub pass: String,
    pub or_key: String,
    /// What the user called this face; empty for the name it came with.
    pub name: String,
    pub models: Models,
    pub memories: Memories,
    pub planner: Planner,
    /// Seconds east of UTC, from the last location lookup.
    pub zone: Option<i32>,
    /// The channel the saved network was last joined on, so the next join looks there first.
    pub channel: Option<u8>,
    /// The Mac running LensFlash that this face is paired with.
    pub mac: Option<crate::mac::Mac>,
}

pub struct Store {
    nvs: Mutex<EspNvs<NvsDefault>>,
}

impl Store {
    pub fn new(part: EspDefaultNvsPartition) -> Result<Self> {
        Ok(Self { nvs: Mutex::new(EspNvs::new(part, NS, true)?) })
    }

    fn get_str(nvs: &EspNvs<NvsDefault>, key: &str) -> String {
        let len = match nvs.str_len(key) {
            Ok(Some(n)) => n,
            _ => return String::new(),
        };
        let mut buf = vec![0u8; len + 1];
        nvs.get_str(key, &mut buf).ok().flatten().map(str::to_string).unwrap_or_default()
    }

    pub fn load(&self) -> Settings {
        let nvs = self.nvs.lock().unwrap();
        let blob = |key: &str| {
            let mut buf = vec![0u8; nvs.blob_len(key).ok()??];
            nvs.get_blob(key, &mut buf).ok()?.map(<[u8]>::to_vec)
        };
        let face = blob("face").and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(serde_json::Value::Object(Default::default()));
        let memories = blob("memory").and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let planner = blob("planner").and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Settings {
            face,
            memories,
            planner,
            zone: nvs.get_i32("zone").ok().flatten(),
            channel: nvs.get_u8("chan").ok().flatten(),
            mac: blob("mac").and_then(|b| serde_json::from_slice(&b).ok()),
            ssid: Self::get_str(&nvs, "ssid"),
            pass: Self::get_str(&nvs, "pass"),
            or_key: Self::get_str(&nvs, "orkey"),
            name: Self::get_str(&nvs, "name"),
            models: Models {
                chat: Self::get_str(&nvs, "m_chat"),
                stt: Self::get_str(&nvs, "m_stt"),
                tts: Self::get_str(&nvs, "m_tts"),
                voice: Self::get_str(&nvs, "m_voice"),
                image: Self::get_str(&nvs, "m_image"),
            },
        }
    }

    pub fn save_face(&self, v: &serde_json::Value) -> Result<()> {
        let bytes = serde_json::to_vec(v)?;
        self.nvs.lock().unwrap().set_blob("face", &bytes)?;
        Ok(())
    }

    pub fn save_memories(&self, m: &Memories) -> Result<()> {
        self.nvs.lock().unwrap().set_blob("memory", &serde_json::to_vec(m)?)?;
        Ok(())
    }

    pub fn save_planner(&self, p: &Planner) -> Result<()> {
        self.nvs.lock().unwrap().set_blob("planner", &serde_json::to_vec(p)?)?;
        Ok(())
    }

    pub fn save_mac(&self, mac: Option<&crate::mac::Mac>) -> Result<()> {
        let nvs = self.nvs.lock().unwrap();
        match mac {
            Some(m) => nvs.set_blob("mac", &serde_json::to_vec(m)?)?,
            None => {
                nvs.remove("mac")?;
            }
        }
        Ok(())
    }

    pub fn save_zone(&self, secs: i32) -> Result<()> {
        Ok(self.nvs.lock().unwrap().set_i32("zone", secs)?)
    }

    /// `keep_channel`: it is the network that was already saved.
    pub fn save_wifi(&self, ssid: &str, pass: &str, keep_channel: bool) -> Result<()> {
        let nvs = self.nvs.lock().unwrap();
        nvs.set_str("ssid", ssid)?;
        nvs.set_str("pass", pass)?;
        if !keep_channel {
            nvs.remove("chan")?;
        }
        Ok(())
    }

    pub fn save_channel(&self, channel: u8) -> Result<()> {
        Ok(self.nvs.lock().unwrap().set_u8("chan", channel)?)
    }

    pub fn forget_wifi(&self) -> Result<()> {
        let nvs = self.nvs.lock().unwrap();
        nvs.remove("ssid")?;
        nvs.remove("pass")?;
        nvs.remove("chan")?;
        Ok(())
    }

    /// Empty goes back to the name the face came with.
    pub fn save_name(&self, name: &str) -> Result<()> {
        let nvs = self.nvs.lock().unwrap();
        if name.is_empty() {
            nvs.remove("name")?;
        } else {
            nvs.set_str("name", name)?;
        }
        Ok(())
    }

    pub fn save_key(&self, key: &str) -> Result<()> {
        let nvs = self.nvs.lock().unwrap();
        if key.is_empty() {
            nvs.remove("orkey")?;
        } else {
            nvs.set_str("orkey", key)?;
        }
        Ok(())
    }

    pub fn save_models(&self, m: &Models) -> Result<()> {
        let nvs = self.nvs.lock().unwrap();
        nvs.set_str("m_chat", &m.chat)?;
        nvs.set_str("m_stt", &m.stt)?;
        nvs.set_str("m_tts", &m.tts)?;
        nvs.set_str("m_voice", &m.voice)?;
        nvs.set_str("m_image", &m.image)?;
        Ok(())
    }
}
