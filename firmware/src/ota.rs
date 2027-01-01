//! Firmware updates over Wi-Fi, from this project's GitHub releases.
//!
//! The highest version among the releases tagged `v1.2.3` that carry `lensface-fw.bin` is compared
//! with the running version (other releases, such as the Mac flasher's, are passed over). When it is
//! newer, that file is streamed into the other app partition, checked, and the face
//! restarts into it. Nothing is looked up or downloaded until someone asks, from the menu on the
//! face or from the setup page.
//!
//! The work runs on a short-lived thread whose stack is in internal RAM, because it writes flash.

use crate::state::{Cmd, Shared};
use anyhow::{anyhow, bail, Result};
use esp_idf_svc::http::client::{Configuration, EspHttpConnection};
use esp_idf_svc::http::Method;
use esp_idf_svc::ota::EspOta;
use esp_idf_svc::sys::OTA_WITH_SEQUENTIAL_WRITES;
use face_core::AlertIcon;
use log::{info, warn};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// The GitHub repository whose releases carry the firmware.
pub const REPO: &str = "syousif94/LensFace";
/// The release file that is flashed: the app image, as `espflash save-image` writes it.
const ASSET: &str = "lensface-fw.bin";
const AGENT: &str = concat!("lensface-fw/", env!("CARGO_PKG_VERSION"));
const TIMEOUT: Duration = Duration::from_secs(30);
const MAX_JSON: usize = 512 * 1024;
/// TLS and flash writes both run on this stack.
const STACK: usize = 14 * 1024;

static RUNNING: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    /// Nothing has been looked up yet.
    #[default]
    Idle,
    Checking,
    /// The newest release is not newer than what is running.
    Current,
    /// A newer release exists, but the face was in a chat or ringing when it was found.
    Available,
    Installing,
    Failed,
}

/// What the menu and the setup page show about updates.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Update {
    pub phase: Phase,
    /// Tag of the newest release, once known.
    pub latest: Option<String>,
    /// How much of the download is written, while installing.
    pub percent: u8,
    pub error: Option<String>,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<Asset>,
}

impl Release {
    fn asset(&self) -> Option<&Asset> {
        self.assets.iter().find(|a| a.name == ASSET)
    }
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    size: usize,
}

/// `1.2.3` or `v1.2.3` as numbers; anything else (a pre-release suffix, say) is not a version.
fn version(s: &str) -> Option<[u32; 3]> {
    let mut parts = s.trim().trim_start_matches('v').split('.').map(|p| p.parse().ok());
    let v = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(v)
}

fn newer(tag: &str) -> bool {
    match (version(tag), version(env!("CARGO_PKG_VERSION"))) {
        (Some(new), Some(running)) => new > running,
        _ => false,
    }
}

/// The running firmware started properly, so the bootloader keeps it instead of going back to the
/// one before. Does nothing for firmware flashed over USB.
pub fn confirm() {
    match EspOta::new().and_then(|mut o| o.mark_running_slot_valid()) {
        Ok(()) => {}
        Err(e) => warn!("can't confirm this firmware: {e}"),
    }
}

/// Install an app image that the paired Mac sends: `size` bytes, handed over by `read`. The face
/// restarts into it afterwards (the caller's job, once it has answered).
pub fn receive(shared: &Shared, size: usize, mut read: impl FnMut(&mut [u8]) -> Result<usize>) -> Result<()> {
    if size < 64 * 1024 {
        bail!("That is too small to be firmware");
    }
    if shared.busy.load(Ordering::Acquire) {
        bail!("Busy: end the chat or the timer first");
    }
    if RUNNING.swap(true, Ordering::AcqRel) {
        bail!("Already updating");
    }
    shared.updating.store(true, Ordering::Release);
    let done = (|| {
        let mut ota = EspOta::new()?;
        let mut update = ota.initiate_update_with_known_size(OTA_WITH_SEQUENTIAL_WRITES as usize)?;
        let mut buf = vec![0u8; 4096];
        let (mut got, mut shown) = (0usize, u8::MAX);
        while got < size {
            let want = buf.len().min(size - got);
            let n = read(&mut buf[..want])?;
            if n == 0 {
                bail!("the upload stopped at {got} of {size} bytes");
            }
            got += n;
            update.write(&buf[..n])?;
            let tenth = (got as u64 * 10 / size as u64) as u8;
            if tenth != shown {
                shown = tenth;
                shared.push(Cmd::Loading(format!("Installing from the Mac... {}%", tenth * 10)));
            }
        }
        // checks the image before switching to it
        update.complete()?;
        Ok(())
    })();
    if done.is_err() {
        shared.updating.store(false, Ordering::Release);
        shared.push(Cmd::Overlay("none".into()));
    }
    RUNNING.store(false, Ordering::Release);
    done
}

/// Look for an update now and install it if there is one.
pub fn start(shared: &Arc<Shared>) -> Result<()> {
    if RUNNING.swap(true, Ordering::AcqRel) {
        bail!("Already looking for an update");
    }
    let sh = shared.clone();
    let spawned = std::thread::Builder::new().name("ota".into()).stack_size(STACK).spawn(move || {
        run(&sh);
        RUNNING.store(false, Ordering::Release);
    });
    if let Err(e) = spawned {
        RUNNING.store(false, Ordering::Release);
        bail!("Not enough memory to look for an update: {e}");
    }
    Ok(())
}

fn set(shared: &Shared, phase: Phase, error: Option<String>) {
    let mut u = shared.update.lock().unwrap();
    u.phase = phase;
    u.error = error;
    u.percent = 0;
}

fn run(shared: &Shared) {
    set(shared, Phase::Checking, None);
    let release = match latest() {
        Ok(r) => r,
        Err(e) => {
            warn!("update check failed: {e}");
            return set(shared, Phase::Failed, Some(e.to_string()));
        }
    };
    let Some((release, asset)) = release.as_ref().filter(|r| newer(&r.tag_name)).and_then(|r| Some((r, r.asset()?))) else {
        info!("firmware {} is the newest", env!("CARGO_PKG_VERSION"));
        return set(shared, Phase::Current, None);
    };
    let tag = release.tag_name.clone();
    shared.update.lock().unwrap().latest = Some(tag.clone());
    if shared.busy.load(Ordering::Acquire) {
        info!("firmware {tag} is available");
        return set(shared, Phase::Available, None);
    }

    info!("installing firmware {tag} ({} bytes)", asset.size);
    set(shared, Phase::Installing, None);
    shared.updating.store(true, Ordering::Release);
    match install(shared, &tag, asset) {
        Ok(()) => {
            info!("firmware {tag} installed, restarting");
            shared.push(Cmd::Alert(AlertIcon::Bang, format!("Updated to {tag}"), "Restarting...".into(), None));
            std::thread::sleep(Duration::from_secs(2));
            esp_idf_svc::hal::reset::restart();
        }
        Err(e) => {
            warn!("update to {tag} failed: {e}");
            shared.updating.store(false, Ordering::Release);
            shared.push(Cmd::Alert(AlertIcon::Bang, "Update failed".into(), e.to_string(), Some(6.0)));
            set(shared, Phase::Failed, Some(e.to_string()));
        }
    }
}

fn connect() -> Result<EspHttpConnection> {
    Ok(EspHttpConnection::new(&Configuration {
        crt_bundle_attach: Some(esp_idf_svc::sys::esp_crt_bundle_attach),
        timeout: Some(TIMEOUT),
        // the download is a redirect to a signed address about 1 KB long, which has to fit in a
        // header line coming in and in the request going out
        buffer_size: Some(4096),
        buffer_size_tx: Some(4096),
        ..Default::default()
    })?)
}

/// The firmware release with the highest version, or `None` when there are none yet. Drafts and
/// pre-releases don't count.
fn latest() -> Result<Option<Release>> {
    let mut conn = connect()?;
    let url = format!("https://api.github.com/repos/{REPO}/releases?per_page=20");
    conn.initiate_request(Method::Get, &url, &[("User-Agent", AGENT), ("Accept", "application/vnd.github+json")])?;
    conn.initiate_response()?;
    let status = conn.status();
    let mut body = Vec::new();
    let mut buf = vec![0u8; 2048];
    loop {
        let n = conn.read(&mut buf).map_err(|e| anyhow!("read: {e}"))?;
        if n == 0 {
            break;
        }
        if body.len() + n > MAX_JSON {
            bail!("GitHub's answer is larger than {MAX_JSON} bytes");
        }
        body.extend_from_slice(&buf[..n]);
    }
    match status {
        200 => {
            let all: Vec<Release> = serde_json::from_slice(&body)?;
            let firmware = all.into_iter().filter(|r| !r.draft && !r.prerelease && r.asset().is_some());
            Ok(firmware.filter_map(|r| Some((version(&r.tag_name)?, r))).max_by_key(|(v, _)| *v).map(|(_, r)| r))
        }
        404 => Ok(None),
        403 | 429 => bail!("GitHub is limiting requests from this network; try again in an hour"),
        s => bail!("GitHub answered {s}"),
    }
}

/// Stream the image into the other app partition and make it the one to start from.
fn install(shared: &Shared, tag: &str, asset: &Asset) -> Result<()> {
    let size = asset.size;
    if size == 0 {
        bail!("{ASSET} is empty");
    }
    let mut conn = connect()?;
    conn.initiate_request(Method::Get, &asset.browser_download_url, &[("User-Agent", AGENT), ("Accept", "application/octet-stream")])?;
    conn.initiate_response()?;
    if conn.status() != 200 {
        bail!("the download answered {}", conn.status());
    }
    let mut ota = EspOta::new()?;
    // erases as it writes; erasing the whole partition first would stall the download for too long
    let mut update = ota.initiate_update_with_known_size(OTA_WITH_SEQUENTIAL_WRITES as usize)?;
    let mut buf = vec![0u8; 4096];
    let (mut done, mut shown) = (0usize, u8::MAX);
    loop {
        let n = conn.read(&mut buf).map_err(|e| anyhow!("download: {e}"))?;
        if n == 0 {
            break;
        }
        done += n;
        if done > size {
            bail!("the download is larger than the release says");
        }
        update.write(&buf[..n])?;
        let percent = (done as u64 * 100 / size as u64) as u8;
        shared.update.lock().unwrap().percent = percent;
        if percent / 10 != shown {
            shown = percent / 10;
            shared.push(Cmd::Loading(format!("Updating to {tag}... {}%", shown * 10)));
        }
    }
    if done != size {
        bail!("the download stopped at {done} of {size} bytes");
    }
    // checks the image before switching to it
    update.complete()?;
    Ok(())
}
