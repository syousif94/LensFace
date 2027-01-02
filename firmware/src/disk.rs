//! Files in flash: chats, skills, scripts, their icons and what scripts save, in a FAT volume at `/d`.
//!
//! The volume is the 3.8 MB after the wake word's region. Firmware that arrives over Wi-Fi can't
//! change the partition table, so a face whose table has no `files` entry gets the same region
//! registered here by address (as `tuned.rs` reads and writes its own by address).
//!
//! Flash can only be touched from a thread whose stack is in internal RAM, and the assistant and
//! scripts run on stacks in PSRAM. So every read and write is done by one thread here, which the
//! others ask and wait for.

use anyhow::{anyhow, bail, Result};
use esp_idf_svc::sys::{
    esp, esp_partition_find_first, esp_partition_register_external, esp_partition_subtype_t_ESP_PARTITION_SUBTYPE_DATA_FAT, esp_partition_t,
    esp_partition_type_t_ESP_PARTITION_TYPE_DATA, esp_vfs_fat_mount_config_t, esp_vfs_fat_spiflash_mount_rw_wl, wl_handle_t,
};
use log::{info, warn};
use std::io::Write;
use std::sync::mpsc::{channel, Sender};
use std::sync::{Mutex, OnceLock};

const ROOT: &str = "/d";
const LABEL: &std::ffi::CStr = c"files";
const AT: usize = 0xC3_0000;
const SIZE: usize = 0x3D_0000;
/// Folders, made when the volume is first mounted.
pub const DIRS: [&str; 5] = ["chats", "skills", "scripts", "data", "icons"];
/// No file is larger than this; a bigger write is refused.
pub const MAX_FILE: usize = 256 * 1024;

enum Job {
    Read(String),
    Write(String, Vec<u8>),
    Append(String, Vec<u8>),
    Remove(String),
    /// File names and sizes in a folder.
    List(String),
}

enum Reply {
    Bytes(Option<Vec<u8>>),
    Done(Result<(), String>),
    Names(Vec<(String, u64)>),
}

static JOBS: OnceLock<Mutex<Sender<(Job, Sender<Reply>)>>> = OnceLock::new();

fn mount() -> Result<()> {
    unsafe {
        let (kind, fat) = (esp_partition_type_t_ESP_PARTITION_TYPE_DATA, esp_partition_subtype_t_ESP_PARTITION_SUBTYPE_DATA_FAT);
        if esp_partition_find_first(kind, fat, LABEL.as_ptr()).is_null() {
            let mut part: *const esp_partition_t = std::ptr::null();
            esp!(esp_partition_register_external(std::ptr::null_mut(), AT, SIZE, LABEL.as_ptr(), kind, fat, &mut part))?;
            info!("files: using flash at {AT:#x}, which the partition table doesn't list");
        }
        let config = esp_vfs_fat_mount_config_t { format_if_mount_failed: true, max_files: 4, allocation_unit_size: 4096, ..Default::default() };
        let mut handle: wl_handle_t = 0;
        esp!(esp_vfs_fat_spiflash_mount_rw_wl(c"/d".as_ptr(), LABEL.as_ptr(), &config, &mut handle))?;
    }
    for dir in DIRS {
        let _ = std::fs::create_dir(format!("{ROOT}/{dir}"));
    }
    Ok(())
}

fn path(rel: &str) -> String {
    format!("{ROOT}/{rel}")
}

fn work(job: Job) -> Reply {
    let text = |e: std::io::Error| e.to_string();
    match job {
        Job::Read(p) => Reply::Bytes(std::fs::read(path(&p)).ok()),
        Job::Write(p, bytes) => {
            // written beside the file and moved over it, so a power cut leaves the old one whole
            let (to, tmp) = (path(&p), path(&format!("{p}.new")));
            let done = std::fs::write(&tmp, &bytes).and_then(|()| {
                let _ = std::fs::remove_file(&to);
                std::fs::rename(&tmp, &to)
            });
            Reply::Done(done.map_err(text))
        }
        Job::Append(p, bytes) => {
            let done = std::fs::OpenOptions::new().create(true).append(true).open(path(&p)).and_then(|mut f| f.write_all(&bytes));
            Reply::Done(done.map_err(text))
        }
        Job::Remove(p) => Reply::Done(std::fs::remove_file(path(&p)).map_err(text)),
        Job::List(dir) => {
            let entries = std::fs::read_dir(path(&dir)).into_iter().flatten().flatten();
            let files = entries.filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                let meta = e.metadata().ok()?;
                (meta.is_file() && !name.ends_with(".new")).then_some((name, meta.len()))
            });
            Reply::Names(files.collect())
        }
    }
}

/// Mount the volume and start the thread that reads and writes it. Without it the face still works;
/// chats aren't kept and there are no skills or scripts.
pub fn start() {
    let (tx, rx) = channel::<(Job, Sender<Reply>)>();
    // the default stack is in internal RAM, as flash needs
    let spawned = std::thread::Builder::new().name("disk".into()).stack_size(12 * 1024).spawn(move || {
        let mounted = mount();
        match &mounted {
            Ok(()) => info!("files: mounted at {ROOT}"),
            Err(e) => warn!("files: no volume, so nothing is kept: {e}"),
        }
        for (job, reply) in rx {
            let _ = reply.send(if mounted.is_ok() {
                work(job)
            } else {
                match job {
                    Job::Read(_) => Reply::Bytes(None),
                    Job::List(_) => Reply::Names(Vec::new()),
                    _ => Reply::Done(Err("the face's file storage didn't start".into())),
                }
            });
        }
    });
    match spawned {
        Ok(_) => {
            let _ = JOBS.set(Mutex::new(tx));
        }
        Err(e) => warn!("files: {e}"),
    }
}

fn ask(job: Job) -> Option<Reply> {
    let (tx, rx) = channel();
    JOBS.get()?.lock().unwrap().send((job, tx)).ok()?;
    rx.recv().ok()
}

fn done(reply: Option<Reply>) -> Result<()> {
    match reply {
        Some(Reply::Done(Ok(()))) => Ok(()),
        Some(Reply::Done(Err(e))) => Err(anyhow!(e)),
        _ => bail!("the face's file storage didn't start"),
    }
}

pub fn read(rel: &str) -> Option<Vec<u8>> {
    match ask(Job::Read(rel.into())) {
        Some(Reply::Bytes(b)) => b,
        _ => None,
    }
}

pub fn write(rel: &str, bytes: Vec<u8>) -> Result<()> {
    if bytes.len() > MAX_FILE {
        bail!("{} bytes is too much to keep; the most is {MAX_FILE}", bytes.len());
    }
    done(ask(Job::Write(rel.into(), bytes)))
}

pub fn append(rel: &str, bytes: Vec<u8>) -> Result<()> {
    done(ask(Job::Append(rel.into(), bytes)))
}

pub fn remove(rel: &str) -> Result<()> {
    done(ask(Job::Remove(rel.into())))
}

/// The files in a folder, with their sizes.
pub fn list(dir: &str) -> Vec<(String, u64)> {
    match ask(Job::List(dir.into())) {
        Some(Reply::Names(n)) => n,
        _ => Vec::new(),
    }
}
