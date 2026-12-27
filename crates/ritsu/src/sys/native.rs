//! The standard library.
// The task core and the remaining types move here one by one.
#![allow(unused_imports, unused_macros, dead_code)]

pub(crate) use std::sync;

pub(crate) mod cell {
    /// A cell whose accesses are visible to the race detector of a model.
    #[derive(Default)]
    #[repr(transparent)]
    pub(crate) struct UnsafeCell<T>(std::cell::UnsafeCell<T>);

    impl<T> UnsafeCell<T> {
        #[inline(always)]
        pub(crate) const fn new(value: T) -> Self {
            Self(std::cell::UnsafeCell::new(value))
        }
        /// Read through the pointer inside the closure only.
        #[inline(always)]
        pub(crate) fn with<R>(&self, read: impl FnOnce(*const T) -> R) -> R {
            read(self.0.get())
        }
        /// Write through the pointer inside the closure only.
        #[inline(always)]
        pub(crate) fn with_mut<R>(&self, write: impl FnOnce(*mut T) -> R) -> R {
            write(self.0.get())
        }
        #[inline(always)]
        pub(crate) fn into_inner(self) -> T {
            self.0.into_inner()
        }
    }
}

pub(crate) mod thread {
    pub(crate) use std::thread::{
        current, park, park_timeout, spawn, yield_now, Builder, JoinHandle, Thread,
    };
}

pub(crate) use std::thread_local;

pub(crate) mod hint {
    pub(crate) use std::hint::spin_loop;

    /// How often to repeat a spin loop whose result is only advice.
    #[inline(always)]
    pub(crate) const fn spins(wanted: u16) -> u16 {
        wanted
    }
}

pub(crate) mod time {
    pub(crate) use std::time::Instant;

    #[inline(always)]
    pub(crate) fn now() -> Instant {
        Instant::now()
    }
}

pub(crate) mod random {
    /// A seed that differs between calls. Not for secrets.
    pub(crate) fn seed() -> u64 {
        use std::hash::{BuildHasher, RandomState};
        RandomState::new().hash_one(0u8)
    }
}
