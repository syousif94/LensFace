//! The paired Mac: LensFlash on the same network, which runs shell commands for the assistant.
//!
//! The Mac decides what a command may do. One sent as read-only runs in a sandbox there that can't
//! change files or use the network; anything else is shown to the user in LensFlash and runs only
//! once they approve it. The face just asks and waits.
//!
//! Pairing: LensFlash sends its name, address and a token it made up; the face shows a code worked
//! out from the token, which LensFlash shows too, and the user presses the right button. From then
//! on the token is what the two know each other by.

use crate::state::Shared;
use anyhow::{anyhow, bail, Result};
use esp_idf_svc::http::client::{Configuration, EspHttpConnection};
use esp_idf_svc::http::Method;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

/// How long a pairing request waits for the button.
pub const PAIR_FOR: Duration = Duration::from_secs(60);
/// How long a command waits for approval on the Mac.
const APPROVE_FOR: Duration = Duration::from_secs(300);
/// Each look at a waiting command is held open by the Mac for this long.
const HOLD_SECS: u32 = 20;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Mac {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub token: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Asked {
    Waiting,
    Declined,
}

/// A Mac that asked to pair and hasn't been answered, or was turned down.
#[derive(Clone, Debug)]
pub struct Pairing {
    pub mac: Mac,
    pub code: String,
    pub since: Instant,
    pub state: Asked,
}

/// The four digits both sides show, so the user can tell the Mac asking is theirs.
pub fn code(token: &str) -> String {
    let hash = token.bytes().fold(0x811c_9dc5u32, |h, b| (h ^ b as u32).wrapping_mul(0x0100_0193));
    format!("{:04}", hash % 10_000)
}

fn valid(mac: &Mac) -> Result<()> {
    if mac.token.len() < 32 || mac.token.len() > 128 || !mac.token.bytes().all(|b| b.is_ascii_alphanumeric()) {
        bail!("the token must be 32 to 128 letters and digits");
    }
    if mac.host.parse::<std::net::Ipv4Addr>().is_err() || mac.port == 0 {
        bail!("host must be an IPv4 address and port a number");
    }
    Ok(())
}

impl Shared {
    /// The paired Mac, if there is one.
    pub fn mac(&self) -> Option<Mac> {
        self.settings.lock().unwrap().mac.clone()
    }

    /// Whether `header` is the paired Mac's `Authorization`.
    pub fn is_mac(&self, header: Option<&str>) -> bool {
        let token = header.and_then(|h| h.strip_prefix("Bearer ")).unwrap_or("");
        let mac = self.mac();
        // every byte is compared, so the time taken says nothing about where they differ
        mac.is_some_and(|m| m.token.len() == token.len() && m.token.bytes().zip(token.bytes()).fold(0, |d, (a, b)| d | (a ^ b)) == 0)
    }

    /// A Mac asks to pair: show its code and wait for the button. Returns the code.
    pub fn ask_to_pair(&self, mut mac: Mac) -> Result<String> {
        valid(&mac)?;
        mac.name = mac.name.chars().filter(|c| !c.is_control()).take(40).collect();
        if mac.name.is_empty() {
            mac.name = "a Mac".into();
        }
        let code = code(&mac.token);
        *self.pairing.lock().unwrap() = Some(Pairing { mac, code: code.clone(), since: Instant::now(), state: Asked::Waiting });
        Ok(code)
    }

    /// How the request made with `header`'s token stands: "waiting", "paired", "declined" or "none".
    pub fn pairing_state(&self, header: Option<&str>) -> &'static str {
        if self.is_mac(header) {
            return "paired";
        }
        let token = header.and_then(|h| h.strip_prefix("Bearer ")).unwrap_or("");
        match self.pairing.lock().unwrap().as_ref().filter(|p| p.mac.token == token) {
            Some(p) if p.state == Asked::Declined => "declined",
            Some(p) if p.since.elapsed() < PAIR_FOR => "waiting",
            _ => "none",
        }
    }

    /// The request still waiting for the button: the Mac's name and its code.
    pub fn pairing_asked(&self) -> Option<(String, String)> {
        let p = self.pairing.lock().unwrap();
        p.as_ref().filter(|p| p.state == Asked::Waiting && p.since.elapsed() < PAIR_FOR).map(|p| (p.mac.name.clone(), p.code.clone()))
    }

    /// The button was pressed: pair with the Mac that asked, or turn it down. Writes flash.
    pub fn answer_pairing(&self, yes: bool) -> Result<()> {
        let mut p = self.pairing.lock().unwrap();
        let Some(asked) = p.as_mut().filter(|p| p.state == Asked::Waiting) else { return Ok(()) };
        if !yes {
            asked.state = Asked::Declined;
            return Ok(());
        }
        let mac = p.take().unwrap().mac;
        self.store.save_mac(Some(&mac))?;
        self.settings.lock().unwrap().mac = Some(mac);
        Ok(())
    }

    /// The Mac's address changed. Writes flash.
    pub fn move_mac(&self, host: &str, port: u16, name: &str) -> Result<()> {
        let Some(mut mac) = self.mac() else { bail!("no Mac is paired") };
        let before = mac.clone();
        (mac.host, mac.port) = (host.to_string(), port);
        if !name.is_empty() {
            mac.name = name.chars().filter(|c| !c.is_control()).take(40).collect();
        }
        valid(&mac)?;
        if mac != before {
            self.store.save_mac(Some(&mac))?;
            self.settings.lock().unwrap().mac = Some(mac);
        }
        Ok(())
    }

    /// Forget the Mac. Writes flash.
    pub fn unpair(&self) -> Result<()> {
        self.store.save_mac(None)?;
        self.settings.lock().unwrap().mac = None;
        Ok(())
    }
}

fn call(mac: &Mac, method: Method, path: &str, body: Option<&Value>) -> Result<Value> {
    let unreachable = |e: &dyn std::fmt::Display| anyhow!("Can't reach {} ({e}). Is LensFlash running on it?", mac.name);
    let mut conn = EspHttpConnection::new(&Configuration { timeout: Some(Duration::from_secs(HOLD_SECS as u64 + 10)), ..Default::default() })?;
    let auth = format!("Bearer {}", mac.token);
    let body = body.map(serde_json::to_vec).transpose()?.unwrap_or_default();
    let len = body.len().to_string();
    let headers = [("Authorization", auth.as_str()), ("Content-Type", "application/json"), ("Content-Length", len.as_str())];
    conn.initiate_request(method, &format!("http://{}:{}{path}", mac.host, mac.port), &headers).map_err(|e| unreachable(&e))?;
    if !body.is_empty() {
        conn.write_all(&body).map_err(|e| unreachable(&e))?;
    }
    conn.initiate_response().map_err(|e| unreachable(&e))?;
    let status = conn.status();
    let mut reply = Vec::new();
    let mut buf = [0u8; 1024];
    loop {
        let n = conn.read(&mut buf).map_err(|e| unreachable(&format!("{e:?}")))?;
        if n == 0 || reply.len() > 64 * 1024 {
            break;
        }
        reply.extend_from_slice(&buf[..n]);
    }
    let v: Value = serde_json::from_slice(&reply).unwrap_or_default();
    match status {
        200 => Ok(v),
        401 => bail!("{} no longer accepts this face. Pair again in LensFlash.", mac.name),
        s => bail!("{}", v["error"].as_str().map_or(format!("The Mac answered with error {s}"), str::to_string)),
    }
}

/// Run `command` on the Mac and return what to tell the model: the exit status and output, or that
/// the user said no. `write` commands wait for the user's approval in LensFlash; `waiting` is called
/// when that wait begins, and `alive` says whether anyone still wants the answer.
pub fn run(shared: &Shared, command: &str, write: bool, reason: &str, source: &str, waiting: impl Fn(), alive: impl Fn() -> bool) -> Result<String> {
    let Some(mac) = shared.mac() else { bail!("No Mac is paired. The user pairs one in the LensFlash app on their Mac.") };
    if command.trim().is_empty() {
        bail!("the command is empty");
    }
    let mut v = call(&mac, Method::Post, "/v1/run", Some(&json!({ "command": command, "write": write, "reason": reason, "source": source })))?;
    let id = v["id"].as_str().unwrap_or("").to_string();
    let began = Instant::now();
    let mut told = false;
    loop {
        match v["status"].as_str() {
            Some("done") => {
                let output = v["output"].as_str().unwrap_or("").trim_end();
                let exit = v["exit"].as_i64().unwrap_or(-1);
                return Ok(if output.is_empty() { format!("exit status {exit}, no output") } else { format!("exit status {exit}\n{output}") });
            }
            Some("denied") => return Ok("The user declined to run this command on their Mac. Don't try it again unless they ask.".into()),
            Some("expired") => return Ok("Nobody approved the command on the Mac in time, so it didn't run.".into()),
            Some("pending") => {}
            _ => bail!("The Mac's answer made no sense"),
        }
        if !told {
            told = true;
            waiting();
        }
        if !alive() {
            bail!("stopped waiting for the Mac");
        }
        if began.elapsed() > APPROVE_FOR {
            return Ok("Nobody approved the command on the Mac in time, so it may still run if they approve it later.".into());
        }
        v = call(&mac, Method::Get, &format!("/v1/run?id={id}&wait={HOLD_SECS}"), None)?;
    }
}
