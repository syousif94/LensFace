//! Notes, timers and reminders, edited through the assistant's tools and shown in the lists.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt::Write;
use serde::{Deserialize, Serialize};

use crate::clock::{countdown, format_local, parse_local};
use crate::config::Rgb;
use crate::lists::Row;
use crate::text::when;

const MAX_TEXT: usize = 200;
/// Everything together, to fit the settings flash comfortably.
const MAX_TOTAL: usize = 1500;
const MAX_ITEMS: usize = 32;
const MAX_TIMER: i64 = 86_400;

const ORANGE: Rgb = Rgb(255, 159, 10);
const RED: Rgb = Rgb(255, 69, 58);
const GRAY: Rgb = Rgb(142, 142, 147);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Key {
    Note(u32),
    Timer(u32),
    Reminder(u32),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Note {
    id: u32,
    text: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Timer {
    id: u32,
    label: String,
    /// Unix time.
    end: i64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Reminder {
    id: u32,
    text: String,
    /// Local wall-clock seconds, so it stays right across daylight saving and travel.
    at: i64,
    /// It went off and hasn't been dismissed.
    #[serde(default)]
    rung: bool,
}

/// Something that has just gone off.
#[derive(Clone, Debug, PartialEq)]
pub struct Due {
    pub title: &'static str,
    pub body: String,
    /// What to remove once the user has seen it.
    pub key: Option<Key>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Planner {
    notes: Vec<Note>,
    timers: Vec<Timer>,
    reminders: Vec<Reminder>,
}

/// A reminder as the HTTP API gives it.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ReminderInfo {
    pub id: u32,
    pub text: String,
    /// Local date and time, like `2026-12-28T17:30`.
    pub at: String,
    /// It went off and nobody silenced it.
    pub missed: bool,
}

/// The notes and reminders as the HTTP API gives them, in the order of the screen.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Listing {
    reminders: Vec<ReminderInfo>,
    notes: Vec<Note>,
}

fn tidy(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn next_id(ids: impl Iterator<Item = u32>) -> u32 {
    ids.max().unwrap_or(0) + 1
}

const NO_CLOCK: &str = "the clock isn't set yet";

/// The results of the three tools are messages for the model.
impl Planner {
    fn check(&self, text: &str, replaced: Option<usize>) -> Result<(), String> {
        if text.len() > MAX_TEXT {
            return Err(format!("text is too long, keep it under {MAX_TEXT} characters"));
        }
        let texts = self.notes.iter().map(|n| &n.text).chain(self.timers.iter().map(|t| &t.label)).chain(self.reminders.iter().map(|r| &r.text));
        let (items, total) = texts.fold((0, 0), |(n, sum), t| (n + 1, sum + t.len()));
        if total - replaced.unwrap_or(0) + text.len() > MAX_TOTAL || (replaced.is_none() && items >= MAX_ITEMS) {
            return Err("storage is full, remove something first".to_string());
        }
        Ok(())
    }

    pub fn note(&mut self, action: &str, id: Option<u32>, text: &str) -> Result<String, String> {
        let text = tidy(text);
        if action != "remove" && text.is_empty() {
            return Err("text is missing".to_string());
        }
        let at = self.notes.iter().position(|n| Some(n.id) == id).ok_or("no note has that id");
        match action {
            "add" => {
                self.check(&text, None)?;
                let id = next_id(self.notes.iter().map(|n| n.id));
                self.notes.push(Note { id, text });
                Ok(format!("saved as {id}"))
            }
            "update" => {
                let i = at?;
                self.check(&text, Some(self.notes[i].text.len()))?;
                self.notes[i].text = text;
                Ok("updated".to_string())
            }
            "remove" => {
                self.notes.remove(at?);
                Ok("removed".to_string())
            }
            _ => Err("action must be add, update or remove".to_string()),
        }
    }

    pub fn timer(&mut self, action: &str, id: Option<u32>, label: &str, secs: Option<i64>, now: Option<i64>) -> Result<String, String> {
        match action {
            "start" => {
                let secs = secs.filter(|s| (1..=MAX_TIMER).contains(s)).ok_or("seconds must be between 1 and 86400")?;
                let end = now.ok_or(NO_CLOCK)? + secs;
                let label = tidy(label);
                self.check(&label, None)?;
                let id = next_id(self.timers.iter().map(|t| t.id));
                self.timers.push(Timer { id, label, end });
                Ok(format!("started as {id}, {} left", countdown(secs)))
            }
            "cancel" => {
                let i = self.timers.iter().position(|t| Some(t.id) == id).ok_or("no timer has that id")?;
                self.timers.remove(i);
                Ok("cancelled".to_string())
            }
            _ => Err("action must be start or cancel".to_string()),
        }
    }

    /// `at` and `now` are local time.
    pub fn reminder(&mut self, action: &str, id: Option<u32>, text: &str, at: Option<&str>, now: Option<i64>) -> Result<String, String> {
        let text = tidy(text);
        let found = self.reminders.iter().position(|r| Some(r.id) == id).ok_or("no reminder has that id");
        let time = || -> Result<i64, String> {
            let t = at.and_then(parse_local).ok_or("at must be a local date and time like 2026-12-28T17:30")?;
            let now = now.ok_or(NO_CLOCK)?;
            if t <= now {
                return Err("that time has already passed".to_string());
            }
            Ok(t)
        };
        match action {
            "add" => {
                if text.is_empty() {
                    return Err("text is missing".to_string());
                }
                self.check(&text, None)?;
                let at = time()?;
                let id = next_id(self.reminders.iter().map(|r| r.id));
                self.reminders.push(Reminder { id, text, at, rung: false });
                Ok(format!("saved as {id} for {}", when(at, now.unwrap_or(0))))
            }
            "update" => {
                let i = found?;
                self.check(&text, Some(self.reminders[i].text.len()))?;
                if at.is_some() {
                    let t = time()?;
                    self.reminders[i].at = t;
                    self.reminders[i].rung = false;
                }
                if !text.is_empty() {
                    self.reminders[i].text = text;
                }
                Ok("updated".to_string())
            }
            "remove" => {
                self.reminders.remove(found?);
                Ok("removed".to_string())
            }
            _ => Err("action must be add, update or remove".to_string()),
        }
    }

    pub fn remove(&mut self, key: Key) {
        match key {
            Key::Note(id) => self.notes.retain(|n| n.id != id),
            Key::Timer(id) => self.timers.retain(|t| t.id != id),
            Key::Reminder(id) => self.reminders.retain(|r| r.id != id),
        }
    }

    /// Take one thing whose time has come. `offset` is seconds east of UTC.
    pub fn due(&mut self, now: i64, offset: i32) -> Option<Due> {
        if let Some(i) = self.timers.iter().position(|t| t.end <= now) {
            let label = self.timers.remove(i).label;
            return Some(Due { title: "Timer done", body: if label.is_empty() { "Time's up".to_string() } else { label }, key: None });
        }
        let r = self.reminders.iter_mut().find(|r| !r.rung && r.at <= now + offset as i64)?;
        r.rung = true;
        Some(Due { title: "Reminder", body: r.text.clone(), key: Some(Key::Reminder(r.id)) })
    }

    /// Seconds left on the timer that ends first.
    pub fn next_timer(&self, now: i64) -> Option<u32> {
        self.timers.iter().map(|t| (t.end - now).max(0) as u32).min()
    }

    pub fn timer_rows(&self, now: i64) -> Vec<Row> {
        let mut timers: Vec<&Timer> = self.timers.iter().collect();
        timers.sort_by_key(|t| t.end);
        timers.into_iter().map(|t| Row { key: Key::Timer(t.id), text: countdown(t.end - now), sub: t.label.clone(), tint: GRAY }).collect()
    }

    /// Reminders by time, then notes with the newest first. `now` is local time.
    pub fn note_rows(&self, now: i64) -> Vec<Row> {
        let mut reminders: Vec<&Reminder> = self.reminders.iter().collect();
        reminders.sort_by_key(|r| r.at);
        let reminders = reminders.into_iter().map(|r| {
            let at = when(r.at, now);
            let (sub, tint) = if r.rung { (format!("Missed - {at}"), RED) } else { (at, ORANGE) };
            Row { key: Key::Reminder(r.id), text: r.text.clone(), sub, tint }
        });
        let notes = self.notes.iter().rev().map(|n| Row { key: Key::Note(n.id), text: n.text.clone(), sub: String::new(), tint: GRAY });
        reminders.chain(notes).collect()
    }

    /// Reminders by time, then notes with the newest first.
    pub fn listing(&self) -> Listing {
        let mut reminders: Vec<&Reminder> = self.reminders.iter().collect();
        reminders.sort_by_key(|r| r.at);
        Listing {
            reminders: reminders.into_iter().map(|r| ReminderInfo { id: r.id, text: r.text.clone(), at: format_local(r.at), missed: r.rung }).collect(),
            notes: self.notes.iter().rev().cloned().collect(),
        }
    }

    /// Everything, for the model's instructions. `offset` is seconds east of UTC.
    pub fn describe(&self, now: i64, offset: i32) -> String {
        let mut s = String::from("Notes, by id:");
        for n in &self.notes {
            let _ = write!(s, "\n{}: {}", n.id, n.text);
        }
        s.push_str(if self.notes.is_empty() { "\nnone\nRunning timers, by id:" } else { "\nRunning timers, by id:" });
        for t in &self.timers {
            let label = if t.label.is_empty() { "unnamed" } else { &t.label };
            let _ = write!(s, "\n{}: {label}, {} left", t.id, countdown(t.end - now));
        }
        s.push_str(if self.timers.is_empty() { "\nnone\nReminders, by id:" } else { "\nReminders, by id:" });
        for r in &self.reminders {
            let _ = write!(s, "\n{}: {}, {}{}", r.id, r.text, when(r.at, now + offset as i64), if r.rung { " (missed)" } else { "" });
        }
        if self.reminders.is_empty() {
            s.push_str("\nnone");
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Monday, December 28, 2026, 4:00 PM at `ZONE`.
    const NOW: i64 = 1_798_502_400;
    const ZONE: i32 = -28_800;
    const LOCAL: i64 = NOW + ZONE as i64;

    #[test]
    fn earliest_timer_shows_and_goes_off_first() {
        let mut p = Planner::default();
        p.timer("start", None, "", Some(600), Some(NOW)).unwrap();
        p.timer("start", None, " green  tea ", Some(90), Some(NOW)).unwrap();
        assert_eq!(p.next_timer(NOW + 1), Some(89));
        assert_eq!(p.timer_rows(NOW)[0].text, "1:30");
        assert_eq!(p.due(NOW + 89, ZONE), None);
        assert_eq!(p.due(NOW + 90, ZONE), Some(Due { title: "Timer done", body: "green tea".into(), key: None }));
        assert_eq!(p.next_timer(NOW + 90), Some(510));
        assert!(p.timer("cancel", Some(1), "", None, None).is_ok());
        assert_eq!(p.next_timer(NOW), None);
    }

    #[test]
    fn reminders_follow_local_time_and_stay_until_dismissed() {
        let mut p = Planner::default();
        assert_eq!(p.reminder("add", None, "Call Sam", Some("2026-12-28T17:30"), Some(LOCAL)), Ok("saved as 1 for Today 5:30 PM".into()));
        assert_eq!(p.due(NOW + 5399, ZONE), None);
        let due = p.due(NOW + 5400, ZONE).unwrap();
        assert_eq!((due.body.as_str(), due.key), ("Call Sam", Some(Key::Reminder(1))));
        assert_eq!(p.due(NOW + 5401, ZONE), None);
        assert_eq!(p.note_rows(LOCAL + 5401)[0].sub, "Missed - Today 5:30 PM");
        assert!(p.reminder("update", Some(1), "", Some("2026-12-29T09:00"), Some(LOCAL + 5401)).is_ok());
        assert_eq!(p.note_rows(LOCAL)[0].sub, "Tomorrow 9:00 AM");
        assert_eq!(p.note_rows(LOCAL)[0].text, "Call Sam");
        p.remove(Key::Reminder(1));
        assert_eq!(p, Planner::default());
    }

    #[test]
    fn bad_calls_change_nothing() {
        let mut p = Planner::default();
        p.note("add", None, "Milk").unwrap();
        let before = p.clone();
        assert!(p.note("add", None, " ").is_err());
        assert!(p.note("update", Some(7), "x").is_err());
        assert!(p.note("add", None, &"y".repeat(MAX_TEXT + 1)).is_err());
        assert!(p.timer("start", None, "", None, Some(NOW)).is_err());
        assert!(p.timer("start", None, "", Some(0), Some(NOW)).is_err());
        assert!(p.timer("start", None, "", Some(60), None).is_err());
        assert!(p.reminder("add", None, "x", Some("2026-12-28T15:59"), Some(LOCAL)).is_err());
        assert!(p.reminder("add", None, "x", Some("tomorrow"), Some(LOCAL)).is_err());
        assert_eq!(p, before);
    }

    #[test]
    fn storage_is_bounded_and_round_trips() {
        let mut p = Planner::default();
        while p.note("add", None, "z").is_ok() {}
        assert_eq!(p.notes.len(), MAX_ITEMS);
        let mut p = Planner::default();
        while p.note("add", None, &"z".repeat(MAX_TEXT)).is_ok() {}
        assert_eq!(p.notes.len(), MAX_TOTAL / MAX_TEXT);
        p.timer("start", None, "tea", Some(60), Some(NOW)).unwrap();
        let json = serde_json::to_string(&p).unwrap();
        assert_eq!(serde_json::from_str::<Planner>(&json).unwrap(), p);
    }

    #[test]
    fn lists_notes_and_reminders_as_json() {
        let mut p = Planner::default();
        p.note("add", None, "Milk").unwrap();
        p.note("add", None, "Eggs").unwrap();
        p.reminder("add", None, "Bins", Some("2026-12-29T07:00"), Some(LOCAL)).unwrap();
        p.reminder("add", None, "Call Sam", Some("2026-12-28T17:30"), Some(LOCAL)).unwrap();
        p.due(NOW + 5400, ZONE);
        assert_eq!(
            serde_json::to_string(&p.listing()).unwrap(),
            r#"{"reminders":[{"id":2,"text":"Call Sam","at":"2026-12-28T17:30","missed":true},{"id":1,"text":"Bins","at":"2026-12-29T07:00","missed":false}],"notes":[{"id":2,"text":"Eggs"},{"id":1,"text":"Milk"}]}"#
        );
    }

    #[test]
    fn describes_everything() {
        let mut p = Planner::default();
        p.note("add", None, "Milk").unwrap();
        p.timer("start", None, "", Some(60), Some(NOW)).unwrap();
        assert_eq!(p.describe(NOW, ZONE), "Notes, by id:\n1: Milk\nRunning timers, by id:\n1: unnamed, 1:00 left\nReminders, by id:\nnone");
    }
}
