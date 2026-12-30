//! Shuttle chooses random orders of many threads, with sequentially consistent
//! memory.
#![allow(unused_imports, unused_macros, dead_code)]

pub(crate) use shuttle::{sync, thread_local};

#[path = "native.rs"]
pub(crate) mod native;
// Shuttle does not look for races on plain memory.
pub(crate) use native::cell;

pub(crate) mod thread {
    pub(crate) use shuttle::thread::{
        current, park, park_timeout, spawn, yield_now, Builder, JoinHandle, Thread,
    };
}

pub(crate) mod hint {
    pub(crate) use shuttle::hint::spin_loop;

    pub(crate) const fn spins(wanted: u16) -> u16 {
        if wanted > 4 {
            4
        } else {
            wanted
        }
    }
}

#[path = "still_clock.rs"]
pub(crate) mod time;

pub(crate) mod random {
    pub(crate) fn seed() -> u64 {
        use shuttle::rand::RngCore;
        shuttle::rand::thread_rng().next_u64()
    }
}
