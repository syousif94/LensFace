//! Lays out what to write for a whole-flash firmware image (bootloader at 0, partition table at
//! 0x8000, as `espflash save-image --merge` writes).

use anyhow::{bail, Result};
use std::ops::Range;

pub const SECTOR: usize = 4096;
const TABLE: usize = 0x8000;
/// The ESP32-S3's number in an image header.
const CHIP_ID: u16 = 9;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Partition {
    pub name: String,
    pub kind: u8,
    pub subtype: u8,
    pub offset: usize,
    pub size: usize,
}

/// What to do to the flash for one image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// Runs of the image to write, as byte ranges of it; each starts at the same offset in flash.
    pub write: Vec<Range<usize>>,
    /// Areas to erase and leave blank.
    pub erase: Vec<Range<usize>>,
}

fn word(image: &[u8], at: usize) -> usize {
    u32::from_le_bytes([image[at], image[at + 1], image[at + 2], image[at + 3]]) as usize
}

/// The partition table of a whole-flash image.
pub fn partitions(image: &[u8]) -> Vec<Partition> {
    let mut found = Vec::new();
    let mut at = TABLE;
    while at + 32 <= image.len() && image[at..at + 2] == [0xAA, 0x50] {
        let name = &image[at + 12..at + 28];
        let end = name.iter().position(|&b| b == 0).unwrap_or(name.len());
        found.push(Partition {
            name: String::from_utf8_lossy(&name[..end]).into_owned(),
            kind: image[at + 2],
            subtype: image[at + 3],
            offset: word(image, at + 4),
            size: word(image, at + 8),
        });
        at += 32;
    }
    found
}

/// Checks that `image` is a whole-flash ESP32-S3 image and lays out what to write.
///
/// Blank (all 0xFF) sectors before the app are left out, so they are neither erased nor written
/// and the face's saved settings survive. Two areas are erased on top of the image: the record of
/// which app slot to start, so the face starts the firmware just written and not one a Wi-Fi
/// update left in the other slot, and with `erase_settings` the settings.
pub fn plan(image: &[u8], erase_settings: bool) -> Result<Plan> {
    if image.len() <= TABLE + 32 {
        bail!("This is not a LensFace firmware image: the file is too small.");
    }
    if image[0] != 0xE9 {
        bail!("This is not a LensFace firmware image: it has no bootloader at the start.");
    }
    if u16::from_le_bytes([image[12], image[13]]) != CHIP_ID {
        bail!("This is not a LensFace firmware image: it was built for another chip.");
    }
    let megabytes = match image[3] >> 4 {
        n @ 0..=5 => 1usize << n,
        _ => bail!("This is not a LensFace firmware image: its flash size is unknown."),
    };
    let flash = megabytes << 20;
    if image.len() > flash {
        bail!("This is not a LensFace firmware image: it is larger than the flash.");
    }
    let table = partitions(image);
    if table.is_empty() {
        bail!("This file has no partition table. Use lensface-full.bin, not the update file lensface-fw.bin.");
    }
    if table.iter().any(|p| p.size == 0 || p.offset + p.size > flash) {
        bail!("This is not a LensFace firmware image: its partition table does not fit the flash.");
    }
    let app = match table.iter().filter(|p| p.kind == 0).map(|p| p.offset).min() {
        Some(app) if app % SECTOR == 0 && app < image.len() && image[app] == 0xE9 => app,
        _ => bail!("This is not a LensFace firmware image: it has no app."),
    };

    let mut write = Vec::new();
    let mut start = None;
    for lower in (0..=app).step_by(SECTOR) {
        let blank = lower == app || image[lower..lower + SECTOR].iter().all(|&b| b == 0xFF);
        if !blank && start.is_none() {
            start = Some(lower);
        }
        if blank {
            if let Some(from) = start.take() {
                write.push(from..lower);
            }
        }
    }
    // The app goes in whole: a blank sector inside it still has to be erased.
    write.push(app..image.len());

    let erase = table
        .iter()
        .filter(|p| p.kind == 1 && (p.subtype == 0 || (erase_settings && p.subtype == 2)))
        .map(|p| p.offset..p.offset + p.size)
        .filter(|e| !write.iter().any(|w| w.start < e.end && e.start < w.end))
        .collect();
    Ok(Plan { write, erase })
}

#[cfg(test)]
pub mod tests {
    use super::*;

    fn entry(name: &str, kind: u8, subtype: u8, offset: u32, size: u32) -> Vec<u8> {
        let mut e = vec![0xAA, 0x50, kind, subtype];
        e.extend(offset.to_le_bytes());
        e.extend(size.to_le_bytes());
        e.extend(name.bytes());
        e.resize(32, 0);
        e
    }

    /// An image laid out like a merged one: bootloader, partition table, blank settings, app.
    pub fn image() -> Vec<u8> {
        let mut image = vec![0xFFu8; 0x24F37];
        let fill = |image: &mut Vec<u8>, range: Range<usize>| {
            for i in range {
                image[i] = (i.wrapping_mul(31).wrapping_add(i >> 8)) as u8;
            }
        };
        fill(&mut image, 0..0x51B0);
        image[..4].copy_from_slice(&[0xE9, 0x03, 0x02, 0x40]);
        image[12..14].copy_from_slice(&[0x09, 0x00]);
        let table = [
            entry("nvs", 1, 2, 0x9000, 0x6000),
            entry("phy_init", 1, 1, 0xF000, 0x1000),
            entry("otadata", 1, 0, 0x10000, 0x2000),
            entry("ota_0", 0, 0x10, 0x20000, 0x600000),
            entry("ota_1", 0, 0x11, 0x620000, 0x600000),
        ]
        .concat();
        image[0x8000..0x8000 + table.len()].copy_from_slice(&table);
        fill(&mut image, 0x20000..0x24F37);
        image[0x20000] = 0xE9;
        // a blank sector inside the app
        image[0x22000..0x23000].fill(0xFF);
        image
    }

    #[test]
    fn writes_bootloader_table_and_app_and_clears_the_slot_record() {
        let image = image();
        let plan = plan(&image, false).unwrap();
        assert_eq!(plan.write, vec![0..0x6000, 0x8000..0x9000, 0x20000..0x24F37]);
        assert_eq!(plan.erase, vec![0x10000..0x12000]);
    }

    #[test]
    fn settings_are_erased_only_on_request() {
        let plan = plan(&image(), true).unwrap();
        assert_eq!(plan.erase, vec![0x9000..0xF000, 0x10000..0x12000]);
    }

    #[test]
    fn other_files_are_refused() {
        let image = image();
        assert!(plan(&image[0x20000..], false).is_err(), "an app-only image");
        let mut other = image.clone();
        other[12] = 0;
        assert!(plan(&other, false).is_err(), "an image for another chip");
        assert!(plan(&image[..0x9000], false).is_err(), "an image without an app");
        assert!(plan(b"hello", false).is_err());
    }

    #[test]
    fn reads_the_partition_table() {
        let table = partitions(&image());
        assert_eq!(table.len(), 5);
        assert_eq!((table[2].name.as_str(), table[2].offset, table[2].size), ("otadata", 0x10000, 0x2000));
    }
}

#[cfg(test)]
mod released {
    /// Run with LENSFACE_IMAGE=<lensface-full.bin> to check a real image.
    #[test]
    fn a_real_image_plans() {
        let Ok(path) = std::env::var("LENSFACE_IMAGE") else { return };
        let image = std::fs::read(path).unwrap();
        let plan = super::plan(&image, false).unwrap();
        println!("write {:x?} erase {:x?}", plan.write, plan.erase);
        assert_eq!(plan.write.first().map(|r| r.start), Some(0));
        assert_eq!(plan.write.last().map(|r| (r.start, r.end)), Some((0x20000, image.len())));
        assert_eq!(plan.erase, vec![0x10000..0x12000]);
    }
}
