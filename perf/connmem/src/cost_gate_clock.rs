//! Linux cost-work linker shim. There is no override in product or test builds.
use libc::{c_int, clockid_t, timespec, CLOCK_MONOTONIC, CLOCK_REALTIME};
use std::{
    sync::atomic::{AtomicI32, Ordering::Relaxed},
    time::{Duration, Instant},
};

const FIXED: i32 = 500_000_000;
static NANOS: AtomicI32 = AtomicI32::new(-1);

unsafe extern "C" {
    fn __real_clock_gettime(clock: clockid_t, out: *mut timespec) -> c_int;
}

#[unsafe(no_mangle)]
unsafe extern "C" fn __wrap_clock_gettime(clock: clockid_t, out: *mut timespec) -> c_int {
    let ns = NANOS.load(Relaxed);
    if ns >= 0 && matches!(clock, CLOCK_MONOTONIC | CLOCK_REALTIME) && !out.is_null() {
        // SAFETY: callers of clock_gettime supply a writable timespec.
        unsafe {
            out.write(timespec {
                tv_sec: 1_700_000_000 + (ns / 1_000_000_000) as libc::time_t,
                tv_nsec: (ns % 1_000_000_000).into(),
            });
        }
        0
    } else {
        // SAFETY: the call and arguments are unchanged.
        unsafe { __real_clock_gettime(clock, out) }
    }
}

pub(super) fn install() {
    let phase = std::env::var("COST_GATE_PHASE").unwrap();
    let planted = match phase.as_str() {
        "before" => 999_999_999,
        "after" => 1_000_000_001,
        _ => panic!("unknown cost gate clock phase"),
    };
    // Read both sides through std, not through the shim alone: this refuses
    // a binary whose Instant::now bypasses the linker's wrap.
    NANOS.store(0, Relaxed);
    let origin = Instant::now();
    NANOS.store(planted, Relaxed);
    assert_eq!(
        Instant::now().duration_since(origin),
        Duration::from_nanos(planted as u64)
    );
    NANOS.store(FIXED, Relaxed);
    assert_eq!(
        Instant::now().duration_since(origin),
        Duration::new(0, FIXED as u32)
    );
    println!("clock,{phase},{FIXED}");
}
