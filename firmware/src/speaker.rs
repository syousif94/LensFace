//! Speaker playback: speech is queued as 16 kHz mono and the audio thread (`mic.rs`) takes it block by
//! block as it reads the microphone, so the echo canceller knows what was played. Each moment's
//! loudness is noted with the time it will be heard, so the mouth can move with it.

use crate::mic::RATE;
use face_core::audio::VoiceLevel;
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const CHUNK: usize = RATE as usize / 50;
/// Queued before playback starts, to ride out network hiccups.
const PREBUFFER: usize = RATE as usize * 3 / 10;
const QUEUE: usize = RATE as usize * 10;
/// From handing a sample to the codec to hearing it, with the DMA buffers set up in `mic.rs`.
const LATENCY: Duration = Duration::from_millis(190);
/// Silence while the amplifier turns on, and to push the last words out of the DMA buffers, in samples.
const LEAD: usize = 5 * CHUNK;
const TAIL: usize = 15 * CHUNK;

#[derive(Default)]
struct Queue {
    pcm: VecDeque<i16>,
    /// Nothing more is coming.
    ended: bool,
    playing: bool,
    /// Enough is queued and the sound is going out.
    started: bool,
    /// Silence still to play before the sound, and silence played after it.
    lead: usize,
    tail: usize,
    /// When the next sample handed over will be heard.
    clock: Option<Instant>,
    mouth: VecDeque<(Instant, VoiceLevel)>,
    level: VoiceLevel,
}

#[derive(Clone, Default)]
pub struct Speaker(Arc<(Mutex<Queue>, Condvar)>);

impl Speaker {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.0 .0.lock().unwrap()
    }

    /// Start a new utterance.
    pub fn begin(&self) {
        *self.lock() = Queue { pcm: VecDeque::with_capacity(QUEUE + 4096), playing: true, ..Default::default() };
        self.0 .1.notify_all();
    }

    /// Queue audio, waiting for room. False once playback was stopped.
    pub fn push(&self, pcm: &[i16]) -> bool {
        let mut q = self.lock();
        while q.pcm.len() >= QUEUE && !q.ended {
            q = self.0 .1.wait(q).unwrap();
        }
        if !q.ended {
            q.pcm.extend(pcm);
            self.0 .1.notify_all();
        }
        !q.ended
    }

    /// No more audio is coming; play what is queued.
    pub fn finish(&self) {
        self.lock().ended = true;
        self.0 .1.notify_all();
    }

    pub fn stop(&self) {
        let mut q = self.lock();
        q.pcm.clear();
        q.mouth.clear();
        q.level = VoiceLevel::default();
        q.ended = true;
        self.0 .1.notify_all();
    }

    /// Block until everything queued has been heard.
    pub fn wait(&self) {
        let mut q = self.lock();
        while q.playing {
            q = self.0 .1.wait(q).unwrap();
        }
    }

    /// Whether the amplifier should be on.
    pub fn playing(&self) -> bool {
        self.lock().playing
    }

    /// What is being heard right now; `None` when nothing is playing.
    pub fn mouth(&self) -> Option<VoiceLevel> {
        let mut q = self.lock();
        let now = Instant::now();
        while q.mouth.front().is_some_and(|m| m.0 <= now) {
            q.level = q.mouth.pop_front().unwrap().1;
        }
        q.playing.then_some(q.level)
    }

    /// The next block for the codec: queued sound, or silence. Called by the audio thread for every
    /// block it reads from the microphone.
    pub fn pull(&self, out: &mut [i16]) {
        out.fill(0);
        let mut q = self.lock();
        if !q.playing {
            return;
        }
        if !q.started {
            if !(q.ended || q.pcm.len() >= PREBUFFER) {
                return;
            }
            q.started = true;
            q.lead = LEAD;
        }
        let lead = q.lead.min(out.len());
        q.lead -= lead;
        let n = q.pcm.len().min(out.len() - lead);
        for (d, s) in out[lead..].iter_mut().zip(q.pcm.drain(..n)) {
            *d = s;
        }
        let per = |samples: usize| Duration::from_micros(samples as u64 * 1_000_000 / RATE as u64);
        let mut clock = q.clock.unwrap_or_else(Instant::now).max(Instant::now() + LATENCY) + per(lead);
        for part in out[lead..lead + n].chunks(CHUNK) {
            q.mouth.push_back((clock, VoiceLevel::of(part)));
            clock += per(part.len());
        }
        q.clock = Some(clock);
        if lead + n < out.len() {
            q.mouth.push_back((clock, VoiceLevel::default()));
            if q.ended {
                q.tail += out.len() - lead - n;
                if q.tail >= TAIL {
                    *q = Queue::default();
                }
            } else if lead == 0 {
                // ran dry before the rest arrived: wait for a little more than one block
                q.started = false;
            }
        }
        self.0 .1.notify_all();
    }
}
