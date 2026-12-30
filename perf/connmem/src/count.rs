//! Track one cohort, even when a different thread frees an allocation.
use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
    collections::BTreeMap,
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        Mutex,
    },
};

#[global_allocator]
static ALLOC: Census = Census;
struct Census;
thread_local! { static OWNER: Cell<&'static str> = const { Cell::new("task") }; }
static ON: AtomicBool = AtomicBool::new(false);
type Entry = (usize, usize, &'static str);
struct Log {
    live: [Entry; 2048],
    calls: usize,
    grows: usize,
    overflow: bool,
}
static LOG: Mutex<Log> = Mutex::new(Log {
    live: [(0, 0, ""); 2048],
    calls: 0,
    grows: 0,
    overflow: false,
});

pub fn owner(name: &'static str) {
    OWNER.set(name);
}
fn change(old: usize, new: usize, size: usize) {
    if !ON.load(Relaxed) {
        return;
    }
    let mut log = LOG.lock().unwrap();
    let mut name = OWNER.get();
    if old != 0 {
        if let Some(e) = log.live.iter_mut().find(|e| e.0 == old) {
            name = e.2;
            e.0 = 0;
        }
    }
    if new != 0 && name != "peer" {
        log.calls += 1;
        log.grows += usize::from(old != 0);
        if let Some(e) = log.live.iter_mut().find(|e| e.0 == 0) {
            *e = (new, size, name);
        } else {
            log.overflow = true;
        }
    }
}
// SAFETY: forward pointers, sizes and layouts unchanged. Accounting uses only
// addresses, no dereferences, formatting or heap storage in the allocator.
unsafe impl GlobalAlloc for Census {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(l) };
        change(0, p as usize, l.size());
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        change(p as usize, 0, 0);
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        let q = unsafe { System.realloc(p, l, n) };
        if !q.is_null() {
            change(p as usize, q as usize, n);
        }
        q
    }
}
pub fn start() {
    let mut log = LOG.lock().unwrap();
    log.live.fill((0, 0, ""));
    log.calls = 0;
    log.grows = 0;
    ON.store(true, Relaxed);
}
pub fn snapshot() -> (usize, usize) {
    let (live, calls, grows) = {
        let log = LOG.lock().unwrap();
        (log.live, log.calls, log.grows)
    };
    let mut hist = BTreeMap::new();
    let mut blocks = 0;
    let mut bytes = 0;
    for (addr, n, name) in live {
        if addr != 0 {
            bytes += n;
            blocks += 1;
            *hist.entry((name, n)).or_insert(0usize) += 1;
        }
    }
    println!("{bytes}/{blocks} {hist:?}");
    (calls, grows)
}
pub fn calls() -> (usize, usize) {
    let log = LOG.lock().unwrap();
    (log.calls, log.grows)
}
pub fn end((calls, grows): (usize, usize), warm: Option<(usize, usize)>) {
    ON.store(false, Relaxed);
    let log = LOG.lock().unwrap();
    assert!(!log.overflow);
    if let Some((start, reallocs)) = warm {
        let retained: usize = log.live.iter().filter(|e| e.0 != 0).map(|e| e.1).sum();
        print!(
            "after={retained} warm calls={} reallocs={} ",
            log.calls - start,
            log.grows - reallocs
        );
    }
    println!(
        "busy calls={} reallocs={}",
        log.calls - calls,
        log.grows - grows
    );
}
