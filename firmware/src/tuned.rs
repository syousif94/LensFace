//! The wake word's last two layers as the setup page tuned them to the owner's voice, kept in flash.
//!
//! They are 51 KB, too much for the settings store, so they have 64 KB of their own after the second
//! app slot (`wake` in partitions.csv). The place is read and written by address, not looked up in the
//! partition table, so a face updated over Wi-Fi from a firmware whose table lacked it has it too.

use anyhow::{bail, Result};
use esp_idf_svc::sys::{esp, esp_flash_erase_region, esp_flash_read, esp_flash_write};
use face_core::wake::{Net, Wake, MODEL};
use std::sync::atomic::{AtomicBool, Ordering};

static TUNED: AtomicBool = AtomicBool::new(false);

const AT: u32 = 0xC2_0000;
const SIZE: u32 = 0x1_0000;
const MAGIC: &[u8; 4] = b"LFT1";

fn hash(bytes: &[u8]) -> u32 {
    bytes.iter().fold(0x811c_9dc5u32, |h, b| (h ^ *b as u32).wrapping_mul(0x0100_0193))
}

/// What the layers before the tuned ones are: tuned layers only fit the network they were made for.
fn base() -> u32 {
    hash(&MODEL[..Net::tail(MODEL).map_or(0, |t| t.start)])
}

fn read(at: u32, buf: &mut [u8]) -> Result<()> {
    esp!(unsafe { esp_flash_read(core::ptr::null_mut(), buf.as_mut_ptr().cast(), at, buf.len() as u32) })?;
    Ok(())
}

/// The tuned layers, if there are any and they belong to this firmware's network.
fn load() -> Option<Vec<u8>> {
    let mut head = [0u8; 16];
    read(AT, &mut head).ok()?;
    let word = |i: usize| u32::from_le_bytes([head[i], head[i + 1], head[i + 2], head[i + 3]]);
    if &head[..4] != MAGIC || word(4) > SIZE - 16 || word(12) != base() {
        return None;
    }
    let mut tail = vec![0u8; word(4) as usize];
    read(AT + 16, &mut tail).ok()?;
    (hash(&tail) == word(8)).then_some(tail)
}

/// Whether the face is using layers tuned to its owner.
pub fn tuned() -> bool {
    TUNED.load(Ordering::Acquire)
}

/// The wake word to listen with: tuned if there is a tuning, else as shipped.
pub fn wake() -> Option<Wake> {
    let tuned = load().and_then(|tail| Net::with_tail(MODEL, &tail)).and_then(|blob| Net::parse(&blob));
    TUNED.store(tuned.is_some(), Ordering::Release);
    match tuned {
        Some(net) => {
            log::info!("wake word: tuned to the owner");
            Some(Wake::new(net))
        }
        None => Wake::built_in(),
    }
}

/// Keep `tail`, or with `None` go back to the network as shipped.
pub fn save(tail: Option<&[u8]>) -> Result<()> {
    if let Some(tail) = tail {
        if tail.len() as u32 > SIZE - 16 || Net::with_tail(MODEL, tail).and_then(|b| Net::parse(&b)).is_none() {
            bail!("these layers don't fit the face's network");
        }
    }
    esp!(unsafe { esp_flash_erase_region(core::ptr::null_mut(), AT, SIZE) })?;
    if let Some(tail) = tail {
        let mut all = Vec::with_capacity(16 + tail.len());
        all.extend_from_slice(MAGIC);
        all.extend_from_slice(&(tail.len() as u32).to_le_bytes());
        all.extend_from_slice(&hash(tail).to_le_bytes());
        all.extend_from_slice(&base().to_le_bytes());
        all.extend_from_slice(tail);
        esp!(unsafe { esp_flash_write(core::ptr::null_mut(), all.as_ptr().cast(), AT, all.len() as u32) })?;
        if load().as_deref() != Some(tail) {
            bail!("the flash didn't keep them");
        }
    }
    Ok(())
}
