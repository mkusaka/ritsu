//! Cheap process census for dedicated binaries, not isolation between tests.
use std::{
    alloc::{GlobalAlloc, Layout, System},
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub allocations: usize,
    pub reallocations: usize,
    pub bytes: usize,
    pub live: usize,
    pub blocks: usize,
}

impl Counts {
    pub fn calls(self) -> usize {
        self.allocations + self.reallocations
    }
}

pub struct Process;
static ALLOCATIONS: AtomicUsize = AtomicUsize::new(0);
static REALLOCATIONS: AtomicUsize = AtomicUsize::new(0);
static BYTES: AtomicUsize = AtomicUsize::new(0);
static LIVE: AtomicUsize = AtomicUsize::new(0);
static BLOCKS: AtomicUsize = AtomicUsize::new(0);

impl Process {
    /// Sample at a quiet point: concurrent calls can straddle these loads.
    pub fn snapshot() -> Counts {
        Counts {
            allocations: ALLOCATIONS.load(Relaxed),
            reallocations: REALLOCATIONS.load(Relaxed),
            bytes: BYTES.load(Relaxed),
            live: LIVE.load(Relaxed),
            blocks: BLOCKS.load(Relaxed),
        }
    }
}

// SAFETY: pass the original pointer, layout and size to System; no allocation in the meter.
unsafe impl GlobalAlloc for Process {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the original valid layout is passed to System.
        let ptr = unsafe { System.alloc(layout) };
        allocated(ptr, layout.size());
        ptr
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the original valid layout is passed to System.
        let ptr = unsafe { System.alloc_zeroed(layout) };
        allocated(ptr, layout.size());
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        LIVE.fetch_sub(layout.size(), Relaxed);
        BLOCKS.fetch_sub(1, Relaxed);
        // SAFETY: ptr and layout are the original allocation from System.
        unsafe { System.dealloc(ptr, layout) };
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        // SAFETY: the caller gives the original System allocation and a valid new size.
        let new = unsafe { System.realloc(ptr, layout, size) };
        if !new.is_null() {
            REALLOCATIONS.fetch_add(1, Relaxed);
            BYTES.fetch_add(size, Relaxed);
            LIVE.fetch_add(size.wrapping_sub(layout.size()), Relaxed);
        }
        new
    }
}

fn allocated(ptr: *mut u8, size: usize) {
    if !ptr.is_null() {
        ALLOCATIONS.fetch_add(1, Relaxed);
        BYTES.fetch_add(size, Relaxed);
        LIVE.fetch_add(size, Relaxed);
        BLOCKS.fetch_add(1, Relaxed);
    }
}
