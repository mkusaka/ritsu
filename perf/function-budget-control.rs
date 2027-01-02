// Qualification only: two release builds move costs without changing the operation total.
#[cfg(count_heap)]
#[allow(dead_code)]
#[path = "../crates/scopebudget/src/process.rs"]
mod meter;

use std::{
    hint::black_box,
    io::{self, Read, Write},
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
};

#[cfg(count_heap)]
#[global_allocator]
static ALLOC: meter::Process = meter::Process;
static ATOMIC: AtomicUsize = AtomicUsize::new(0);

#[inline(always)]
fn price(busy: bool, input: &mut std::fs::File) {
    if busy {
        black_box(Box::new(black_box(5_usize)));
        black_box(ATOMIC.fetch_add(1, Relaxed));
        let mut buf = [0];
        assert_eq!(input.read(&mut buf).unwrap(), 1);
        assert_eq!(buf, [b't']);
    }
}

#[inline(never)]
fn primary(input: &mut std::fs::File) {
    price(black_box(cfg!(moved)), input);
    black_box(1);
}

#[inline(never)]
fn sibling(input: &mut std::fs::File) {
    price(black_box(!cfg!(moved)), input);
    black_box(2);
}

#[cfg(not(moved))]
#[inline(never)]
fn old_name() {
    black_box(3);
}

#[cfg(moved)]
#[inline(never)]
fn new_name() {
    black_box(3);
}

#[cfg_attr(moved, inline(always))]
#[cfg_attr(not(moved), inline(never))]
fn leaf() {
    black_box(4);
}

#[inline(never)]
fn generic<T>(value: T) {
    black_box(value);
    for _ in 0..std::mem::size_of::<T>() {
        black_box(ATOMIC.fetch_add(1, Relaxed));
    }
}

#[inline(never)]
fn gate_window(input: &mut std::fs::File, n: usize) {
    for _ in 0..n {
        primary(input);
        sibling(input);
        #[cfg(not(moved))]
        old_name();
        #[cfg(moved)]
        new_name();
        leaf();
        generic(7_u8);
        generic(8_u16);
    }
    black_box(());
}

fn main() {
    let args: Vec<_> = std::env::args().collect();
    let n = args[3].parse().unwrap();
    let mut input = std::fs::File::open(std::env::var_os("COST_GATE_FILE").unwrap()).unwrap();
    // Exercise the same allocator site before collection too; calls= is not the window count.
    primary(&mut input);
    sibling(&mut input);
    let mut stdout = io::stdout().lock();
    writeln!(
        stdout,
        "clock,{},500000000",
        std::env::var("COST_GATE_PHASE").unwrap()
    )
    .unwrap();
    writeln!(stdout, "costgate:start").unwrap();
    stdout.flush().unwrap();
    #[cfg(count_heap)]
    let before = meter::Process::snapshot();
    gate_window(&mut input, n);
    #[cfg(count_heap)]
    let after = meter::Process::snapshot();
    writeln!(stdout, "costgate:end").unwrap();
    #[cfg(count_heap)]
    for (unit, count) in [
        ("allocations", after.allocations - before.allocations),
        ("reallocations", after.reallocations - before.reallocations),
        ("bytes", after.bytes - before.bytes),
    ] {
        writeln!(stdout, "count,{unit},{count}").unwrap();
    }
    writeln!(stdout, "ok,{},{},{}", args[1], args[2], n).unwrap();
}
