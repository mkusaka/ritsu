//! Loom explores every order, with the weak memory of C11.
#![allow(unused_imports, unused_macros, dead_code)]

pub(crate) use loom::{sync, thread_local};

pub(crate) mod cell {
    pub(crate) use loom::cell::UnsafeCell;
}

pub(crate) mod thread {
    pub(crate) use loom::thread::{current, park, spawn, yield_now, Builder, JoinHandle, Thread};

    pub(crate) fn park_timeout(_: std::time::Duration) {
        park();
    }
}

pub(crate) mod hint {
    pub(crate) use loom::hint::spin_loop;

    pub(crate) const fn spins(wanted: u16) -> u16 {
        // Each turn multiplies the orders to explore.
        if wanted > 1 {
            1
        } else {
            wanted
        }
    }
}

#[path = "still_clock.rs"]
pub(crate) mod time;

pub(crate) mod random {
    pub(crate) fn seed() -> u64 {
        0
    }
}
