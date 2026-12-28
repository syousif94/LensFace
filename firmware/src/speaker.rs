//! Speaker playback: speech is queued as 16 kHz mono and a thread feeds it to the codec, noting how
//! loud each moment is and when it will be heard so the mouth can move with it.

use crate::mic::{Tx, RATE};
use anyhow::Result;
use face_core::audio::VoiceLevel;
use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const CHUNK: usize = RATE as usize / 50;
const CHUNK_TIME: Duration = Duration::from_millis(20);
/// Queued before playback starts, to ride out network hiccups.
const PREBUFFER: usize = RATE as usize * 3 / 10;
const QUEUE: usize = RATE as usize * 10;
/// From writing a sample to hearing it, with the DMA buffers set up in `mic.rs`.
const LATENCY: Duration = Duration::from_millis(190);
/// Silence while the amplifier turns on, and to push the last words out of the DMA buffers.
const LEAD: usize = 5;
const TAIL: usize = 15;

#[derive(Default)]
struct Queue {
    pcm: VecDeque<i16>,
    /// Nothing more is coming.
    ended: bool,
    playing: bool,
    mouth: VecDeque<(Instant, VoiceLevel)>,
    level: VoiceLevel,
}

#[derive(Clone, Default)]
pub struct Speaker(Arc<(Mutex<Queue>, Condvar)>);

impl Speaker {
    fn lock(&self) -> MutexGuard<'_, Queue> {
        self.0 .0.lock().unwrap()
    }

    pub fn start(&self, tx: Tx) -> Result<()> {
        let s = self.clone();
        crate::spawn_psram("speaker", 6 * 1024, move || s.run(tx))
    }

    /// Start a new utterance.
    pub fn begin(&self) {
        *self.lock() = Queue { pcm: VecDeque::with_capacity(QUEUE + 4096), playing: true, ..Default::default() };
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

    fn run(&self, mut tx: Tx) {
        let mut clock = Instant::now();
        loop {
            {
                let mut q = self.lock();
                while !(q.playing && (q.ended || q.pcm.len() >= PREBUFFER)) {
                    q = self.0 .1.wait(q).unwrap();
                }
            }
            (0..LEAD).for_each(|_| tx.play(&[0; CHUNK]));
            let ended = loop {
                let mut chunk = [0i16; CHUNK];
                {
                    let mut q = self.lock();
                    clock = clock.max(Instant::now() + LATENCY);
                    let n = q.pcm.len().min(CHUNK);
                    if n == 0 {
                        q.mouth.push_back((clock, VoiceLevel::default()));
                        break q.ended;
                    }
                    for (d, s) in chunk.iter_mut().zip(q.pcm.drain(..n)) {
                        *d = s;
                    }
                    q.mouth.push_back((clock, VoiceLevel::of(&chunk)));
                    clock += CHUNK_TIME;
                    self.0 .1.notify_all();
                }
                tx.play(&chunk);
            };
            if ended {
                (0..TAIL).for_each(|_| tx.play(&[0; CHUNK]));
                let mut q = self.lock();
                // a new utterance may have begun meanwhile
                if q.ended {
                    *q = Queue::default();
                    self.0 .1.notify_all();
                }
            }
        }
    }
}
