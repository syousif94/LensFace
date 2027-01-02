//! Icons for the scripts, drawn by the image model chosen on the setup page.
//!
//! A picture takes the model up to a minute or two and arrives as megabytes, so one thread draws them
//! one at a time, after the chat that asked is over: two encrypted connections at once want more
//! internal RAM than there is. It reads the reply as it arrives (`lens-icon`) and keeps a small PNG
//! beside the script. It also holds every icon at the size the list of scripts shows, so the render
//! thread never reads a file or decodes a picture.

use crate::library;
use crate::openrouter::{self, ApiError};
use crate::state::Shared;
use anyhow::{anyhow, bail, Result};
use face_core::lists::ICON;
use log::{info, warn};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// Room for the cipher's handshake and the picture's decoder.
const STACK: usize = 64 * 1024;

struct State {
    /// Scripts waiting for an icon, and what to ask the model for.
    jobs: VecDeque<(String, String)>,
    making: Option<String>,
    /// Why the last icon wasn't drawn.
    error: Option<String>,
    /// Each icon as the list shows it: `ICON` by `ICON` RGB.
    shown: Vec<(String, Vec<u8>)>,
}

static STATE: Mutex<State> = Mutex::new(State { jobs: VecDeque::new(), making: None, error: None, shown: Vec::new() });
static ASKED: Condvar = Condvar::new();

pub fn start(shared: Arc<Shared>) {
    // below a running script, which the decoding would otherwise hold up
    if let Err(e) = crate::spawn_psram_at("icons", STACK, 3, move || run(&shared)) {
        warn!("icons: {e}");
    }
}

/// Whether an image model is chosen, so icons can be drawn.
pub fn on(shared: &Shared) -> bool {
    let s = shared.settings.lock().unwrap();
    !s.models.image.is_empty() && !s.or_key.is_empty()
}

/// Draw an icon for the script `name` once no chat is on. `idea` is what it should show, when someone said.
pub fn draw(name: &str, description: &str, idea: &str) {
    let mut s = STATE.lock().unwrap();
    s.jobs.retain(|j| j.0 != name);
    s.jobs.push_back((name.to_string(), lens_icon::prompt(name, description, idea)));
    s.error = None;
    ASKED.notify_all();
}

/// After a script was saved: it gets an icon if it has none, or a new one if `idea` says what to show.
/// False if none will be drawn.
pub fn after_save(shared: &Shared, name: &str, description: &str, idea: &str) -> bool {
    let wanted = on(shared) && (!idea.trim().is_empty() || !library::icons().iter().any(|i| i.0 == name));
    if wanted {
        draw(name, description, idea);
    }
    wanted
}

/// The script is gone, and its icon with it.
pub fn forget(name: &str) {
    let mut s = STATE.lock().unwrap();
    s.jobs.retain(|j| j.0 != name);
    s.shown.retain(|i| i.0 != name);
}

/// The icons of these scripts for the list, where there is one.
pub fn shown(names: &[String]) -> Vec<Option<Vec<u8>>> {
    let s = STATE.lock().unwrap();
    names.iter().map(|n| s.shown.iter().find(|i| &i.0 == n).map(|i| i.1.clone())).collect()
}

/// For LensFlash: whether icons can be drawn, which are on their way, and why the last one failed.
pub fn report(shared: &Shared) -> Value {
    let s = STATE.lock().unwrap();
    let waiting: Vec<&str> = s.making.iter().map(String::as_str).chain(s.jobs.iter().map(|j| j.0.as_str())).collect();
    json!({ "model": on(shared), "drawing": waiting, "error": s.error })
}

fn run(shared: &Shared) {
    let _psram = crate::heap::psram();
    for (name, _) in library::icons() {
        if let Some(rgb) = library::icon(&name).and_then(|png| lens_icon::sized(&png, ICON)) {
            STATE.lock().unwrap().shown.push((name, rgb));
        }
    }
    loop {
        let (name, prompt) = {
            let mut s = STATE.lock().unwrap();
            loop {
                if let Some(job) = s.jobs.pop_front() {
                    s.making = Some(job.0.clone());
                    break job;
                }
                s = ASKED.wait(s).unwrap();
            }
        };
        let calm = || {
            let online = shared.net.lock().unwrap().sta_ip.is_some();
            online && !shared.busy.load(Ordering::Acquire) && !shared.updating.load(Ordering::Acquire)
        };
        // a few seconds of calm, so a chat that is between two turns isn't taken for over
        let mut quiet = 0;
        while quiet < 3 {
            std::thread::sleep(Duration::from_secs(1));
            quiet = if calm() { quiet + 1 } else { 0 };
        }
        let done = make(shared, &name, &prompt);
        let mut s = STATE.lock().unwrap();
        s.making = None;
        match done {
            Ok(rgb) => {
                info!("icons: drew one for {name}");
                s.shown.retain(|i| i.0 != name);
                s.shown.extend(rgb.map(|rgb| (name, rgb)));
            }
            Err(e) => {
                warn!("icons: none for {name}: {e}");
                s.error = Some(format!("No icon for {name}: {e}"));
            }
        }
    }
}

fn read(reply: &mut dyn std::io::Read) -> Result<Vec<u8>> {
    lens_icon::from_reply(reply).map_err(|e| anyhow!(e))
}

/// Ask the model, keep the icon, and return it as the list shows it.
fn make(shared: &Shared, name: &str, prompt: &str) -> Result<Option<Vec<u8>>> {
    if !library::catalog().scripts.iter().any(|s| s.0 == name) {
        // removed while it waited
        return Ok(None);
    }
    let (key, model) = {
        let s = shared.settings.lock().unwrap();
        (s.or_key.clone(), s.models.image.clone())
    };
    if key.is_empty() || model.is_empty() {
        bail!("no image model is chosen on the setup page");
    }
    let png = match openrouter::picture(&key, &model, prompt, false, read) {
        // the model takes no shape, quality or format: ask for whatever it makes
        Err(e) if e.downcast_ref::<ApiError>().is_some_and(|a| a.status == 400) => {
            info!("icons: {model} refused ({e}); asking again without options");
            openrouter::picture(&key, &model, prompt, true, read)?
        }
        other => other?,
    };
    let rgb = lens_icon::sized(&png, ICON);
    library::save_icon(name, png)?;
    Ok(rgb)
}
