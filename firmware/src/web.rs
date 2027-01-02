//! HTTP server: the setup page plus a small JSON API, and captive-portal redirects.
//!
//! | Method | Path                        | Body / query                          |
//! |--------|-----------------------------|---------------------------------------|
//! | GET    | `/`                         | setup page                            |
//! | GET    | `/api/state`                | → `{config, device}`                  |
//! | POST   | `/api/config`               | face config object (merged, saved); `?try=1` shows it without saving |
//! | POST   | `/api/name`                 | `{name}` → `{name, host}`: what the face is called, which its hotspot and its `.local` address follow; blank for the name it came with |
//! | POST   | `/api/action`               | `{expr|overlay|listen|speak|stop|alert|loading|sleep}` |
//! | GET    | `/api/scan`                 | → `[{ssid, rssi, secure}]`            |
//! | POST   | `/api/wifi`                 | `{ssid, pass}`                        |
//! | POST   | `/api/wifi/forget`          |                                       |
//! | POST   | `/api/openrouter/key`       | `{key}` (checked against /api/v1/key) |
//! | GET    | `/api/openrouter/models`    | `?kind=chat|stt|tts|image`            |
//! | POST   | `/api/openrouter/models`    | `{chat, stt, tts, voice, image}`      |
//! | GET    | `/api/openrouter/voices`    | `?model=` (a text-to-speech model)    |
//! | GET    | `/api/notes`                | → `{reminders, notes}`                |
//! | POST   | `/api/update`               | look for newer firmware and install it |
//! | POST   | `/api/reboot`               |                                       |
//!
//! For LensFlash on the Mac. `/api/pair` starts pairing; the rest need the paired Mac's token as
//! `Authorization: Bearer`:
//!
//! | Method | Path                        | Body / query                          |
//! |--------|-----------------------------|---------------------------------------|
//! | POST   | `/api/pair`                 | `{name, host, port, token}` → `{code}`; the face asks for the button |
//! | GET    | `/api/pair`                 | → `{state}`: waiting, paired, declined or none |
//! | POST   | `/api/mac/hello`            | `{host, port, name}`: where the Mac is now |
//! | POST   | `/api/unpair`               |                                       |
//! | GET    | `/api/chats`                | → `{chats: [{id, at, title, turns, bytes}]}` |
//! | GET    | `/api/chat`                 | `?id=` → `{turns: [{t, q, a, tools}]}` |
//! | POST   | `/api/chat/remove`          | `{id}`                                |
//! | GET    | `/api/skills`               | → `{skills: [{name, description, builtin, bytes}]}` |
//! | GET    | `/api/skill`                | `?name=` → `{name, description, instructions, builtin}` |
//! | POST   | `/api/skill`, `/api/skill/remove` | `{name, description, instructions}`, `{name}` |
//! | GET    | `/api/scripts`              | → `{scripts: [{name, description, bytes, icon}], running, error, log, icons: {model, drawing, error}}`; `icon` is the icon's size in bytes, 0 without one |
//! | GET    | `/api/script`               | `?name=` → `{name, description, code}` |
//! | POST   | `/api/script`               | `{name, description, code}`; 400 with the mistake if it doesn't compile |
//! | POST   | `/api/script/run`, `/stop`, `/remove` | `{name}`                    |
//! | GET    | `/api/script/icon`          | `?name=` → the icon, a 96 by 96 PNG; 404 without one |
//! | POST   | `/api/script/icon`          | `{name, text}`: draw a new icon, of `text` if it isn't empty; 400 when no image model is chosen |
//! | GET    | `/api/screen`               | the screen now, packed (`Frame::packed`); 409 while asleep |
//! | POST   | `/api/ask`                  | `{text}`: a typed question; 409 while busy |
//! | POST   | `/api/input`                | `{button}`: `left`, `right` or `hold` (the left one held); or `{touch: [[x, y, ms], …]}`, one finger's way across the screen, played as it was made |
//! | GET    | `/api/log`                  | the last log lines, as text           |
//! | POST   | `/api/firmware`             | an app image: installed, then a restart |

use crate::library;
use crate::net::{self, AP_IP};
use crate::openrouter::{self, Kind};
use crate::state::{Cmd, Shared};
use crate::store::Models;
use anyhow::{bail, Result};
use esp_idf_svc::http::server::{Configuration, EspHttpConnection, EspHttpServer, Request};
use esp_idf_svc::http::Method;
use esp_idf_svc::io::Write;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

static INDEX_HTML: &str = include_str!("../web/index.html");
/// The wake word tuner the page runs (`scripts/build-tune.sh`) and what it trains against (`wake/bundle.py`).
static TUNE_WASM: &[u8] = include_bytes!("../web/lens-tune.wasm");
static TUNE_BUNDLE: &[u8] = include_bytes!("../web/lens-bundle.bin.gz");

type Req<'a, 'b> = Request<&'a mut EspHttpConnection<'b>>;

fn read_body(req: &mut Req, max: usize) -> Result<Vec<u8>> {
    let len: usize = req.header("Content-Length").and_then(|v| v.trim().parse().ok()).unwrap_or(0);
    if len > max {
        bail!("body too large ({len} bytes)");
    }
    let mut buf = vec![0u8; len];
    let mut off = 0;
    while off < len {
        let n = req.read(&mut buf[off..])?;
        if n == 0 {
            break;
        }
        off += n;
    }
    buf.truncate(off);
    Ok(buf)
}

fn read_json<T: for<'de> Deserialize<'de>>(req: &mut Req) -> Result<T> {
    let body = read_body(req, 32 * 1024)?;
    Ok(serde_json::from_slice(&body)?)
}

/// As [`read_json`], with room for a script.
fn read_long<T: for<'de> Deserialize<'de>>(req: &mut Req) -> Result<T> {
    let body = read_body(req, 2 * lens_script::MAX_CODE + 4096)?;
    Ok(serde_json::from_slice(&body)?)
}

/// `%41` and `+` as the characters they stand for.
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() {
        let hex = |j: usize| b.get(j).and_then(|c| (*c as char).to_digit(16));
        match (b[i], hex(i + 1), hex(i + 2)) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 2;
            }
            (b'+', ..) => out.push(b' '),
            (c, ..) => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Named {
    name: String,
    id: String,
    description: String,
    instructions: String,
    code: String,
    text: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Hello {
    name: String,
    host: String,
    port: u16,
    token: String,
}

fn send_json<T: Serialize>(req: Req, status: u16, v: &T) -> Result<()> {
    let body = serde_json::to_vec(v)?;
    let mut resp = req.into_response(
        status,
        None,
        &[("Content-Type", "application/json"), ("Cache-Control", "no-store")],
    )?;
    resp.write_all(&body)?;
    Ok(())
}

fn ok(req: Req) -> Result<()> {
    send_json(req, 200, &json!({ "ok": true }))
}

fn fail(req: Req, status: u16, msg: impl core::fmt::Display) -> Result<()> {
    send_json(req, status, &json!({ "ok": false, "error": msg.to_string() }))
}

fn query<'a>(uri: &'a str, key: &str) -> Option<&'a str> {
    uri.split_once('?')?.1.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        (k == key).then_some(v)
    })
}

fn key_hint(key: &str) -> Option<String> {
    if key.len() < 8 {
        return None;
    }
    Some(format!("{}...{}", &key[..6], &key[key.len() - 4..]))
}

/// Redirect captive-portal probes (and any unknown page) to the setup page on the hotspot.
fn redirect(req: Req) -> Result<()> {
    let host = req.header("Host").unwrap_or("").to_string();
    let ap = AP_IP.to_string();
    let to = if host.is_empty() || host == ap { "/".to_string() } else { format!("http://{ap}/") };
    req.into_response(302, Some("Found"), &[("Location", to.as_str()), ("Cache-Control", "no-store")])?;
    Ok(())
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Action {
    expr: Option<String>,
    overlay: Option<String>,
    listen: Option<bool>,
    speak: Option<String>,
    stop: Option<bool>,
    alert: Option<AlertBody>,
    loading: Option<String>,
    sleep: Option<bool>,
}

/// A button press or a touch sent to `/api/input`.
#[derive(Deserialize, Default)]
#[serde(default)]
struct Input {
    button: String,
    /// x, y and the milliseconds since the finger came down (not f32: see face_core::config::de_f32)
    touch: Vec<(f64, f64, f64)>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct AlertBody {
    title: String,
    body: String,
    secs: Option<f64>, // not f32: see face_core::config::de_f32
}

#[derive(Deserialize)]
struct WifiBody {
    ssid: String,
    #[serde(default)]
    pass: String,
}

#[derive(Deserialize)]
struct KeyBody {
    key: String,
}

#[derive(Deserialize)]
struct ModelsBody {
    #[serde(default)]
    chat: String,
    #[serde(default)]
    stt: String,
    #[serde(default)]
    tts: String,
    #[serde(default)]
    voice: String,
    #[serde(default)]
    image: String,
}

pub fn start(shared: Arc<Shared>, wifi: Arc<Mutex<net::Wifi>>) -> Result<EspHttpServer<'static>> {
    let mut server = EspHttpServer::new(&Configuration {
        stack_size: 20 * 1024, // TLS + JSON parsing happen inside handlers
        max_uri_handlers: 64,
        max_open_sockets: 7,
        uri_match_wildcard: true,
        lru_purge_enable: true,
        ..Default::default()
    })?;

    for (path, page) in [("/", INDEX_HTML), ("/index.html", INDEX_HTML)] {
        server.fn_handler(path, Method::Get, move |req| -> Result<()> {
            let mut resp = req.into_response(
                200,
                None,
                &[("Content-Type", "text/html; charset=utf-8"), ("Cache-Control", "no-store")],
            )?;
            resp.write_all(page.as_bytes())?;
            Ok(())
        })?;
    }

    // What the page needs to tune the wake word: the tuner, what it trains against, and the network.
    let files: [(&str, &[u8], &str, &str); 3] = [
        ("/lens-tune.wasm", TUNE_WASM, "application/wasm", "identity"),
        ("/lens-bundle.bin", TUNE_BUNDLE, "application/octet-stream", "gzip"),
        ("/api/wake/model", face_core::wake::MODEL, "application/octet-stream", "identity"),
    ];
    for (path, bytes, kind, coding) in files {
        server.fn_handler(path, Method::Get, move |req| -> Result<()> {
            let mut resp = req.into_response(200, None, &[("Content-Type", kind), ("Content-Encoding", coding), ("Cache-Control", "no-store")])?;
            for part in bytes.chunks(8192) {
                resp.write_all(part)?;
            }
            Ok(())
        })?;
    }

    // GET /api/teach/record?secs=N -> what the microphone hears for N seconds (20 at most), 16-bit mono
    // at 16 kHz, for the page to tune the wake word on. The face buzzes and says on its screen that it
    // is recording.
    let s = shared.clone();
    server.fn_handler("/api/teach/record", Method::Get, move |req| -> Result<()> {
        let secs = query(req.uri(), "secs").and_then(|v| v.parse().ok()).unwrap_or(10u32).clamp(1, crate::mic::teach::MAX_SECS);
        s.buzz.store(true, std::sync::atomic::Ordering::Release);
        s.push(Cmd::Alert(face_core::AlertIcon::Bang, "Recording".into(), "for the setup page".into(), Some(secs as f32)));
        match crate::mic::teach::record(secs) {
            Some(pcm) => {
                let bytes: Vec<u8> = pcm.iter().flat_map(|s| s.to_le_bytes()).collect();
                let mut resp = req.into_response(200, None, &[("Content-Type", "application/octet-stream"), ("Cache-Control", "no-store")])?;
                for part in bytes.chunks(8192) {
                    resp.write_all(part)?;
                }
                Ok(())
            }
            None => fail(req, 409, "The microphone is busy or off. Wake the face and try again."),
        }
    })?;

    // POST /api/wake/tail: the network's last two layers as the page tuned them; an empty body goes
    // back to the network as shipped.
    server.fn_handler("/api/wake/tail", Method::Post, |mut req| -> Result<()> {
        let body = match read_body(&mut req, 64 * 1024) {
            Ok(b) => b,
            Err(e) => return fail(req, 400, e),
        };
        match crate::tuned::save((!body.is_empty()).then_some(&body[..])) {
            Ok(()) => {
                crate::mic::reload_wake();
                ok(req)
            }
            Err(e) => fail(req, 400, e),
        }
    })?;

    let s = shared.clone();
    server.fn_handler("/api/state", Method::Get, move |req| -> Result<()> {
        let net = s.net.lock().unwrap().clone();
        let (key, models) = {
            let st = s.settings.lock().unwrap();
            (st.or_key.clone(), st.models.clone())
        };
        let free = unsafe { esp_idf_svc::sys::esp_get_free_heap_size() };
        send_json(
            req,
            200,
            &json!({
                "config": s.face_json(),
                "device": {
                    "net": net,
                    "has_key": !key.is_empty(),
                    "key_hint": key_hint(&key),
                    "models": models,
                    "version": env!("CARGO_PKG_VERSION"),
                    "update": s.update.lock().unwrap().clone(),
                    "free_heap": free,
                    "power": crate::power::report(),
                    "wake_tuned": crate::tuned::tuned(),
                    "id": s.id,
                    "name": net.ap_ssid,
                    "host": format!("{}.local", net.host),
                    "mac": { "paired": s.mac().is_some(), "name": s.mac().map(|m| m.name) },
                }
            }),
        )
    })?;

    let s = shared.clone();
    server.fn_handler("/api/config", Method::Post, move |mut req| -> Result<()> {
        let v: serde_json::Value = match read_json(&mut req) {
            Ok(v) => v,
            Err(e) => return fail(req, 400, e),
        };
        let save = query(req.uri(), "try").is_none();
        match s.merge_face_as(v, save) {
            Ok(()) => ok(req),
            Err(e) => fail(req, 400, e),
        }
    })?;

    let s = shared.clone();
    server.fn_handler("/api/name", Method::Post, move |mut req| -> Result<()> {
        let b: Named = match read_json(&mut req) {
            Ok(b) => b,
            Err(e) => return fail(req, 400, e),
        };
        match s.rename(&b.name) {
            Ok((name, host)) => send_json(req, 200, &json!({ "ok": true, "name": name, "host": format!("{host}.local") })),
            Err(e) => fail(req, 400, e),
        }
    })?;

    let s = shared.clone();
    server.fn_handler("/api/action", Method::Post, move |mut req| -> Result<()> {
        let a: Action = match read_json(&mut req) {
            Ok(a) => a,
            Err(e) => return fail(req, 400, e),
        };
        if let Some(e) = a.expr {
            s.push(Cmd::Expr(e));
        }
        if let Some(o) = a.overlay {
            s.push(Cmd::Overlay(o));
        }
        if let Some(l) = a.listen {
            s.push(Cmd::Listen(l));
        }
        if let Some(t) = a.speak {
            s.push(Cmd::Speak(t));
        }
        if a.stop == Some(true) {
            s.push(Cmd::StopSpeaking);
        }
        if let Some(t) = a.loading {
            s.push(Cmd::Loading(t));
        }
        if let Some(on) = a.sleep {
            s.push(Cmd::Sleep(on));
        }
        if let Some(al) = a.alert {
            s.push(Cmd::Alert(face_core::AlertIcon::Bang, al.title, al.body, al.secs.map(|s| s as f32)));
        }
        ok(req)
    })?;

    #[cfg(feature = "capture")]
    {
        // GET /api/debug/record?secs=N -> raw 16-bit samples, three signals side by side (see mic::capture)
        server.fn_handler("/api/debug/record", Method::Get, |req| -> Result<()> {
            let secs = req.uri().split("secs=").nth(1).and_then(|v| v.parse().ok()).unwrap_or(5);
            let pcm = crate::mic::capture::record(secs);
            let bytes: Vec<u8> = pcm.iter().flat_map(|s| s.to_le_bytes()).collect();
            let mut resp = req.into_response(200, None, &[("Content-Type", "application/octet-stream")])?;
            for part in bytes.chunks(8192) {
                resp.write_all(part)?;
            }
            Ok(())
        })?;
        // POST /api/debug/hear: raw 16-bit 16 kHz mono, added to what the microphone hears
        let w = shared.clone();
        server.fn_handler("/api/debug/hear", Method::Post, move |mut req| -> Result<()> {
            if req.uri().contains("wake") {
                w.woken.store(true, std::sync::atomic::Ordering::Release);
            }
            let body = read_body(&mut req, 2 * 1024 * 1024)?;
            let pcm: Vec<i16> = body.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
            crate::mic::capture::say(&pcm);
            ok(req)
        })?;
        // POST /api/debug/play: raw 16-bit 16 kHz mono, up to a minute, through the speaker
        let s = shared.clone();
        server.fn_handler("/api/debug/play", Method::Post, move |mut req| -> Result<()> {
            let body = read_body(&mut req, 2 * 1024 * 1024)?;
            let pcm: Vec<i16> = body.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
            let speaker = s.speaker.lock().unwrap().clone();
            if let Some(sp) = speaker {
                sp.begin();
                sp.push(&pcm);
                sp.finish();
            }
            ok(req)
        })?;
    }

    let w = wifi.clone();
    server.fn_handler("/api/scan", Method::Get, move |req| -> Result<()> {
        match net::scan(&w) {
            Ok(list) => {
                let v: Vec<_> = list.into_iter().map(|(ssid, rssi, secure)| json!({"ssid": ssid, "rssi": rssi, "secure": secure})).collect();
                send_json(req, 200, &v)
            }
            Err(e) => fail(req, 500, e),
        }
    })?;

    let s = shared.clone();
    server.fn_handler("/api/wifi", Method::Post, move |mut req| -> Result<()> {
        let b: WifiBody = match read_json(&mut req) {
            Ok(b) => b,
            Err(e) => return fail(req, 400, e),
        };
        if let Err(e) = s.set_wifi(&b.ssid, &b.pass) {
            return fail(req, 400, e);
        }
        ok(req)?;
        s.reconnect();
        Ok(())
    })?;

    let s = shared.clone();
    server.fn_handler("/api/wifi/forget", Method::Post, move |req| -> Result<()> {
        s.store.forget_wifi()?;
        {
            let mut st = s.settings.lock().unwrap();
            st.ssid.clear();
            st.pass.clear();
        }
        ok(req)?;
        s.reconnect();
        Ok(())
    })?;

    let s = shared.clone();
    server.fn_handler("/api/openrouter/key", Method::Post, move |mut req| -> Result<()> {
        let b: KeyBody = match read_json(&mut req) {
            Ok(b) => b,
            Err(e) => return fail(req, 400, e),
        };
        let key = b.key.trim().to_string();
        if key.is_empty() {
            s.store.save_key("")?;
            s.settings.lock().unwrap().or_key.clear();
            return ok(req);
        }
        if s.net.lock().unwrap().sta_ip.is_none() {
            return fail(req, 409, "Connect the face to Wi-Fi first, so it can reach OpenRouter");
        }
        match openrouter::check_key(&key) {
            Ok(info) => {
                s.store.save_key(&key)?;
                s.settings.lock().unwrap().or_key = key.clone();
                send_json(req, 200, &json!({"ok": true, "info": info, "key_hint": key_hint(&key)}))
            }
            Err(e) => fail(req, 400, e),
        }
    })?;

    let s = shared.clone();
    server.fn_handler("/api/openrouter/models", Method::Get, move |req| -> Result<()> {
        let kind = match query(req.uri(), "kind").and_then(Kind::parse) {
            Some(k) => k,
            None => return fail(req, 400, "kind must be chat, stt, tts or image"),
        };
        if s.net.lock().unwrap().sta_ip.is_none() {
            return fail(req, 409, "Connect the face to Wi-Fi first, so it can reach OpenRouter");
        }
        let key = s.settings.lock().unwrap().or_key.clone();
        match openrouter::list_models(&key, kind) {
            Ok(models) => send_json(req, 200, &json!({"ok": true, "models": models})),
            Err(e) => fail(req, 502, e),
        }
    })?;

    let s = shared.clone();
    server.fn_handler("/api/openrouter/models", Method::Post, move |mut req| -> Result<()> {
        let b: ModelsBody = match read_json(&mut req) {
            Ok(b) => b,
            Err(e) => return fail(req, 400, e),
        };
        let m = Models { chat: b.chat, stt: b.stt, tts: b.tts, voice: b.voice, image: b.image };
        s.store.save_models(&m)?;
        s.settings.lock().unwrap().models = m;
        ok(req)
    })?;

    let s = shared.clone();
    server.fn_handler("/api/openrouter/voices", Method::Get, move |req| -> Result<()> {
        let Some(model) = query(req.uri(), "model").map(str::to_string) else {
            return fail(req, 400, "model is missing");
        };
        if s.net.lock().unwrap().sta_ip.is_none() {
            return fail(req, 409, "Connect the face to Wi-Fi first, so it can reach OpenRouter");
        }
        let key = s.settings.lock().unwrap().or_key.clone();
        match openrouter::voices(&key, &model) {
            Ok(v) => send_json(req, 200, &json!({"ok": true, "voices": v})),
            Err(e) => fail(req, 502, e),
        }
    })?;

    let s = shared.clone();
    server.fn_handler("/api/notes", Method::Get, move |req| -> Result<()> {
        let listing = s.settings.lock().unwrap().planner.listing();
        send_json(req, 200, &listing)
    })?;

    let s = shared.clone();
    server.fn_handler("/api/update", Method::Post, move |req| -> Result<()> {
        if s.net.lock().unwrap().sta_ip.is_none() {
            return fail(req, 409, "Connect the face to Wi-Fi first, so it can reach GitHub");
        }
        if s.busy.load(std::sync::atomic::Ordering::Acquire) {
            return fail(req, 409, "The face is busy; try again when the chat or timer is over");
        }
        match crate::ota::start(&s) {
            Ok(()) => ok(req),
            Err(e) => fail(req, 409, e),
        }
    })?;

    server.fn_handler("/api/reboot", Method::Post, |req| -> Result<()> {
        ok(req)?;
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(500));
            unsafe { esp_idf_svc::sys::esp_restart() };
        });
        Ok(())
    })?;

    // --- LensFlash on the Mac
    let s = shared.clone();
    server.fn_handler("/api/pair", Method::Post, move |mut req| -> Result<()> {
        let h: Hello = match read_json(&mut req) {
            Ok(h) => h,
            Err(e) => return fail(req, 400, e),
        };
        match s.ask_to_pair(crate::mac::Mac { name: h.name, host: h.host, port: h.port, token: h.token }) {
            Ok(code) => send_json(req, 200, &json!({ "ok": true, "code": code })),
            Err(e) => fail(req, 400, e),
        }
    })?;
    let s = shared.clone();
    server.fn_handler("/api/pair", Method::Get, move |req| -> Result<()> {
        let state = s.pairing_state(req.header("Authorization"));
        send_json(req, 200, &json!({ "ok": true, "state": state }))
    })?;

    // Everything below is for the paired Mac only: `$body` runs once its token was shown.
    macro_rules! for_mac {
        ($path:expr, $method:expr, |$s:ident, $req:ident| $body:expr) => {{
            let $s = shared.clone();
            server.fn_handler($path, $method, move |#[allow(unused_mut)] mut $req| -> Result<()> {
                if !$s.is_mac($req.header("Authorization")) {
                    return fail($req, 403, "Pair this face in LensFlash first");
                }
                $body
            })?;
        }};
    }
    /// Answer with `{ok: true}` or the error.
    fn told(req: Req, done: Result<impl Sized>) -> Result<()> {
        match done {
            Ok(_) => ok(req),
            Err(e) => fail(req, 400, e),
        }
    }

    for_mac!("/api/mac/hello", Method::Post, |s, req| {
        let h: Hello = match read_json(&mut req) {
            Ok(h) => h,
            Err(e) => return fail(req, 400, e),
        };
        told(req, s.move_mac(&h.host, h.port, &h.name))
    });
    for_mac!("/api/unpair", Method::Post, |s, req| told(req, s.unpair()));

    for_mac!("/api/chats", Method::Get, |_s, req| send_json(req, 200, &json!({ "ok": true, "chats": library::chats() })));
    for_mac!("/api/chat", Method::Get, |_s, req| {
        let id = query(req.uri(), "id").and_then(|v| v.parse::<i64>().ok());
        match id.and_then(|id| library::chat(id).map(|turns| (id, turns))) {
            Some((id, turns)) => send_json(req, 200, &json!({ "ok": true, "id": id.to_string(), "turns": turns })),
            None => fail(req, 404, "There is no such chat"),
        }
    });
    for_mac!("/api/chat/remove", Method::Post, |_s, req| {
        let b: Named = match read_json(&mut req) {
            Ok(b) => b,
            Err(e) => return fail(req, 400, e),
        };
        told(req, b.id.parse::<i64>().map_err(anyhow::Error::from).and_then(library::remove_chat))
    });

    for_mac!("/api/skills", Method::Get, |_s, req| {
        let sizes = crate::disk::list("skills");
        let skills: Vec<_> = library::skills()
            .into_iter()
            .map(|(name, description, builtin)| {
                let bytes = sizes.iter().find(|f| f.0.strip_suffix(".json") == Some(name.as_str())).map_or(0, |f| f.1);
                json!({ "name": name, "description": description, "builtin": builtin, "bytes": bytes })
            })
            .collect();
        send_json(req, 200, &json!({ "ok": true, "skills": skills }))
    });
    for_mac!("/api/skill", Method::Get, |_s, req| {
        let name = query(req.uri(), "name").map(unescape).unwrap_or_default();
        match library::skill(&name) {
            Ok(k) => send_json(req, 200, &json!({ "ok": true, "name": name, "description": k.description, "instructions": k.instructions, "builtin": library::built_in(&name) })),
            Err(e) => fail(req, 404, e),
        }
    });
    for_mac!("/api/skill", Method::Post, |_s, req| {
        let b: Named = match read_long(&mut req) {
            Ok(b) => b,
            Err(e) => return fail(req, 400, e),
        };
        told(req, library::save_skill(&b.name, &b.description, &b.instructions))
    });
    for_mac!("/api/skill/remove", Method::Post, |_s, req| {
        let b: Named = match read_json(&mut req) {
            Ok(b) => b,
            Err(e) => return fail(req, 400, e),
        };
        told(req, library::remove_skill(&b.name))
    });

    for_mac!("/api/scripts", Method::Get, |s, req| {
        let (sizes, icons) = (crate::disk::list("scripts"), library::icons());
        let scripts: Vec<_> = library::catalog()
            .scripts
            .into_iter()
            .map(|(name, description)| {
                let bytes = sizes.iter().find(|f| f.0.strip_suffix(".json") == Some(name.as_str())).map_or(0, |f| f.1);
                // the size stands for the picture: a new icon is all but sure to have another
                let icon = icons.iter().find(|i| i.0 == name).map_or(0, |i| i.1);
                json!({ "name": name, "description": description, "bytes": bytes, "icon": icon })
            })
            .collect();
        let mut v = s.script.report();
        v["ok"] = true.into();
        v["scripts"] = scripts.into();
        v["icons"] = crate::icons::report(&s);
        send_json(req, 200, &v)
    });
    for_mac!("/api/script", Method::Get, |_s, req| {
        let name = query(req.uri(), "name").map(unescape).unwrap_or_default();
        match library::script(&name) {
            Ok(k) => send_json(req, 200, &json!({ "ok": true, "name": name, "description": k.description, "code": k.code })),
            Err(e) => fail(req, 404, e),
        }
    });
    for_mac!("/api/script", Method::Post, |s, req| {
        let b: Named = match read_long(&mut req) {
            Ok(b) => b,
            Err(e) => return fail(req, 400, e),
        };
        if let Err(e) = crate::script::check(&b.code) {
            return fail(req, 400, e);
        }
        let saved = library::save_script(&b.name, &b.description, &b.code);
        if let Ok(name) = &saved {
            // a script written on the Mac gets an icon too
            crate::icons::after_save(&s, name, &b.description, "");
        }
        told(req, saved)
    });
    for_mac!("/api/script/icon", Method::Get, |_s, req| {
        let name = query(req.uri(), "name").map(unescape).unwrap_or_default();
        match library::icon(&name) {
            Some(png) => {
                let mut resp = req.into_response(200, None, &[("Content-Type", "image/png"), ("Cache-Control", "no-store")])?;
                for part in png.chunks(8192) {
                    resp.write_all(part)?;
                }
                Ok(())
            }
            None => fail(req, 404, "That script has no icon"),
        }
    });
    for_mac!("/api/script/icon", Method::Post, |s, req| {
        let b: Named = match read_json(&mut req) {
            Ok(b) => b,
            Err(e) => return fail(req, 400, e),
        };
        let found = library::script(&b.name).and_then(|kept| Ok((library::name_of(&b.name)?, kept)));
        match found {
            Ok(_) if !crate::icons::on(&s) => fail(req, 400, "Choose an image model under Models on the face's setup page first"),
            Ok((name, kept)) => {
                crate::icons::draw(&name, &kept.description, &b.text);
                ok(req)
            }
            Err(e) => fail(req, 404, e),
        }
    });
    for_mac!("/api/script/run", Method::Post, |s, req| {
        let b: Named = match read_json(&mut req) {
            Ok(b) => b,
            Err(e) => return fail(req, 400, e),
        };
        let found = library::script(&b.name).and_then(|_| library::name_of(&b.name));
        told(req, found.map(|name| s.script.want(&name)))
    });
    for_mac!("/api/script/stop", Method::Post, |s, req| {
        s.script.stop();
        ok(req)
    });
    for_mac!("/api/script/remove", Method::Post, |_s, req| {
        let b: Named = match read_json(&mut req) {
            Ok(b) => b,
            Err(e) => return fail(req, 400, e),
        };
        told(req, library::remove_script(&b.name))
    });

    // what is on the screen now, for LensFlash's preview
    for_mac!("/api/screen", Method::Get, |s, req| {
        if s.asleep.load(Ordering::Acquire) {
            return fail(req, 409, "asleep");
        }
        let Some(picture) = s.shot.take(std::time::Duration::from_millis(1500)) else {
            return fail(req, 503, "The screen is busy");
        };
        let mut resp = req.into_response(200, None, &[("Content-Type", "application/octet-stream"), ("Cache-Control", "no-store")])?;
        for part in picture.chunks(8192) {
            resp.write_all(part)?;
        }
        Ok(())
    });
    for_mac!("/api/ask", Method::Post, |s, req| {
        let b: Named = match read_json(&mut req) {
            Ok(b) => b,
            Err(e) => return fail(req, 400, e),
        };
        let text = b.text.trim();
        if text.is_empty() || text.len() > 4000 {
            return fail(req, 400, "The question must be 1 to 4000 characters");
        }
        if s.busy.load(Ordering::Acquire) || s.script.active() || s.updating.load(Ordering::Acquire) {
            return fail(req, 409, "busy");
        }
        *s.ask.lock().unwrap() = Some(text.to_string());
        ok(req)
    });
    // a button pressed or the screen touched from LensFlash or the iPhone app
    for_mac!("/api/input", Method::Post, |s, req| {
        let b: Input = match read_json(&mut req) {
            Ok(b) => b,
            Err(e) => return fail(req, 400, e),
        };
        let button = match b.button.as_str() {
            "" => None,
            "left" => Some(crate::input::BtnEv::ClickA),
            "right" => Some(crate::input::BtnEv::ClickB),
            "hold" => Some(crate::input::BtnEv::HoldA),
            _ => return fail(req, 400, "The button is left, right or hold"),
        };
        if b.touch.len() > crate::state::Remote::MOST_POINTS {
            return fail(req, 400, "A touch is at most 64 points");
        }
        if let Some(button) = button {
            s.remote.press(button);
        }
        if !b.touch.is_empty() {
            // on the screen, in order, and no longer than a touch may be
            let side = (crate::display::W.min(crate::display::H) - 1) as f64;
            let mut last = 0u32;
            let path = b.touch.iter().map(|&(x, y, ms)| {
                last = last.max(ms.clamp(0.0, crate::state::Remote::LONGEST_MS as f64) as u32);
                (x.clamp(0.0, side) as u16, y.clamp(0.0, side) as u16, last)
            });
            s.remote.touch(path.collect());
        }
        ok(req)
    });
    // firmware sent by the paired Mac: written to the other app slot, then a restart into it
    for_mac!("/api/firmware", Method::Post, |s, req| {
        let size: usize = req.header("Content-Length").and_then(|v| v.trim().parse().ok()).unwrap_or(0);
        match crate::ota::receive(&s, size, |buf| Ok(req.read(buf)?)) {
            Ok(()) => {
                ok(req)?;
                std::thread::spawn(|| {
                    std::thread::sleep(std::time::Duration::from_millis(800));
                    unsafe { esp_idf_svc::sys::esp_restart() };
                });
                Ok(())
            }
            Err(e) => fail(req, 400, e),
        }
    });
    for_mac!("/api/log", Method::Get, |_s, req| {
        let mut resp = req.into_response(200, None, &[("Content-Type", "text/plain; charset=utf-8"), ("Cache-Control", "no-store")])?;
        resp.write_all(&crate::logs::recent())?;
        Ok(())
    });

    // Captive-portal probes from Android, iOS/macOS, Windows, Firefox — then everything else.
    for path in [
        "/generate_204",
        "/gen_204",
        "/hotspot-detect.html",
        "/library/test/success.html",
        "/ncsi.txt",
        "/connecttest.txt",
        "/redirect",
        "/canonical.html",
        "/success.txt",
        "/*",
    ] {
        server.fn_handler(path, Method::Get, redirect)?;
    }

    Ok(server)
}
