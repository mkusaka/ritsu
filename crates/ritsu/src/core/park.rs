//! The sleep of a thread that is not a worker, with a token that remembers a wake.
use crate::sys::sync::{Condvar, Mutex};

#[derive(Default)]
pub(crate) struct Parker {
    woken: Mutex<bool>,
    bell: Condvar,
}

impl Parker {
    /// Sleep until `unpark` was called since the last return.
    pub(crate) fn park(&self) {
        let mut woken = self.woken.lock().unwrap();
        while !*woken {
            woken = self.bell.wait(woken).unwrap();
        }
        *woken = false;
    }

    pub(crate) fn unpark(&self) {
        let first = !std::mem::replace(&mut *self.woken.lock().unwrap(), true);
        if first {
            self.bell.notify_one();
        }
    }
}
