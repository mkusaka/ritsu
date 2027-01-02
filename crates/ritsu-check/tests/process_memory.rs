#[path = "memory_support/process.rs"]
mod meter;

use meter::Process;
use std::{
    alloc::{alloc_zeroed, dealloc, handle_alloc_error, realloc, Layout},
    hint::black_box,
};

#[global_allocator]
static GLOBAL: Process = Process;

// This test has its own process census; nothing else may execute in its window.
#[test]
fn zeroed_grown_and_released() {
    let layout = Layout::array::<u8>(64).unwrap();
    let grown = Layout::array::<u8>(128).unwrap();
    let before = Process::snapshot();
    // SAFETY: layout is a valid, nonzero layout; allocation failure is handled below.
    let ptr = unsafe { alloc_zeroed(layout) };
    if ptr.is_null() {
        handle_alloc_error(layout);
    }
    let allocated = Process::snapshot();
    // SAFETY: ptr is the live allocation above; grown.size() is valid and alignment is unchanged.
    let ptr = unsafe { realloc(ptr, layout, grown.size()) };
    if ptr.is_null() {
        handle_alloc_error(grown);
    }
    let changed = Process::snapshot();
    // SAFETY: ptr is still live and refers to the new layout after successful realloc.
    unsafe { dealloc(black_box(ptr), grown) };
    let after = Process::snapshot();
    assert_eq!(allocated.allocations - before.allocations, 1);
    assert_eq!(changed.calls() - before.calls(), 2);
    assert_eq!(changed.reallocations - before.reallocations, 1);
    assert_eq!(changed.bytes - before.bytes, layout.size() + grown.size());
    assert_eq!(changed.live - before.live, grown.size());
    assert_eq!(changed.blocks - before.blocks, 1);
    assert_eq!((after.live, after.blocks), (before.live, before.blocks));
}
