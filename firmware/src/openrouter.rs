//! OpenRouter: check a key, list models by what they do, and run them.
//!
//! `GET /api/v1/models?output_modalities=…`
//! * chat → `text`          (normal text models, used via /chat/completions)
//! * stt  → `transcription` (speech-to-text models for /audio/transcriptions)
//! * tts  → `speech`        (text-to-speech models for /audio/speech)
//! * image → `image`        (image models for /images, which draw the scripts' icons)
//!
//! The catalogue can be a few MB of JSON, so the body is read into PSRAM and only `id`, `name`,
//! `context_length` and prices are kept.

use crate::mic::RATE;
use anyhow::{anyhow, bail, Result};
use esp_idf_svc::handle::RawHandle;
use esp_idf_svc::http::client::{Configuration, EspHttpConnection};
use esp_idf_svc::http::Method;
use esp_idf_svc::sys::{esp_http_client_set_timeout_ms, ESP_ERR_HTTP_EAGAIN};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

const BASE: &str = "https://openrouter.ai/api/v1";
const MAX_BODY: usize = 8 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(30);
/// OpenRouter sends keep-alives while a model works, so a longer silence means the connection died.
const STREAM_SILENCE: Duration = Duration::from_secs(45);
/// An image model can take well over a minute to answer.
const PICTURE_WAIT: Duration = Duration::from_secs(240);

// Used for whatever hasn't been picked on the setup page.
pub const DEFAULT_CHAT: &str = "anthropic/claude-haiku-5.5";
pub const DEFAULT_STT: &str = "openai/whisper-large-v3-turbo";
pub const DEFAULT_TTS: &str = "hexgrad/kokoro-82m";
pub const DEFAULT_VOICE: &str = "af_heart";

#[derive(Clone, Copy, Debug)]
pub enum Kind {
    Chat,
    Stt,
    Tts,
    Image,
}

impl Kind {
    pub fn parse(s: &str) -> Option<Kind> {
        Some(match s {
            "chat" => Kind::Chat,
            "stt" => Kind::Stt,
            "tts" => Kind::Tts,
            "image" => Kind::Image,
            _ => return None,
        })
    }
    fn modality(self) -> &'static str {
        match self {
            Kind::Chat => "text",
            Kind::Stt => "transcription",
            Kind::Tts => "speech",
            Kind::Image => "image",
        }
    }
}

#[derive(Debug, Serialize)]
pub struct ModelInfo {
    pub id: String,
    pub name: String,
    pub ctx: Option<u64>,
    /// USD per million prompt tokens, when the price is per token.
    pub in_per_m: Option<f64>,
    pub out_per_m: Option<f64>,
}

#[derive(Deserialize)]
struct RawPricing {
    prompt: Option<String>,
    completion: Option<String>,
}

#[derive(Deserialize)]
struct RawModel {
    id: String,
    name: Option<String>,
    context_length: Option<u64>,
    pricing: Option<RawPricing>,
}

#[derive(Deserialize)]
struct RawList {
    data: Vec<RawModel>,
}

fn connect() -> Result<EspHttpConnection> {
    connect_for(TIMEOUT)
}

/// A connection that waits `timeout` for each piece of the answer.
fn connect_for(timeout: Duration) -> Result<EspHttpConnection> {
    Ok(EspHttpConnection::new(&Configuration {
        crt_bundle_attach: Some(esp_idf_svc::sys::esp_crt_bundle_attach),
        timeout: Some(timeout),
        buffer_size: Some(4096),
        buffer_size_tx: Some(1024),
        ..Default::default()
    })?)
}

fn read_all(conn: &mut EspHttpConnection) -> Result<Vec<u8>> {
    let mut body = Vec::with_capacity(64 * 1024);
    let mut buf = [0u8; 2048];
    loop {
        let n = conn.read(&mut buf).map_err(|e| anyhow!("read: {e:?}"))?;
        if n == 0 {
            return Ok(body);
        }
        if body.len() + n > MAX_BODY {
            bail!("response larger than {MAX_BODY} bytes");
        }
        body.extend_from_slice(&buf[..n]);
    }
}

pub fn get(url: &str, key: &str) -> Result<(u16, Vec<u8>)> {
    let mut conn = connect()?;
    let auth = format!("Bearer {key}");
    let mut headers: Vec<(&str, &str)> = vec![
        ("Accept", "application/json"),
        ("HTTP-Referer", "https://github.com/syousif94/LensFace"),
        ("X-Title", "LensFace"),
    ];
    if !key.is_empty() {
        headers.push(("Authorization", &auth));
    }
    conn.initiate_request(Method::Get, url, &headers)?;
    conn.initiate_response()?;
    let status = conn.status();
    Ok((status, read_all(&mut conn)?))
}

/// Any web request, for scripts: the status and at most `max` bytes of the reply. A `body` that isn't
/// empty is sent as JSON.
pub fn request(method: &str, url: &str, body: &[u8], max: usize) -> Result<(u16, Vec<u8>)> {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        bail!("the address must start with http:// or https://");
    }
    let method = match method {
        "GET" => Method::Get,
        "POST" => Method::Post,
        _ => bail!("only GET and POST are supported"),
    };
    let mut conn = connect()?;
    let len = body.len().to_string();
    let mut headers = vec![("Accept", "*/*"), ("User-Agent", "LensFace")];
    if method == Method::Post {
        headers.extend([("Content-Type", "application/json"), ("Content-Length", len.as_str())]);
    }
    conn.initiate_request(method, url, &headers).map_err(|e| anyhow!("Can't reach the server ({e})"))?;
    if method == Method::Post {
        conn.write_all(body)?;
    }
    conn.initiate_response().map_err(|e| anyhow!("Can't reach the server ({e})"))?;
    let status = conn.status();
    let (mut reply, mut buf) = (Vec::new(), [0u8; 2048]);
    loop {
        let n = conn.read(&mut buf).map_err(|e| anyhow!("read: {e:?}"))?;
        if n == 0 {
            return Ok((status, reply));
        }
        if reply.len() + n > max {
            bail!("the reply is larger than {max} bytes");
        }
        reply.extend_from_slice(&buf[..n]);
    }
}

/// The body of a reply, for code that reads with `std::io`.
struct Body<'a>(&'a mut EspHttpConnection);

impl std::io::Read for Body<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(buf).map_err(|e| std::io::Error::other(format!("{e:?}")))
    }
}

/// Ask an image model for one square picture of `prompt`, and give the reply to `take` as it arrives:
/// JSON with the picture inside, which can be several megabytes. `plain` leaves out everything but
/// the model and the prompt, for a model that refuses the rest.
pub fn picture<T>(key: &str, model: &str, prompt: &str, plain: bool, take: impl FnOnce(&mut dyn std::io::Read) -> Result<T>) -> Result<T> {
    let mut body = json!({ "model": model, "prompt": prompt });
    if !plain {
        // an icon is shown small, so the cheapest picture does
        body["aspect_ratio"] = "1:1".into();
        body["quality"] = "low".into();
        body["output_format"] = "png".into();
    }
    let body = serde_json::to_vec(&body)?;
    let mut conn = connect_for(PICTURE_WAIT)?;
    let (auth, len) = (format!("Bearer {key}"), body.len().to_string());
    let headers = [
        ("Authorization", auth.as_str()),
        ("Content-Type", "application/json"),
        ("Content-Length", len.as_str()),
        ("HTTP-Referer", "https://github.com/syousif94/LensFace"),
        ("X-Title", "LensFace"),
    ];
    conn.initiate_request(Method::Post, &format!("{BASE}/images"), &headers).map_err(|e| anyhow!("Can't reach OpenRouter ({e})"))?;
    for piece in body.chunks(2048) {
        conn.write_all(piece)?;
    }
    conn.initiate_response().map_err(|e| anyhow!("Can't reach OpenRouter ({e})"))?;
    let status = conn.status();
    if status != 200 {
        return Err(ApiError::new(status, &read_all(&mut conn)?).into());
    }
    take(&mut Body(&mut conn))
}

/// A request OpenRouter answered with an error.
#[derive(Debug)]
pub struct ApiError {
    pub status: u16,
    msg: String,
}

impl ApiError {
    fn new(status: u16, body: &[u8]) -> Self {
        let v: serde_json::Value = serde_json::from_slice(body).unwrap_or_default();
        let msg = v["error"]["message"].as_str().unwrap_or("no details").to_string();
        Self { status, msg }
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self.status {
            401 => write!(f, "API key rejected"),
            402 => write!(f, "Out of OpenRouter credit"),
            s => write!(f, "Error {s}: {}", self.msg),
        }
    }
}

impl std::error::Error for ApiError {}

#[derive(Deserialize)]
struct RawTranscript {
    text: String,
}

#[derive(Deserialize)]
struct RawEvent {
    #[serde(rename = "type")]
    kind: String,
}

/// Header for `data` bytes of 16-bit mono PCM at [`RATE`].
fn wav_header(data: u32) -> Vec<u8> {
    let mut wav = Vec::with_capacity(44);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&RATE.to_le_bytes());
    wav.extend_from_slice(&(RATE * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data.to_le_bytes());
    wav
}

fn set_timeout(conn: &EspHttpConnection, t: Duration) {
    unsafe { esp_http_client_set_timeout_ms(conn.handle(), t.as_millis() as i32) };
}

/// Requests for one conversation turn, over a kept-alive connection to skip repeated TLS handshakes.
pub struct Session {
    conn: Option<EspHttpConnection>,
    auth: String,
}

impl Session {
    pub fn new(key: &str) -> Self {
        Self { conn: None, auth: format!("Bearer {key}") }
    }

    /// Connect ahead of the first request, which would otherwise wait over a second for TLS.
    pub fn warm(&mut self) -> Result<()> {
        let mut conn = connect()?;
        conn.initiate_request(Method::Get, &format!("{BASE}/key"), &[("Authorization", self.auth.as_str())])?;
        conn.initiate_response()?;
        read_all(&mut conn)?;
        self.conn = Some(conn);
        Ok(())
    }

    fn send(&mut self, path: &str, content_type: &str, parts: &[&[u8]]) -> Result<()> {
        // only put back on success: a failed connection can't be reused
        let mut conn = match self.conn.take() {
            Some(c) => c,
            None => connect()?,
        };
        let len = parts.iter().map(|p| p.len()).sum::<usize>().to_string();
        let headers = [
            ("Authorization", self.auth.as_str()),
            ("Content-Type", content_type),
            ("Content-Length", len.as_str()),
            ("HTTP-Referer", "https://github.com/syousif94/LensFace"),
            ("X-Title", "LensFace"),
        ];
        conn.initiate_request(Method::Post, &format!("{BASE}{path}"), &headers)?;
        for p in parts {
            // in small pieces: the cipher needs internal memory for each, and there is little of it
            for piece in p.chunks(2048) {
                conn.write_all(piece)?;
            }
        }
        conn.initiate_response()?;
        self.conn = Some(conn);
        Ok(())
    }

    fn post(&mut self, path: &str, content_type: &str, parts: &[&[u8]]) -> Result<&mut EspHttpConnection> {
        let reused = self.conn.is_some();
        let mut sent = self.send(path, content_type, parts);
        if sent.is_err() && reused {
            // the server may have closed the idle connection
            sent = self.send(path, content_type, parts);
        }
        sent.map_err(|e| anyhow!("Can't reach OpenRouter ({e})"))?;
        let conn = self.conn.as_mut().unwrap();
        let status = conn.status();
        if status != 200 {
            let body = read_all(conn)?;
            return Err(ApiError::new(status, &body).into());
        }
        Ok(conn)
    }

    /// Transcribe 16-bit mono PCM recorded at [`RATE`].
    pub fn transcribe(&mut self, model: &str, pcm: &[u8]) -> Result<String> {
        const B: &str = "lensface-7d1c9a52e0";
        let head = format!(
            "--{B}\r\nContent-Disposition: form-data; name=\"model\"\r\n\r\n{model}\r\n\
             --{B}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"speech.wav\"\r\nContent-Type: audio/wav\r\n\r\n"
        );
        let tail = format!("\r\n--{B}--\r\n");
        let parts = [head.as_bytes(), &wav_header(pcm.len() as u32), pcm, tail.as_bytes()];
        let conn = self.post("/audio/transcriptions", &format!("multipart/form-data; boundary={B}"), &parts)?;
        let t: RawTranscript = serde_json::from_slice(&read_all(conn)?)?;
        Ok(t.text.trim().to_string())
    }

    /// Run the model once over `input`, streaming. `tick` is called with each output item as it starts
    /// and finishes, and often with `None`; it returns false to stop, which gives `None`.
    pub fn respond(
        &mut self,
        model: &str,
        instructions: &str,
        input: &[Value],
        tools: &Value,
        mut tick: impl FnMut(Option<&Value>) -> bool,
    ) -> Result<Option<Vec<Value>>> {
        let mut body = json!({
            "model": model,
            "instructions": instructions,
            "input": input,
            "max_tool_calls": 8,
            // room for a script or a skill in one reply, and the thinking that goes before it
            "max_output_tokens": 32000,
            "reasoning": { "effort": "low" },
            "stream": true,
        });
        if tools.as_array().is_some_and(|t| !t.is_empty()) {
            body["tools"] = tools.clone();
        }
        let conn = self.post("/responses", "application/json", &[&serde_json::to_vec(&body)?])?;
        // a read only returns once its buffer is full or this runs out
        set_timeout(conn, Duration::from_millis(150));
        let (mut items, mut line, mut buf) = (Vec::<Value>::new(), Vec::new(), [0u8; 2048]);
        // why the model stopped before its reply was whole
        let mut cut: Option<String> = None;
        let mut heard = Instant::now();
        loop {
            let n = match conn.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.code().abs() == ESP_ERR_HTTP_EAGAIN as i32 && heard.elapsed() < STREAM_SILENCE => 0,
                Err(e) => {
                    self.conn = None;
                    bail!("The reply was cut off ({e})");
                }
            };
            if n > 0 {
                heard = Instant::now();
            }
            let mut live = tick(None);
            for &b in &buf[..n] {
                if b != b'\n' {
                    line.push(b);
                    continue;
                }
                let event = std::mem::take(&mut line);
                let Some(data) = event.strip_prefix(b"data: ") else { continue };
                let Ok(RawEvent { kind }) = serde_json::from_slice(data) else { continue };
                match kind.as_str() {
                    "response.output_item.added" | "response.output_item.done" => {
                        let mut v: Value = serde_json::from_slice(data)?;
                        live &= tick(Some(&v["item"]));
                        if kind.ends_with("done") {
                            items.push(v["item"].take());
                        }
                    }
                    "response.incomplete" | "response.completed" => {
                        let v: Value = serde_json::from_slice(data)?;
                        let r = &v["response"];
                        log::info!("model: {} ({}), {} output tokens, {} of them thinking", r["status"].as_str().unwrap_or("?"), r["incomplete_details"]["reason"].as_str().unwrap_or("whole"), r["usage"]["output_tokens"], r["usage"]["output_tokens_details"]["reasoning_tokens"]);
                        cut = kind.ends_with("incomplete").then(|| r["incomplete_details"]["reason"].as_str().unwrap_or("unknown").to_string());
                    }
                    "response.failed" | "error" => {
                        let v: Value = serde_json::from_slice(data)?;
                        let msg = [&v["response"]["error"]["message"], &v["error"]["message"], &v["message"]];
                        let msg = msg.into_iter().find_map(|m| m.as_str()).unwrap_or("The model failed").to_string();
                        self.conn = None;
                        bail!(msg);
                    }
                    _ => {}
                }
            }
            if !live {
                self.conn = None;
                return Ok(None);
            }
        }
        set_timeout(conn, TIMEOUT);
        let kinds: Vec<&str> = items.iter().filter_map(|i| i["type"].as_str()).collect();
        log::info!("model: sent {kinds:?}");
        // a reply that stopped short has no use: half a script, or thinking with nothing after it
        let whole = items.iter().any(|i| i["type"] == "function_call" || i["type"] == "message");
        if let Some(why) = cut.filter(|_| !whole || kinds.last() == Some(&"reasoning")) {
            bail!(if why.contains("token") { "The answer was too long for the model to finish".to_string() } else { format!("The model stopped early ({why})") });
        }
        if items.is_empty() {
            bail!("The model sent no reply");
        }
        Ok(Some(items))
    }

    /// Stream `text` as speech. `out` gets the sample rate and whole 16-bit mono samples as they
    /// arrive, and returns false to stop.
    pub fn speak(&mut self, model: &str, voice: &str, text: &str, mut out: impl FnMut(u32, &[u8]) -> bool) -> Result<()> {
        let mut body = json!({ "model": model, "input": text, "response_format": "pcm" });
        if !voice.is_empty() {
            body["voice"] = voice.into();
        }
        let conn = self.post("/audio/speech", "application/json", &[&serde_json::to_vec(&body)?])?;
        let kind = conn.header("Content-Type").unwrap_or("").to_ascii_lowercase();
        if kind.starts_with("application/json") {
            bail!("The speech model sent no audio");
        }
        let rate = pcm_rate(&kind, model);
        let mut buf = [0u8; 2048];
        let (mut held, mut total) = (0, 0);
        loop {
            let n = conn.read(&mut buf[held..]).map_err(|e| anyhow!("Speech was cut off ({e})"))?;
            if n == 0 {
                break;
            }
            total += n;
            let have = held + n;
            let whole = have & !1;
            if !out(rate, &buf[..whole]) {
                self.conn = None;
                return Ok(());
            }
            held = have - whole;
            buf[0] = buf[have - 1];
        }
        if total == 0 {
            bail!("The speech model sent no audio");
        }
        Ok(())
    }
}

/// Raw PCM carries no header: use the rate in the content type if there is one, else what the
/// provider documents (24 kHz, except HeyGen).
fn pcm_rate(content_type: &str, model: &str) -> u32 {
    let stated = content_type.split_once("rate=").and_then(|(_, r)| {
        let end = r.find(|c: char| !c.is_ascii_digit()).unwrap_or(r.len());
        r[..end].parse().ok()
    });
    match stated {
        Some(r @ 8_000..=48_000) => r,
        _ if model.starts_with("heygen/") => 44_100,
        _ => 24_000,
    }
}

/// The voices a speech model advertises; empty when it publishes none.
pub fn voices(key: &str, model: &str) -> Result<Vec<String>> {
    if model.contains("..") || !model.chars().all(|c| c.is_ascii_alphanumeric() || "/-_.:".contains(c)) {
        bail!("not a model id");
    }
    let (status, body) = get(&format!("{BASE}/audio/speech/models/{model}"), key)?;
    if status != 200 {
        return Err(ApiError::new(status, &body).into());
    }
    let v: serde_json::Value = serde_json::from_slice(&body)?;
    let speech = v["output_modalities"].as_array().and_then(|m| m.iter().find(|m| m["type"] == "speech"));
    let values = speech.and_then(|m| m["supported_parameters"]["voice"]["values"].as_array());
    Ok(values.into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect())
}

fn per_million(s: &Option<String>) -> Option<f64> {
    s.as_deref().and_then(|v| v.parse::<f64>().ok()).filter(|v| *v >= 0.0).map(|v| v * 1e6)
}

pub fn list_models(key: &str, kind: Kind) -> Result<Vec<ModelInfo>> {
    let url = format!("{BASE}/models?output_modalities={}", kind.modality());
    let (status, body) = get(&url, key)?;
    if status != 200 {
        bail!("OpenRouter returned {status}: {}", String::from_utf8_lossy(&body[..body.len().min(200)]));
    }
    let raw: RawList = serde_json::from_slice(&body)?;
    drop(body);
    let mut out: Vec<ModelInfo> = raw
        .data
        .into_iter()
        .map(|m| ModelInfo {
            name: m.name.unwrap_or_else(|| m.id.clone()),
            in_per_m: m.pricing.as_ref().and_then(|p| per_million(&p.prompt)),
            out_per_m: m.pricing.as_ref().and_then(|p| per_million(&p.completion)),
            ctx: m.context_length,
            id: m.id,
        })
        .collect();
    out.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(out)
}

#[derive(Debug, Serialize)]
pub struct KeyInfo {
    pub label: Option<String>,
    pub limit_remaining: Option<f64>,
    pub usage: Option<f64>,
    pub is_free_tier: Option<bool>,
}

#[derive(Deserialize)]
struct RawKey {
    data: RawKeyData,
}

#[derive(Deserialize)]
struct RawKeyData {
    label: Option<String>,
    limit_remaining: Option<f64>,
    usage: Option<f64>,
    is_free_tier: Option<bool>,
}

/// `GET /api/v1/key` — fails with 401 for a bad key.
pub fn check_key(key: &str) -> Result<KeyInfo> {
    let (status, body) = get(&format!("{BASE}/key"), key)?;
    if status != 200 {
        bail!("key rejected ({status})");
    }
    let k: RawKey = serde_json::from_slice(&body)?;
    Ok(KeyInfo {
        label: k.data.label,
        limit_remaining: k.data.limit_remaining,
        usage: k.data.usage,
        is_free_tier: k.data.is_free_tier,
    })
}
