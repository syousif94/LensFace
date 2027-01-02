//! Voice assistant: transcribes while you talk, asks the chat model, speaks its reply, then listens for
//! the next question until the chat is ended.
//!
//! A chat starts with the right button or with the wake word. Started or interrupted by the wake word
//! it is hands-free: a question ends at a pause, and the chat ends when nobody says anything for a
//! while or the model calls its `stop_listening` tool.
//!
//! OpenRouter's transcription endpoint takes whole clips, so the live transcript comes from sending
//! the current stretch of speech again as it grows. Stretches are closed at a pause every few seconds,
//! which keeps the uploads short.

use crate::agent::{self, Place};
use crate::library::{self, Turn};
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
const ROUNDS: usize = 12;
/// Messages of the current chat sent along with each question.
const HISTORY: usize = 24;
/// Hands-free: the pause that ends a question, in seconds, and how long to wait for one to begin.
const PAUSE: f32 = 0.8;
/// Hands-free: this long after the last word, what was said is transcribed without waiting for more,
/// so the text is there by the time the pause is long enough.
const SETTLED: f32 = 0.3;
const WAIT: Duration = Duration::from_secs(8);
/// How long to wait for the rest of a thought the model took for unfinished before answering what there is.
const REST_OF_IT: Duration = Duration::from_secs(5);
/// The buzz that says the wake word was heard is next to the microphone: nothing is kept for this long
/// after a chat starts, and after an interruption, which the buzz follows a frame later.
const BUZZ_NEW: Duration = Duration::from_millis(250);
const BUZZ_CUT: Duration = Duration::from_millis(400);
/// Sound that might be more of the question is transcribed this long after it is noticed, and again
/// after a wait if no words came out of it, before it is put down to noise.
const CONFIRM_AFTER: Duration = Duration::from_millis(300);
const CONFIRM_AGAIN: Duration = Duration::from_millis(400);
const CONFIRM_TRIES: usize = 2;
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
    /// The wake word is in use: questions end at a pause.
    hands_free: bool,
    pcm: Vec<u8>,
    /// The model took the last words for half a thought; the next ones are joined to them.
    unfinished: bool,
    /// Hands-free, what is said while the model thinks, in case it wants the rest of the thought.
    held: Vec<u8>,
    /// Nothing is kept before this moment (the buzz).
    deaf_until: Option<Instant>,
    /// Hands-free, listens for more speech between the pause that ended the question and the answer.
    voiced: Option<Talk>,
    /// Something as loud as speech was heard there, at this moment; `Voice::confirm` looks for words in it.
    suspect: Option<Instant>,
    /// It had words in it: the answer is dropped and the question goes on.
    resumed: bool,
    /// A question typed in LensFlash, to answer in place of listening; the chat ends with its answer.
    typed: Option<String>,
    once: bool,
}

/// What follows the model's turn: listening for the next question, the end of the chat, or listening
/// for the rest of this one.
#[derive(Clone, Copy, PartialEq)]
enum Then {
    Listen,
    Stop,
    More,
}

/// Last location lookup: the local address it was made from, when, and the result.
type Located = Option<(String, Instant, Option<Place>)>;

#[derive(Clone)]
pub struct Voice {
    inbox: Arc<(Mutex<Inbox>, Condvar)>,
    shared: Arc<Shared>,
    pub speaker: Speaker,
    /// Hears the room all the time, to know how loud it is without anyone speaking.
    room: Arc<Mutex<Talk>>,
}

pub fn start(shared: Arc<Shared>, speaker: Speaker) -> Result<Voice> {
    let voice = Voice { inbox: Default::default(), shared, speaker, room: Default::default() };
    let v = voice.clone();
    // room for the tools that talk to the Mac and the files
    crate::spawn_psram("voice", 40 * 1024, move || v.run())?;
    let v = voice.clone();
    crate::spawn_psram("confirm", 24 * 1024, move || v.confirm())?;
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
        b.hands_free = false;
        self.hear(&mut b);
    }

    /// Start a new chat with a question that was typed, and end it with the answer.
    pub fn ask(&self, question: String) {
        let mut b = self.lock();
        b.turn = b.turn.wrapping_add(1);
        b.busy = true;
        b.fresh = true;
        b.hands_free = false;
        b.typed = Some(question);
        b.once = true;
        self.think(&mut b);
    }

    /// Start a new chat because the wake word was said.
    pub fn begin_hands_free(&self) {
        let mut b = self.lock();
        b.turn = b.turn.wrapping_add(1);
        b.busy = true;
        b.fresh = true;
        b.hands_free = true;
        self.nudge(&mut b, BUZZ_NEW);
        self.hear(&mut b);
    }

    /// Buzz, and keep the buzz out of the question.
    fn nudge(&self, b: &mut Inbox, buzz: Duration) {
        b.deaf_until = Some(Instant::now() + buzz);
        self.shared.buzz.store(true, std::sync::atomic::Ordering::Release);
    }

    /// The wake word was said (from the audio thread). While thinking or speaking it interrupts, as the
    /// right button does; with no chat on, the render loop starts one.
    pub fn heard_name(&self) {
        let mut b = self.lock();
        if !b.busy {
            self.shared.woken.store(true, std::sync::atomic::Ordering::Release);
        } else if b.ended {
            b.turn = b.turn.wrapping_add(1);
            b.hands_free = true;
            b.unfinished = false;
            self.speaker.stop();
            self.nudge(&mut b, BUZZ_CUT);
            self.hear(&mut b);
        }
    }

    /// Finish the question, or interrupt the answer and listen again in the same chat.
    pub fn next(&self) {
        let mut b = self.lock();
        if !b.ended {
            return self.think(&mut b);
        }
        b.turn = b.turn.wrapping_add(1);
        b.unfinished = false;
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

    /// Microphone samples; kept only while listening.
    pub fn push(&self, pcm: impl Iterator<Item = i16>) {
        let pcm: Vec<u8> = pcm.flat_map(i16::to_le_bytes).collect();
        if !self.speaker.playing() {
            self.room.lock().unwrap().feed(&pcm);
        }
        let mut b = self.lock();
        if b.deaf_until.is_some_and(|t| Instant::now() < t) {
            return;
        }
        if b.busy && !b.ended && b.pcm.len() < INBOX {
            b.pcm.extend(pcm);
            self.inbox.1.notify_all();
        } else if b.busy && b.ended && b.hands_free && b.held.len() < INBOX / 2 {
            let playing = self.speaker.playing();
            let noticed = b.suspect.is_some() || b.resumed;
            if !playing && !noticed {
                if b.voiced.as_mut().is_some_and(|t| {
                    t.feed(&pcm);
                    t.heard()
                }) {
                    // loud enough for speech; whether it is speech is for `confirm` to find out
                    b.suspect = Some(Instant::now());
                    self.inbox.1.notify_all();
                } else if b.held.len() > 2 * SEC {
                    // silence so far; a second of it is lead-in enough
                    let cut = b.held.len() - SEC;
                    b.held.drain(..cut);
                }
            }
            // once something was noticed, what follows is kept even while the answer plays
            if !playing || noticed {
                b.held.extend(pcm);
            }
        }
    }

    fn hear(&self, b: &mut Inbox) {
        b.ended = false;
        b.resumed = false;
        b.suspect = None;
        b.voiced = None;
        b.pcm = Vec::with_capacity(INBOX + 4096);
        let held = std::mem::take(&mut b.held);
        if b.unfinished {
            // what was said while the model decided that the thought wasn't finished
            b.pcm.extend(held);
        }
        self.settle();
        self.shared.push(Cmd::Listen(true));
        self.shared.push(Cmd::Caption("Listening...".into()));
        self.inbox.1.notify_all();
    }

    fn think(&self, b: &mut Inbox) {
        b.ended = true;
        b.held.clear();
        b.resumed = false;
        b.suspect = None;
        b.voiced = b.hands_free.then(|| self.room_talk());
        self.shared.push(Cmd::Listen(false));
        self.shared.push(Cmd::Working(Some(String::new())));
        self.shared.push(Cmd::Expr("thinking".into()));
        self.inbox.1.notify_all();
    }

    /// End the chat from this thread: nobody spoke, or the model was told to stop listening.
    fn end(&self, turn: u32) {
        self.if_live(turn, |b| {
            *b = Inbox { turn: turn.wrapping_add(1), ..Default::default() };
            self.speaker.stop();
            self.settle();
        });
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

    /// Speech as far as the room's own level goes, with a margin over its quietest moments.
    fn room_talk(&self) -> Talk {
        Talk::in_room(self.room.lock().unwrap().floor() + 4.0)
    }

    /// Runs beside the chat, with a connection of its own. Sound heard between the pause that ended a
    /// question and the answer may be the speaker going on, or a door. It is transcribed here while the
    /// answer is still being prepared: words drop the answer, even one that has begun to play, and the
    /// question goes on; anything else is forgotten and costs nothing.
    fn confirm(&self) {
        enum Job {
            Warm,
            Rest,
            Check(u32, Instant),
        }
        let _psram = crate::heap::psram();
        let mut api: Option<Session> = None;
        loop {
            let job = {
                let mut b = self.lock();
                loop {
                    let chat = b.busy && b.hands_free;
                    match b.suspect {
                        Some(since) if chat => break Job::Check(b.turn, since),
                        _ if chat && api.is_none() => break Job::Warm,
                        _ if !chat && api.is_some() => break Job::Rest,
                        _ => b = self.inbox.1.wait(b).unwrap(),
                    }
                }
            };
            let (key, stt) = {
                let s = self.shared.settings.lock().unwrap();
                (s.or_key.clone(), if s.models.stt.is_empty() { openrouter::DEFAULT_STT.to_string() } else { s.models.stt.clone() })
            };
            match job {
                Job::Rest => api = None,
                Job::Warm => {
                    let mut session = Session::new(&key);
                    if let Err(e) = session.warm() {
                        warn!("voice: can't connect ahead to confirm speech: {e}");
                    }
                    api = Some(session);
                }
                Job::Check(turn, since) => {
                    let words = self.has_words(turn, since, api.get_or_insert_with(|| Session::new(&key)), &stt);
                    let mut b = self.lock();
                    if b.turn != turn || b.suspect.is_none() || !b.ended {
                        continue;
                    }
                    b.suspect = None;
                    let playing = self.speaker.playing();
                    info!("voice: sound after the question {}", if words { "was more of it" } else { "had no words in it" });
                    if words {
                        b.resumed = true;
                        if playing {
                            self.speaker.stop();
                        }
                        self.shared.push(Cmd::Working(None));
                        self.shared.push(Cmd::Listen(true));
                    } else {
                        let keep = b.held.len().min(SEC);
                        let cut = b.held.len() - keep;
                        b.held.drain(..cut);
                        b.voiced = (!playing).then(|| self.room_talk());
                    }
                }
            }
        }
    }

    /// Whether the sound noticed at `since` transcribes to words.
    fn has_words(&self, turn: u32, since: Instant, api: &mut Session, stt: &str) -> bool {
        std::thread::sleep((since + CONFIRM_AFTER).saturating_duration_since(Instant::now()));
        for tries in 1..=CONFIRM_TRIES {
            let pcm = {
                let b = self.lock();
                if b.turn != turn || b.suspect.is_none() {
                    return false;
                }
                b.held.clone()
            };
            match api.transcribe(stt, &pcm) {
                Ok(t) if t.chars().any(char::is_alphanumeric) => return true,
                Ok(_) if tries < CONFIRM_TRIES => std::thread::sleep(CONFIRM_AGAIN),
                Ok(_) => {}
                Err(e) => {
                    warn!("voice: can't confirm speech: {e}");
                    return false;
                }
            }
        }
        false
    }

    /// Whether more was said since the question was taken for complete. Then the next words are
    /// joined to it, as when the model asks for the rest of a thought.
    fn resumed(&self, turn: u32) -> bool {
        let mut b = self.lock();
        let resumed = b.turn == turn && b.resumed;
        b.unfinished |= resumed;
        resumed
    }

    fn run(&self) {
        // requests and replies are many small pieces, which would use up internal RAM
        let _psram = crate::heap::psram();
        let mut turn = 0;
        let mut history = Vec::new();
        let mut located = None;
        // the chat's name in the history: when it began
        let mut began = 0;
        let booted = Instant::now();
        loop {
            if self.idle(&mut turn, &mut located) {
                history.clear();
                began = now().unwrap_or(booted.elapsed().as_secs() as i64);
            }
            let place = located.as_ref().and_then(|l: &(String, Instant, Option<Place>)| l.2.as_ref());
            self.chat(turn, began, &mut history, place);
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
    fn chat(&self, turn: u32, began: i64, history: &mut Vec<Value>, place: Option<&Place>) {
        let (key, models) = {
            let s = self.shared.settings.lock().unwrap();
            (s.or_key.clone(), s.models.clone())
        };
        let mut api = Session::new(&key);
        if let Err(e) = api.warm() {
            warn!("voice: can't connect ahead: {e}");
        }
        loop {
            match self.exchange(turn, began, &mut api, &key, &models, history, place) {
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
    #[allow(clippy::too_many_arguments)]
    fn exchange(&self, turn: u32, began: i64, api: &mut Session, key: &str, m: &Models, history: &mut Vec<Value>, place: Option<&Place>) -> Result<bool> {
        let or = |id: &str, default: &str| if id.is_empty() { default } else { id }.to_string();
        // the last words were half a thought: these are joined to them
        let pending = std::mem::take(&mut self.lock().unfinished) && history.last().is_some_and(|h| h["role"] == "user");
        let Some(question) = self.listen(turn, api, &or(&m.stt, openrouter::DEFAULT_STT), pending)? else {
            return Ok(false);
        };
        let hands_free = self.lock().hands_free;
        let empty = !question.chars().any(char::is_alphanumeric);
        if empty && !pending {
            if hands_free {
                // the wake word and then nothing
                self.end(turn);
                return Ok(false);
            }
            if history.is_empty() {
                bail!("I didn't hear anything");
            }
            return Ok(true);
        }
        info!("voice: heard {} characters", question.len());
        // the tail of the wake word can end up as the whole "question"; keep listening for the real one
        let name = |w: &str| matches!(w.to_ascii_lowercase().as_str(), "lens" | "lense" | "lenz" | "lends");
        if !empty && hands_free && question.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).all(name) {
            self.lock().unfinished = pending;
            return Ok(true);
        }
        let asked = Instant::now();
        match history.last_mut().filter(|_| pending) {
            // nothing more came (`empty`): answer what there is
            Some(_) if empty => {}
            Some(last) => last["content"] = format!("{} {question}", last["content"].as_str().unwrap_or_default()).into(),
            None => history.push(json!({ "role": "user", "content": question })),
        }
        // the rest of a thought can be waited for hands-free, where a pause ends the turn, and only if
        // there was something new to wait on
        let more = hands_free && !empty;
        if self.resumed(turn) {
            return Ok(true);
        }
        let mut did = Vec::new();
        let (reply, then) = match self.answer(turn, api, &or(&m.chat, openrouter::DEFAULT_CHAT), history, place, more, &mut did) {
            Ok(Some(r)) => r,
            Ok(None) => return Ok(self.resumed(turn)),
            Err(e) => {
                history.pop();
                return Err(e);
            }
        };
        info!("voice: reply after {} ms", asked.elapsed().as_millis());
        if then == Then::More {
            return Ok(self.if_live(turn, |b| b.unfinished = true));
        }
        let stop = then == Then::Stop;
        if reply.is_empty() {
            // told to stop listening, with nothing to say
            self.end(turn);
            return Ok(false);
        }
        let asked_for = history.last().and_then(|h| h["content"].as_str()).unwrap_or_default().to_string();
        library::log(began, &Turn { t: now().unwrap_or(0), q: asked_for, a: reply.clone(), tools: did });
        history.push(json!({ "role": "assistant", "content": reply }));
        history.drain(..history.len().saturating_sub(HISTORY));

        // `m` is as old as the chat; a voice found for an earlier answer is in the settings
        let chosen = Some(self.shared.settings.lock().unwrap().models.clone()).filter(|now| now.tts == m.tts).map_or(m.voice.clone(), |now| now.voice);
        let voice = if m.tts.is_empty() {
            openrouter::DEFAULT_VOICE.to_string()
        } else if chosen.is_empty() {
            self.first_voice(key, &m.tts)
        } else {
            chosen
        };
        let mut resampler = None;
        let mut out = Vec::new();
        let spoken = api.speak(&or(&m.tts, openrouter::DEFAULT_TTS), &voice, &reply, |rate, pcm| {
            if resampler.is_none() {
                info!("voice: speaking after {} ms ({rate} Hz)", asked.elapsed().as_millis());
                let mut go = false;
                self.if_live(turn, |b| {
                    go = !b.resumed;
                    if go {
                        // from here on no new sound is noticed: the face would hear itself. One noticed
                        // already can still turn out to be speech and stop the answer.
                        b.voiced = None;
                        self.speaker.begin();
                        self.settle();
                    }
                });
                if !go {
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
        if self.resumed(turn) {
            // this reply wasn't heard, or not to its end; the question it answered isn't finished
            history.pop();
            return Ok(true);
        }
        spoken?;
        if stop || self.lock().once {
            self.end(turn);
        }
        Ok(self.if_live(turn, |_| {}))
    }

    /// Run the model and its tools until it has a reply to speak, and whether it wants the chat to end
    /// after that (then the reply may be empty). `None` if a button cut it short.
    #[allow(clippy::too_many_arguments)]
    fn answer(&self, turn: u32, api: &mut Session, model: &str, history: &[Value], place: Option<&Place>, more: bool, did: &mut Vec<String>) -> Result<Option<(String, Then)>> {
        let mut tools = agent::tools(place, self.shared.mac().is_some());
        if let Some(list) = tools.as_array_mut().filter(|_| !more) {
            list.retain(|t| t["name"] != "keep_listening");
        }
        let mut stop = false;
        let mut input = history.to_vec();
        for _ in 0..ROUNDS {
            let (memories, planner, zone) = {
                let s = self.shared.settings.lock().unwrap();
                (s.memories.clone(), s.planner.clone(), s.zone)
            };
            let mac = self.shared.mac().map(|m| m.name);
            let items = api.respond(model, &agent::instructions(&memories, &planner, zone, place, mac.as_deref()), &input, &tools, |item| {
                let doing = item.and_then(agent::activity);
                let mut go = false;
                self.if_live(turn, |b| {
                    go = !b.resumed;
                    if go && doing.is_some() {
                        self.shared.push(Cmd::Working(doing.clone()));
                    }
                });
                // for the history: each thing once, though it is reported as it starts and as it ends
                if let Some(d) = doing.filter(|d| go && !d.is_empty() && did.last() != Some(d) && did.len() < 24) {
                    did.push(d);
                }
                go
            })?;
            let Some(items) = items else { return Ok(None) };
            let calls: Vec<Value> = items.iter().filter(|i| i["type"] == "function_call").cloned().collect();
            if calls.is_empty() {
                let last = items.iter().rfind(|i| i["type"] == "message");
                let parts = last.and_then(|m| m["content"].as_array()).into_iter().flatten();
                let text = speakable(&parts.filter_map(|p| p["text"].as_str()).collect::<String>());
                if text.is_empty() && !stop {
                    bail!("The model sent no reply");
                }
                return Ok(Some((text, if stop { Then::Stop } else { Then::Listen })));
            }
            if more && calls.iter().any(|c| c["name"] == "keep_listening") {
                return Ok(Some((String::new(), Then::More)));
            }
            input.extend(items);
            for c in calls {
                let output = if c["name"] == "stop_listening" {
                    stop = true;
                    "You will stop listening after this reply.".to_string()
                } else {
                    let (output, ends) = self.call(turn, &c);
                    stop |= ends;
                    output
                };
                input.push(json!({ "type": "function_call_output", "call_id": c["call_id"], "output": output }));
            }
            // that is done, and the model thinks next: "Reading a skill" must not stand for all of that
            self.if_live(turn, |b| {
                if !b.resumed {
                    self.shared.push(Cmd::Working(Some(String::new())));
                }
            });
        }
        bail!("Gave up after too many steps")
    }

    /// Carry out a tool call and return the result for the model, and whether the chat ends after
    /// this reply.
    fn call(&self, turn: u32, call: &Value) -> (String, bool) {
        let args: Value = call["arguments"].as_str().and_then(|a| serde_json::from_str(a).ok()).unwrap_or_default();
        let get = |k: &str| args[k].as_str().unwrap_or("");
        let told = |r: Result<String>| r.unwrap_or_else(|e| format!("error: {e}"));
        match call["name"].as_str() {
            Some("mac") => {
                let waiting = || {
                    self.if_live(turn, |_| self.shared.push(Cmd::Working(Some("Waiting for you to approve it on the Mac".into()))));
                };
                let write = args["write"].as_bool().unwrap_or(false);
                (told(crate::mac::run(&self.shared, get("command"), write, get("reason"), "chat", waiting, || self.if_live(turn, |_| {}))), false)
            }
            Some("skill") => (told(self.skill(get("action"), get("name"), get("description"), get("instructions"))), false),
            Some("script") => {
                let run = get("action") == "run";
                let done = self.script(get("action"), get("name"), get("description"), get("code"), get("icon"));
                let ends = run && done.is_ok();
                (told(done), ends)
            }
            _ => (self.plan(call, &args), false),
        }
    }

    fn skill(&self, action: &str, name: &str, description: &str, instructions: &str) -> Result<String> {
        match action {
            "read" => library::skill(name).map(|s| s.instructions),
            "save" => library::save_skill(name, description, instructions).map(|name| format!("Saved the skill {name}.")),
            "remove" => library::remove_skill(name).map(|()| "Removed.".to_string()),
            _ => bail!("action must be read, save or remove"),
        }
    }

    fn script(&self, action: &str, name: &str, description: &str, code: &str, icon: &str) -> Result<String> {
        match action {
            "read" => library::script(name).map(|s| s.code),
            "save" => {
                if let Err(e) = crate::script::check(code) {
                    bail!("the script has a mistake, so it wasn't saved: {e}");
                }
                let name = library::save_script(name, description, code)?;
                let drawing = crate::icons::after_save(&self.shared, &name, description, icon);
                Ok(format!("Saved the script {name}. It runs when asked to.{}", if drawing { " Its icon is drawn once this conversation is over." } else { "" }))
            }
            "icon" => {
                let kept = library::script(name)?;
                if !crate::icons::on(&self.shared) {
                    bail!("icons need an image model, and none is chosen: the user picks one under Models on the setup page");
                }
                crate::icons::draw(&library::name_of(name)?, &kept.description, icon);
                Ok("The new icon is drawn once this conversation is over, which takes a minute.".into())
            }
            "run" => {
                library::script(name)?;
                self.shared.script.want(&library::name_of(name)?);
                Ok("It starts as soon as this conversation ends, which is after this reply: say so in a few words.".into())
            }
            "stop" => {
                self.shared.script.stop();
                Ok("Stopped.".into())
            }
            "remove" => library::remove_script(name).map(|()| "Removed.".to_string()),
            _ => bail!("action must be read, save, run, stop, remove or icon"),
        }
    }

    /// The tools that change what is kept in the settings: memories, notes, timers and reminders.
    fn plan(&self, call: &Value, args: &Value) -> String {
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
        if s.models.tts == tts && s.models.voice.is_empty() && !voice.is_empty() {
            s.models.voice = voice.clone();
            // kept in flash, or the first chat after every restart would look it up again
            self.shared.net_cmd(NetCmd::SaveModels);
        }
        voice
    }

    /// Transcribe until the question is complete. `None` if a button cut it short.
    fn listen(&self, turn: u32, api: &mut Session, model: &str, pending: bool) -> Result<Option<String>> {
        if let Some(typed) = self.lock().typed.take() {
            return Ok(Some(typed));
        }
        let mut seg: Vec<u8> = Vec::with_capacity(CUT_MAX);
        // Hands-free, a pause ends the question and silence ends the chat, so room noise must not pass
        // for speech: start from the room's own level, with a margin over its quietest moments.
        let mut talk = if self.lock().hands_free { self.room_talk() } else { Talk::default() };
        let (mut done, mut part) = (String::new(), String::new());
        // positions in `seg`: heard by `talk`, covered by `part`, and where to transcribe next
        let (mut fed, mut seen, mut want) = (0, 0, STEP);
        let began = Instant::now();
        loop {
            let Some(ended) = self.take(turn, &mut seg, fed + SEC / 10) else {
                return Ok(None);
            };
            talk.feed(&seg[fed..]);
            fed = seg.len();
            let hands_free = self.lock().hands_free;
            if !ended && hands_free {
                if pending && !talk.heard() && began.elapsed() >= REST_OF_IT {
                    // the thought was finished after all: answer it
                    return Ok(self.if_live(turn, |b| self.think(b)).then(String::new));
                }
                if !talk.heard() && began.elapsed() >= WAIT {
                    self.end(turn);
                    return Ok(None);
                }
                if talk.heard() && talk.quiet_secs() >= PAUSE {
                    self.if_live(turn, |b| {
                        if !b.ended {
                            self.think(b)
                        }
                    });
                }
            }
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
            let settled = hands_free && talk.quiet_secs() >= SETTLED;
            if !ended && (!unheard || (seg.len() < want && !settled)) {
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
