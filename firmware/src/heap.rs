//! Where memory comes from. Rust's allocations go to the C heap, which keeps small ones in internal
//! RAM; that is scarce, and a script makes thousands of small ones. So everything a script's thread
//! allocates comes from PSRAM instead, whatever its size. So does what the assistant's threads allocate:
//! a chat builds its requests and reads the replies as thousands of small pieces, and with those in
//! internal RAM the cipher found none left for itself.

use esp_idf_svc::sys::{heap_caps_aligned_alloc, heap_caps_malloc, heap_caps_realloc, xTaskGetCurrentTaskHandle, MALLOC_CAP_SPIRAM};
use std::alloc::{GlobalAlloc, Layout, System};
use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicPtr, Ordering};

/// The tasks whose memory comes from PSRAM: a running script, one being checked, the assistant's two, and
/// the one that draws icons.
static TASKS: [AtomicPtr<c_void>; 6] = [const { AtomicPtr::new(null_mut()) }; 6];
/// What `malloc` aligns to on this chip.
const ALIGN: usize = 4;

pub struct Heap;

fn in_psram() -> bool {
    // no task has asked, which is nearly always: don't even look up the current one
    if TASKS.iter().all(|t| t.load(Ordering::Relaxed).is_null()) {
        return false;
    }
    let me = unsafe { xTaskGetCurrentTaskHandle() } as *mut c_void;
    TASKS.iter().any(|t| t.load(Ordering::Relaxed) == me)
}

unsafe impl GlobalAlloc for Heap {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        if in_psram() {
            let p = if l.align() <= ALIGN { heap_caps_malloc(l.size(), MALLOC_CAP_SPIRAM) } else { heap_caps_aligned_alloc(l.align(), l.size(), MALLOC_CAP_SPIRAM) };
            if !p.is_null() {
                return p.cast();
            }
        }
        System.alloc(l)
    }

    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        // `free` takes memory from either heap
        System.dealloc(p, l)
    }

    unsafe fn realloc(&self, p: *mut u8, l: Layout, size: usize) -> *mut u8 {
        if l.align() <= ALIGN && in_psram() {
            let q = heap_caps_realloc(p.cast(), size, MALLOC_CAP_SPIRAM);
            if !q.is_null() {
                return q.cast();
            }
        }
        System.realloc(p, l, size)
    }
}

/// While this lives, the calling thread's allocations come from PSRAM.
pub struct Psram(usize);

/// From here on this thread allocates in PSRAM. `None` when too many threads already do, which
/// leaves it on the usual heap.
pub fn psram() -> Option<Psram> {
    let me = unsafe { xTaskGetCurrentTaskHandle() } as *mut c_void;
    let slot = TASKS.iter().position(|t| t.compare_exchange(null_mut(), me, Ordering::AcqRel, Ordering::Relaxed).is_ok())?;
    Some(Psram(slot))
}

impl Drop for Psram {
    fn drop(&mut self) {
        TASKS[self.0].store(null_mut(), Ordering::Release);
    }
}
