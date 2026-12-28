//! Voice assistant: transcribes while you talk, asks the chat model, speaks its reply, then listens for
//! the next question until the chat is ended.
//!
//! OpenRouter's transcription endpoint takes whole clips, so the live transcript comes from sending
//! the current stretch of speech again as it grows. Stretches are closed at a pause every few seconds,
//! which keeps the uploads short.

use crate::agent::{self, Place};
use crate::mic::RATE;
use crate::openrouter::{self, ApiError, Session};
use crate::rtc::now;
use crate::speaker::Speaker;
use crate::state::{Cmd, NetCmd, Shared};
use crate::store::Models;
use anyhow::{bail, Result};
use face_core::audio::{quiet_cut, Resampler, Talk};
use face_core::text::speakable;
use log::{info, warn};
use serde_json::{json, Value};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const SEC: usize = RATE as usize * 2;
/// New audio needed before transcribing again.
const STEP: usize = SEC * 4 / 5;
/// Less speech than this can't hold a word.
const MIN_SPEECH: usize = SEC / 5;
/// A stretch longer than this is closed at its quietest point.
const CUT_AFTER: usize = SEC * 8;
const CUT_MAX: usize = SEC * 12;
/// Audio held while a request is in flight; more is dropped.
const INBOX: usize = SEC * 15;
/// Requests per question, each of which may call tools.
const ROUNDS: usize = 6;
/// Messages of the current chat sent along with each question.
const HISTORY: usize = 24;
const LOCATE_EVERY: Duration = Duration::from_secs(6 * 3600);
const LOCATE_RETRY: Duration = Duration::from_secs(300);

#[derive(Default)]
struct Inbox {
    /// Changes when listening is started or cut short by a button, so older work stops.
    turn: u32,
    busy: bool,
    /// The question is complete; the microphone is ignored.
    ended: bool,
    /// A new chat, not a continued one.
    fresh: bool,
    pcm: Vec<u8>,
}

/// Last location lookup: the local address it was made from, when, and the result.
type Located = Option<(String, Instant, Option<Place>)>;

#[derive(Clone)]
pub struct Voice {
    inbox: Arc<(Mutex<Inbox>, Condvar)>,
    shared: Arc<Shared>,
    pub speaker: Speaker,
}

pub fn start(shared: Arc<Shared>, speaker: Speaker) -> Result<Voice> {
    let voice = Voice { inbox: Default::default(), shared, speaker };
    let v = voice.clone();
    crate::spawn_psram("voice", 24 * 1024, move || v.run())?;
    Ok(voice)
}

impl Voice {
    fn lock(&self) -> MutexGuard<'_, Inbox> {
        self.inbox.0.lock().unwrap()
    }

    /// Whether there is a key and the face is online; if not, what to do about it.
    pub fn ready(&self) -> Result<(), &'static str> {
        if self.shared.net.lock().unwrap().sta_ip.is_none() {
            return Err("Connect to Wi-Fi first");
        }
        if self.shared.settings.lock().unwrap().or_key.is_empty() {
            return Err("Add an OpenRouter key");
        }
        Ok(())
    }

    /// In a chat: listening, thinking or speaking.
    pub fn busy(&self) -> bool {
        self.lock().busy
    }

    /// Start a new chat by listening for a question, which lasts until [`Voice::next`].
    pub fn begin(&self) {
        let mut b = self.lock();
        b.turn = b.turn.wrapping_add(1);
        b.busy = true;
        b.fresh = true;
        self.hear(&mut b);
    }

    /// Finish the question, or interrupt the answer and listen again in the same chat.
    pub fn next(&self) {
        let mut b = self.lock();
        if !b.ended {
            return self.think(&mut b);
        }
        b.turn = b.turn.wrapping_add(1);
        self.speaker.stop();
        self.hear(&mut b);
    }

    /// End the chat.
    pub fn cancel(&self) {
        let mut b = self.lock();
        if b.busy {
            *b = Inbox { turn: b.turn.wrapping_add(1), ..Default::default() };
            self.speaker.stop();
            self.settle();
            self.inbox.1.notify_all();
        }
    }

    /// Microphone samples; ignored unless listening.
    pub fn push(&self, pcm: impl Iterator<Item = i16>) {
        let mut b = self.lock();
        if b.busy && !b.ended && b.pcm.len() < INBOX {
            b.pcm.extend(pcm.flat_map(i16::to_le_bytes));
            self.inbox.1.notify_all();
        }
    }

    fn hear(&self, b: &mut Inbox) {
        b.ended = false;
        b.pcm = Vec::with_capacity(INBOX + 4096);
        self.settle();
        self.shared.push(Cmd::Listen(true));
        self.shared.push(Cmd::Caption("Listening...".into()));
        self.inbox.1.notify_all();
    }

    fn think(&self, b: &mut Inbox) {
        b.ended = true;
        self.shared.push(Cmd::Listen(false));
        self.shared.push(Cmd::Working(Some(String::new())));
        self.shared.push(Cmd::Expr("thinking".into()));
        self.inbox.1.notify_all();
    }

    /// Clear the assistant's overlays and go back to the configured expression.
    fn settle(&self) {
        self.shared.push(Cmd::Listen(false));
        self.shared.push(Cmd::Caption(String::new()));
        self.shared.push(Cmd::Working(None));
        self.shared.push(Cmd::Expr(self.shared.face_config().expr));
    }

    /// Run `f` unless `turn` was cut short. Holding the lock keeps a button from slipping in between.
    fn if_live(&self, turn: u32, f: impl FnOnce(&mut Inbox)) -> bool {
        let mut b = self.lock();
        let live = b.turn == turn;
        if live {
            f(&mut b);
        }
        live
    }

    fn run(&self) {
        let mut turn = 0;
        let mut history = Vec::new();
        let mut located = None;
        loop {
            if self.idle(&mut turn, &mut located) {
                history.clear();
            }
            let place = located.as_ref().and_then(|l: &(String, Instant, Option<Place>)| l.2.as_ref());
            self.chat(turn, &mut history, place);
        }
    }

    /// Wait for the next turn, keeping the location current meanwhile. Returns whether it starts a new
    /// chat.
    fn idle(&self, turn: &mut u32, located: &mut Located) -> bool {
        let mut b = self.lock();
        while !b.busy || b.turn == *turn {
            b = self.inbox.1.wait_timeout(b, Duration::from_secs(2)).unwrap().0;
            if !b.busy {
                drop(b);
                self.locate(located);
                b = self.lock();
            }
        }
        *turn = b.turn;
        std::mem::take(&mut b.fresh)
    }

    fn locate(&self, located: &mut Located) {
        let ip = self.shared.net.lock().unwrap().sta_ip.clone().unwrap_or_default();
        let current = located.as_ref().is_some_and(|(at, when, place)| {
            *at == ip && when.elapsed() < if place.is_some() { LOCATE_EVERY } else { LOCATE_RETRY }
        });
        if current || ip.is_empty() {
            return;
        }
        let place = agent::locate();
        match &place {
            Ok(p) => {
                info!("voice: location found");
                let zone = Some(p.offset());
                if std::mem::replace(&mut self.shared.settings.lock().unwrap().zone, zone) != zone {
                    self.shared.net_cmd(NetCmd::SaveZone);
                }
            }
            Err(e) => warn!("voice: can't look up the location: {e}"),
        }
        *located = Some((ip, Instant::now(), place.ok()));
    }

    /// Question after question until a button cuts in.
    fn chat(&self, turn: u32, history: &mut Vec<Value>, place: Option<&Place>) {
        let (key, models) = {
            let s = self.shared.settings.lock().unwrap();
            (s.or_key.clone(), s.models.clone())
        };
        let mut api = Session::new(&key);
        if let Err(e) = api.warm() {
            warn!("voice: can't connect ahead: {e}");
        }
        loop {
            match self.exchange(turn, &mut api, &key, &models, history, place) {
                Ok(true) => {}
                Ok(false) => return,
                Err(e) => {
                    warn!("voice: {e}");
                    // a chat that has been working survives a hiccup
                    let go_on = !history.is_empty();
                    self.if_live(turn, |b| {
                        self.settle();
                        self.shared.push(Cmd::Alert(face_core::AlertIcon::Bang, "Can't answer".into(), e.to_string(), Some(4.0)));
                        if !go_on {
                            *b = Inbox { turn, ..Default::default() };
                        }
                    });
                    if !go_on {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(3500));
                }
            }
            if !self.if_live(turn, |b| self.hear(b)) {
                return;
            }
        }
    }

    /// One question and its answer. False if a button cut it short.
    fn exchange(&self, turn: u32, api: &mut Session, key: &str, m: &Models, history: &mut Vec<Value>, place: Option<&Place>) -> Result<bool> {
        let or = |id: &str, default: &str| if id.is_empty() { default } else { id }.to_string();
        let Some(question) = self.listen(turn, api, &or(&m.stt, openrouter::DEFAULT_STT))? else {
            return Ok(false);
        };
        if !question.chars().any(char::is_alphanumeric) {
            if history.is_empty() {
                bail!("I didn't hear anything");
            }
            return Ok(true);
        }
        let asked = Instant::now();
        history.push(json!({ "role": "user", "content": question }));
        let reply = match self.answer(turn, api, &or(&m.chat, openrouter::DEFAULT_CHAT), history, place) {
            Ok(Some(r)) => r,
            Ok(None) => return Ok(false),
            Err(e) => {
                history.pop();
                return Err(e);
            }
        };
        info!("voice: reply after {} ms", asked.elapsed().as_millis());
        history.push(json!({ "role": "assistant", "content": reply }));
        history.drain(..history.len().saturating_sub(HISTORY));

        let voice = if m.tts.is_empty() {
            openrouter::DEFAULT_VOICE.to_string()
        } else if m.voice.is_empty() {
            self.first_voice(key, &m.tts)
        } else {
            m.voice.clone()
        };
        let mut resampler = None;
        let mut out = Vec::new();
        let spoken = api.speak(&or(&m.tts, openrouter::DEFAULT_TTS), &voice, &reply, |rate, pcm| {
            if resampler.is_none() {
                info!("voice: speaking after {} ms ({rate} Hz)", asked.elapsed().as_millis());
                let live = self.if_live(turn, |_| {
                    self.speaker.begin();
                    self.settle();
                });
                if !live {
                    return false;
                }
            }
            let r = resampler.get_or_insert_with(|| Resampler::new(rate, RATE));
            out.clear();
            for b in pcm.chunks_exact(2) {
                r.push(i16::from_le_bytes([b[0], b[1]]), |s| out.push(s));
            }
            self.speaker.push(&out)
        });
        self.speaker.finish();
        self.speaker.wait();
        spoken?;
        Ok(self.if_live(turn, |_| {}))
    }

    /// Run the model and its tools until it has a reply to speak. `None` if a button cut it short.
    fn answer(&self, turn: u32, api: &mut Session, model: &str, history: &[Value], place: Option<&Place>) -> Result<Option<String>> {
        let tools = agent::tools(place);
        let mut input = history.to_vec();
        for _ in 0..ROUNDS {
            let (memories, planner, zone) = {
                let s = self.shared.settings.lock().unwrap();
                (s.memories.clone(), s.planner.clone(), s.zone)
            };
            let items = api.respond(model, &agent::instructions(&memories, &planner, zone, place), &input, &tools, |item| {
                let doing = item.and_then(agent::activity);
                self.if_live(turn, |_| {
                    if doing.is_some() {
                        self.shared.push(Cmd::Working(doing));
                    }
                })
            })?;
            let Some(items) = items else { return Ok(None) };
            let calls: Vec<Value> = items.iter().filter(|i| i["type"] == "function_call").cloned().collect();
            if calls.is_empty() {
                let last = items.iter().rfind(|i| i["type"] == "message");
                let parts = last.and_then(|m| m["content"].as_array()).into_iter().flatten();
                let text = speakable(&parts.filter_map(|p| p["text"].as_str()).collect::<String>());
                if text.is_empty() {
                    bail!("The model sent no reply");
                }
                return Ok(Some(text));
            }
            input.extend(items);
            for c in calls {
                let output = self.call(&c);
                input.push(json!({ "type": "function_call_output", "call_id": c["call_id"], "output": output }));
            }
        }
        bail!("Gave up after too many steps")
    }

    /// Carry out a tool call and return the result for the model.
    fn call(&self, call: &Value) -> String {
        let args: Value = call["arguments"].as_str().and_then(|a| serde_json::from_str(a).ok()).unwrap_or_default();
        let id = args["id"].as_u64().map(|id| id as u32);
        let get = |k: &str| args[k].as_str().unwrap_or("");
        let (action, text) = (get("action"), get("text"));
        let (done, save) = {
            let mut s = self.shared.settings.lock().unwrap();
            let zone = s.zone.unwrap_or(0) as i64;
            match call["name"].as_str() {
                Some("memory") => (s.memories.apply(action, id, text), NetCmd::SaveMemories),
                Some("note") => (s.planner.note(action, id, text), NetCmd::SavePlanner),
                Some("timer") => (s.planner.timer(action, id, get("label"), args["seconds"].as_i64(), now()), NetCmd::SavePlanner),
                Some("reminder") => {
                    let at = args["at"].as_str().filter(|a| !a.is_empty());
                    (s.planner.reminder(action, id, text, at, now().map(|t| t + zone)), NetCmd::SavePlanner)
                }
                _ => return "error: no such tool".into(),
            }
        };
        match done {
            Ok(msg) => {
                self.shared.net_cmd(save);
                msg
            }
            Err(e) => format!("error: {e}"),
        }
    }

    /// Most models refuse a request without a voice, so use the first one listed, and remember it.
    fn first_voice(&self, key: &str, tts: &str) -> String {
        let voice = openrouter::voices(key, tts).unwrap_or_default().into_iter().next().unwrap_or_default();
        let mut s = self.shared.settings.lock().unwrap();
        if s.models.tts == tts && s.models.voice.is_empty() {
            s.models.voice = voice.clone();
        }
        voice
    }

    /// Transcribe until the question is complete. `None` if a button cut it short.
    fn listen(&self, turn: u32, api: &mut Session, model: &str) -> Result<Option<String>> {
        let mut seg: Vec<u8> = Vec::with_capacity(CUT_MAX);
        let mut talk = Talk::default();
        let (mut done, mut part) = (String::new(), String::new());
        // positions in `seg`: heard by `talk`, covered by `part`, and where to transcribe next
        let (mut fed, mut seen, mut want) = (0, 0, STEP);
        loop {
            let Some(ended) = self.take(turn, &mut seg, fed + SEC / 10) else {
                return Ok(None);
            };
            talk.feed(&seg[fed..]);
            fed = seg.len();
            if !talk.heard() {
                if ended {
                    return Ok(Some(String::new()));
                }
                // nothing is sent before someone speaks; keep a second of lead-in
                if seg.len() > 2 * SEC {
                    seg.drain(..seg.len() - SEC);
                    fed = seg.len();
                }
                continue;
            }
            let voiced = seg.len().saturating_sub((talk.quiet_secs() * 10.0) as usize * (SEC / 10));
            let unheard = voiced > seen && voiced >= MIN_SPEECH;
            if ended && !unheard {
                return Ok(Some(format!("{done} {part}").trim().to_string()));
            }
            if !ended && (!unheard || seg.len() < want) {
                continue;
            }
            let limit = if ended { seg.len().min(voiced + SEC / 2) } else { seg.len() };
            let long = limit > if ended { CUT_MAX } else { CUT_AFTER };
            let end = if long { quiet_cut(&seg[..limit], CUT_AFTER / 2, CUT_MAX) } else { limit };
            match api.transcribe(model, &seg[..end]) {
                Ok(t) if long => {
                    done = format!("{done} {t}");
                    part.clear();
                    seg.drain(..end);
                    // the caption waits for the rest, or its last words would blink out
                    (fed, seen, want) = (fed - end, 0, MIN_SPEECH);
                }
                Ok(t) => {
                    part = t;
                    (seen, want) = (end, end + STEP);
                    let text = format!("{done} {part}").trim().to_string();
                    self.if_live(turn, |b| {
                        if !text.is_empty() && !b.ended {
                            self.shared.push(Cmd::Caption(text));
                        }
                    });
                }
                Err(e) if ended || e.downcast_ref::<ApiError>().is_some_and(|e| (400..=404).contains(&e.status)) => return Err(e),
                Err(e) => {
                    warn!("voice: transcription will be retried: {e}");
                    want = seg.len() + STEP;
                }
            }
        }
    }

    /// Move new audio into `seg` once it reaches `want` bytes or the question is complete. Returns
    /// whether it is complete, or `None` if a button cut the turn short.
    fn take(&self, turn: u32, seg: &mut Vec<u8>, want: usize) -> Option<bool> {
        let mut b = self.lock();
        loop {
            if b.turn != turn {
                return None;
            }
            if seg.len() < CUT_MAX + INBOX {
                seg.append(&mut b.pcm);
            }
            if b.ended || seg.len() >= want {
                return Some(b.ended);
            }
            b = self.inbox.1.wait(b).unwrap();
        }
    }
}
