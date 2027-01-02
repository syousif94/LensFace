//! What is kept in files: the chats, the skills and scripts the assistant or the Mac app wrote, and the
//! scripts' icons.
//!
//! A skill is instructions the assistant reads when a task calls for them; only its name and one-line
//! description are in every request. A script is a program for `lens-script`. Both are named with
//! lower-case letters, digits and dashes, which is also their file name.

use crate::disk;
use anyhow::{anyhow, bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Mutex;

/// Chats kept; the oldest go when there are more.
const MAX_CHATS: usize = 60;
const MAX_SKILLS: usize = 40;
const MAX_SCRIPTS: usize = 40;
const MAX_INSTRUCTIONS: usize = 6000;
const MAX_DESCRIPTION: usize = 200;

/// One question and its answer.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Turn {
    /// Unix seconds.
    pub t: i64,
    pub q: String,
    pub a: String,
    /// What the assistant did on the way: searches, pages, commands on the Mac.
    pub tools: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Skill {
    pub description: String,
    pub instructions: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Script {
    pub description: String,
    pub code: String,
}

/// Names and descriptions, kept in memory: they go into every request to the model and onto the menu.
#[derive(Clone, Debug, Default)]
pub struct Catalog {
    pub skills: Vec<(String, String)>,
    pub scripts: Vec<(String, String)>,
    pub chats: usize,
}

static CATALOG: Mutex<Catalog> = Mutex::new(Catalog { skills: Vec::new(), scripts: Vec::new(), chats: 0 });

pub fn catalog() -> Catalog {
    CATALOG.lock().unwrap().clone()
}

/// Skills that come with the firmware; they can be read but not changed.
const BUILT_IN: [(&str, &str, &str); 1] =
    [("scripting", "How to write a script for the face's screen and hardware. Read it before writing or changing a script.", lens_script::GUIDE)];

/// Read the names and descriptions from the files. Call once the volume is mounted.
pub fn load() {
    let named = |dir: &str, describe: &dyn Fn(&[u8]) -> Option<String>| {
        let mut all: Vec<(String, String)> = disk::list(dir)
            .into_iter()
            .filter_map(|(file, _)| {
                let name = file.strip_suffix(".json")?.to_string();
                let description = disk::read(&format!("{dir}/{file}")).and_then(|b| describe(&b))?;
                Some((name, description))
            })
            .collect();
        all.sort();
        all
    };
    let skills = named("skills", &|b| serde_json::from_slice::<Skill>(b).ok().map(|s| s.description));
    let scripts = named("scripts", &|b| serde_json::from_slice::<Script>(b).ok().map(|s| s.description));
    let chats = chat_files().len();
    *CATALOG.lock().unwrap() = Catalog { skills, scripts, chats };
}

/// A name as it is kept, or why it can't be one.
pub fn name_of(name: &str) -> Result<String> {
    let name = name.trim().to_ascii_lowercase().replace([' ', '_'], "-");
    if name.is_empty() || name.len() > 24 || !name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
        bail!("a name is 1 to 24 lower-case letters, digits and dashes");
    }
    Ok(name)
}

fn one_line(s: &str, max: usize) -> String {
    let line = s.split_whitespace().collect::<Vec<_>>().join(" ");
    line.chars().take(max).collect()
}

// --- skills

pub fn built_in(name: &str) -> bool {
    BUILT_IN.iter().any(|b| b.0 == name)
}

/// Every skill's name and description, built-in ones first.
pub fn skills() -> Vec<(String, String, bool)> {
    let own = catalog().skills.into_iter().map(|(n, d)| (n, d, false));
    BUILT_IN.iter().map(|b| (b.0.to_string(), b.1.to_string(), true)).chain(own).collect()
}

pub fn skill(name: &str) -> Result<Skill> {
    if let Some(b) = BUILT_IN.iter().find(|b| b.0 == name) {
        return Ok(Skill { description: b.1.into(), instructions: b.2.into() });
    }
    let name = name_of(name)?;
    let bytes = disk::read(&format!("skills/{name}.json")).ok_or_else(|| anyhow!("there is no skill called {name}"))?;
    Ok(serde_json::from_slice(&bytes)?)
}

pub fn save_skill(name: &str, description: &str, instructions: &str) -> Result<String> {
    let name = name_of(name)?;
    if built_in(&name) {
        bail!("{name} comes with the face and can't be changed; use another name");
    }
    let description = one_line(description, MAX_DESCRIPTION);
    if description.is_empty() || instructions.trim().is_empty() {
        bail!("a skill needs a description and instructions");
    }
    if instructions.len() > MAX_INSTRUCTIONS {
        bail!("the instructions are {} characters; the most is {MAX_INSTRUCTIONS}", instructions.len());
    }
    let mut c = CATALOG.lock().unwrap();
    let known = c.skills.iter().position(|s| s.0 == name);
    if known.is_none() && c.skills.len() >= MAX_SKILLS {
        bail!("there are already {MAX_SKILLS} skills; remove one first");
    }
    disk::write(&format!("skills/{name}.json"), serde_json::to_vec(&Skill { description: description.clone(), instructions: instructions.trim().into() })?)?;
    match known {
        Some(i) => c.skills[i].1 = description,
        None => {
            c.skills.push((name.clone(), description));
            c.skills.sort();
        }
    }
    Ok(name)
}

pub fn remove_skill(name: &str) -> Result<()> {
    let name = name_of(name)?;
    if built_in(&name) {
        bail!("{name} comes with the face and can't be removed");
    }
    let mut c = CATALOG.lock().unwrap();
    let i = c.skills.iter().position(|s| s.0 == name).ok_or_else(|| anyhow!("there is no skill called {name}"))?;
    disk::remove(&format!("skills/{name}.json"))?;
    c.skills.remove(i);
    Ok(())
}

// --- scripts

pub fn script(name: &str) -> Result<Script> {
    let name = name_of(name)?;
    let bytes = disk::read(&format!("scripts/{name}.json")).ok_or_else(|| anyhow!("there is no script called {name}"))?;
    Ok(serde_json::from_slice(&bytes)?)
}

/// Keep a script. The caller has checked that it compiles.
pub fn save_script(name: &str, description: &str, code: &str) -> Result<String> {
    let name = name_of(name)?;
    let description = one_line(description, MAX_DESCRIPTION);
    let mut c = CATALOG.lock().unwrap();
    let known = c.scripts.iter().position(|s| s.0 == name);
    if known.is_none() && c.scripts.len() >= MAX_SCRIPTS {
        bail!("there are already {MAX_SCRIPTS} scripts; remove one first");
    }
    disk::write(&format!("scripts/{name}.json"), serde_json::to_vec(&Script { description: description.clone(), code: code.into() })?)?;
    match known {
        Some(i) => c.scripts[i].1 = description,
        None => {
            c.scripts.push((name.clone(), description));
            c.scripts.sort();
        }
    }
    Ok(name)
}

pub fn remove_script(name: &str) -> Result<()> {
    let name = name_of(name)?;
    let mut c = CATALOG.lock().unwrap();
    let i = c.scripts.iter().position(|s| s.0 == name).ok_or_else(|| anyhow!("there is no script called {name}"))?;
    disk::remove(&format!("scripts/{name}.json"))?;
    let _ = disk::remove(&format!("data/{name}.json"));
    let _ = disk::remove(&format!("icons/{name}.png"));
    c.scripts.remove(i);
    drop(c);
    crate::icons::forget(&name);
    Ok(())
}

/// A script's icon, as the PNG it is kept as.
pub fn icon(name: &str) -> Option<Vec<u8>> {
    disk::read(&format!("icons/{}.png", name_of(name).ok()?))
}

/// The scripts that have an icon, and its size in bytes.
pub fn icons() -> Vec<(String, u64)> {
    disk::list("icons").into_iter().filter_map(|(file, size)| Some((file.strip_suffix(".png")?.to_string(), size))).collect()
}

/// Keep an icon for a script, if the script is still there.
pub fn save_icon(name: &str, png: Vec<u8>) -> Result<()> {
    let c = CATALOG.lock().unwrap();
    if !c.scripts.iter().any(|s| s.0 == name) {
        bail!("there is no script called {name}");
    }
    disk::write(&format!("icons/{name}.png"), png)
}

/// What a script saved under `key`, as JSON.
pub fn saved(script: &str, key: &str) -> Option<String> {
    let all: Value = serde_json::from_slice(&disk::read(&format!("data/{script}.json"))?).ok()?;
    all.get(key).map(Value::to_string)
}

pub fn keep(script: &str, key: &str, json: &str) -> Result<()> {
    let file = format!("data/{script}.json");
    let mut all: Value = disk::read(&file).and_then(|b| serde_json::from_slice(&b).ok()).filter(Value::is_object).unwrap_or_else(|| json!({}));
    all[key] = serde_json::from_str(json)?;
    disk::write(&file, serde_json::to_vec(&all)?)
}

// --- chats

/// The chats' ids, which are the Unix time they began at, oldest first, with their sizes.
fn chat_files() -> Vec<(i64, u64)> {
    let mut all: Vec<(i64, u64)> = disk::list("chats").into_iter().filter_map(|(f, size)| Some((f.strip_suffix(".jl")?.parse().ok()?, size))).collect();
    all.sort();
    all
}

/// Add a turn to chat `id`, and drop the oldest chats once there are too many.
pub fn log(id: i64, turn: &Turn) {
    let Ok(mut line) = serde_json::to_vec(turn) else { return };
    line.push(b'\n');
    if let Err(e) = disk::append(&format!("chats/{id}.jl"), line) {
        log::warn!("chat not kept: {e}");
        return;
    }
    let files = chat_files();
    for (old, _) in files.iter().take(files.len().saturating_sub(MAX_CHATS)) {
        let _ = disk::remove(&format!("chats/{old}.jl"));
    }
    CATALOG.lock().unwrap().chats = files.len().min(MAX_CHATS);
}

pub fn chat(id: i64) -> Option<Vec<Turn>> {
    let bytes = disk::read(&format!("chats/{id}.jl"))?;
    Some(bytes.split(|b| *b == b'\n').filter_map(|l| serde_json::from_slice(l).ok()).collect())
}

/// Every chat, newest first: when it began, what it began with and how long it is.
pub fn chats() -> Vec<Value> {
    let list = chat_files().into_iter().rev().filter_map(|(id, bytes)| {
        let turns = chat(id)?;
        let title = turns.first().map_or(String::new(), |t| one_line(&t.q, 80));
        Some(json!({ "id": id.to_string(), "at": id, "title": title, "turns": turns.len(), "bytes": bytes }))
    });
    list.collect()
}

pub fn remove_chat(id: i64) -> Result<()> {
    disk::remove(&format!("chats/{id}.jl"))?;
    let mut c = CATALOG.lock().unwrap();
    c.chats = c.chats.saturating_sub(1);
    Ok(())
}

/// The last `n` turns, oldest first, for the history on the face.
pub fn recent(n: usize) -> Vec<Turn> {
    let mut turns: Vec<Turn> = Vec::new();
    for (id, _) in chat_files().into_iter().rev() {
        let mut chat = chat(id).unwrap_or_default();
        chat.extend(turns);
        turns = chat;
        if turns.len() >= n {
            break;
        }
    }
    turns.split_off(turns.len().saturating_sub(n))
}
