//! Compiled to IR only. GenMC supplies the thread and assertion ABI.
#![allow(dead_code)]

use std::ffi::{c_char, c_void};
use std::ptr::null_mut;
#[cfg(any(park, seat))]
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};

unsafe extern "C" {
    fn __VERIFIER_thread_create(
        attr: *const c_void,
        start: extern "C" fn(*mut c_void) -> *mut c_void,
        arg: *mut c_void,
    ) -> i32;
    fn __VERIFIER_thread_join(id: i64) -> *mut c_void;
    fn __VERIFIER_assert_fail(msg: *const c_char, file: *const c_char, line: i32);
}

fn check(ok: bool, message: &std::ffi::CStr) {
    if !ok {
        unsafe { __VERIFIER_assert_fail(message.as_ptr(), c"genmc.rs".as_ptr(), 0) }
    }
}

extern "C" fn publisher(_: *mut c_void) -> *mut c_void {
    model::send();
    null_mut()
}

#[unsafe(no_mangle)]
pub extern "C" fn main() -> i32 {
    model::init();
    let thread = unsafe { __VERIFIER_thread_create(null_mut(), publisher, null_mut()) };
    #[cfg(task_join)]
    let worker = unsafe { __VERIFIER_thread_create(null_mut(), model::worker, null_mut()) };
    model::observe();
    #[cfg(task_join)]
    unsafe {
        __VERIFIER_thread_join(worker.into())
    };
    unsafe { __VERIFIER_thread_join(thread.into()) };
    0
}

#[cfg(site)]
mod model {
    use super::check;
    use std::sync::atomic::{Ordering::*, *};

    pub fn init() {}
    include!("site.rs");
}

#[cfg(park)]
mod model {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
    type Bits<'a> = &'a AtomicU64;
    type Word<'a> = &'a AtomicU8;
    type Bed<'a> = &'a AtomicBool;
    mod publication;
    mod sleep;
    mod token;
    use publication::Queued;

    static BITS: AtomicU64 = AtomicU64::new(0);
    static WORD: AtomicU8 = AtomicU8::new(token::EMPTY);
    static BED: AtomicBool = AtomicBool::new(false);
    static DATA: AtomicU8 = AtomicU8::new(0);

    pub fn init() {
        token::arm(&mut &BITS, 0);
    }

    pub fn send() {
        DATA.store(7, Relaxed);
        let queued = Queued::at(0).after_unlock(());
        if let Ok(wake) = sleep::tell(&mut &BITS, queued) {
            if let Some(ring) = sleep::set_token(&mut &WORD, wake.worker) {
                check(sleep::find(&BED, ring).in_queue, c"wrong bell");
            }
        } else {
            check(false, c"missed arm");
        }
    }

    pub fn observe() {
        sleep::make_bed(&mut &BED, true);
        let parked = token::try_park(&mut &WORD);
        // A timed wait may return before the set.
        let notified = token::take(&mut &WORD);
        check(parked || notified, c"lost notification");
        if notified {
            check(DATA.load(Relaxed) == 7, c"stale token");
        }
    }
}

#[cfg(seat)]
mod model {
    use super::*;
    use std::sync::atomic::{
        AtomicU64,
        Ordering::{AcqRel, Acquire},
    };
    include!("part.rs");

    struct Stock {
        parts: [Part; 1],
        batch: usize,
    }
    static STOCK: Stock = Stock {
        parts: [Part(AtomicU64::new(0))],
        batch: 1,
    };
    static DATA: AtomicU8 = AtomicU8::new(0);

    pub fn init() {}

    pub fn send() {
        DATA.store(7, Relaxed);
        let stock = &STOCK;
        let part = 0;
        check(include!("give.rs"), c"lost return");
    }

    pub fn observe() {
        let part = &STOCK.parts[0];
        if part.take() {
            check(part.look() == 1 << 32, c"lost version");
            check(DATA.load(Relaxed) == 7, c"stale seat");
        }
    }
}

// Linux std futex mutex, with no kernel calls on the checked path.
#[cfg(any(oneshot, task_join))]
use std::{hint, sync};
#[cfg(task_join)]
mod moving_core {
    pub use crate::model::state;
    pub mod sys {
        pub use std::sync;
    }
}
#[cfg(any(oneshot, task_join))]
mod sys {
    pub mod sync {
        pub mod futex {
            pub type SmallFutex = std::sync::atomic::AtomicU32;
            pub type SmallPrimitive = u32;
            pub fn futex_wait(_: &SmallFutex, _: u32, _: Option<std::time::Duration>) {
                crate::check(false, c"unexpected wait");
            }
            pub fn futex_wake(_: &SmallFutex) {
                crate::check(false, c"unexpected wake");
            }
        }
    }
}

#[cfg(task_join)]
mod model {
    use super::*;
    use std::mem::MaybeUninit;
    use std::sync::atomic::{AtomicBool, AtomicU8, Ordering::Relaxed};

    #[allow(unused_imports)]
    mod futex;
    pub mod state;
    mod word;
    use state::Op;
    use word::Word;

    static LOCK: futex::Mutex = futex::Mutex::new();
    // Project one movable queue entry. Relaxed accesses add no publication
    // edge and let the weakened control report the stale payload itself.
    static QUEUE: AtomicBool = AtomicBool::new(false);
    static mut RIGHT: MaybeUninit<Word<(), ()>> = MaybeUninit::uninit();
    static INPUT: AtomicU8 = AtomicU8::new(0);
    static OUTPUT: AtomicU8 = AtomicU8::new(0);

    pub fn init() {
        unsafe { (&raw mut RIGHT).write(MaybeUninit::new(Word::new())) };
    }

    fn right() -> &'static Word<(), ()> {
        // Main initializes this before starting either thread.
        unsafe { &*(&raw const RIGHT).cast() }
    }

    pub fn send() {
        if LOCK.try_lock() {
            INPUT.store(7, Relaxed);
            QUEUE.store(true, Relaxed);
            unsafe { LOCK.unlock() };
        }
    }

    pub extern "C" fn worker(_: *mut c_void) -> *mut c_void {
        if LOCK.try_lock() {
            let task = QUEUE.load(Relaxed);
            QUEUE.store(false, Relaxed);
            unsafe { LOCK.unlock() };
            if task {
                let old = right().load();
                check(state::can_begin(old), c"wrong execution right");
                if right().try_apply(Op::Begin, old).is_ok() {
                    let input = INPUT.load(Relaxed);
                    check(input == 7, c"stale submission");
                    OUTPUT.store(input + 1, Relaxed);
                    right().apply(Op::Finish);
                }
            }
        }
        null_mut()
    }

    pub fn observe() {
        if state::is_done(right().apply(Op::Join)) {
            check(OUTPUT.load(Relaxed) == 8, c"stale completion");
        }
    }
}

#[cfg(oneshot)]
mod model {
    use super::*;
    use std::cell::UnsafeCell;
    mod steps;
    mod transitions;
    mod waiter;
    use transitions::{close, publish, take, Slot, TryTakeError};
    use waiter::{claim, register};

    // The negative control removes the only use of Release in std.
    #[allow(unused_imports)]
    mod mutex;
    static LOCK: mutex::Mutex = mutex::Mutex::new();
    struct Shared(UnsafeCell<(Slot<u8>, Option<()>)>);
    // The two accesses below require successful fast-path acquisition.
    unsafe impl Sync for Shared {}
    static CELL: Shared = Shared(UnsafeCell::new((Slot::Empty, None)));

    pub fn init() {}

    pub fn send() {
        if LOCK.try_lock() {
            let (slot, waiter) = unsafe { &mut *CELL.0.get() };
            let (result, _) = steps::complete(slot, waiter, 7);
            check(result.is_ok(), c"send failed");
            unsafe { LOCK.unlock() };
        }
    }

    pub fn observe() {
        if LOCK.try_lock() {
            let (slot, waiter) = unsafe { &mut *CELL.0.get() };
            let (result, _, _) = steps::poll_once(slot, waiter, ());
            check(
                matches!(result, Ok(7) | Err(TryTakeError::Empty)),
                c"bad slot",
            );
            unsafe { LOCK.unlock() };
        }
    }
}
