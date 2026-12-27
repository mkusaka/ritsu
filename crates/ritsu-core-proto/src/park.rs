//! The sleep of one worker, with a token that remembers a wake.
use crate::sys::sync::{Condvar, Mutex};
use std::time::Duration;

#[derive(Default)]
pub(crate) struct Parker {
    woken: Mutex<bool>,
    bell: Condvar,
}

impl Parker {
    /// Sleep until `unpark` was called since the last return, or the limit is over.
    /// Returns whether it was called.
    pub(crate) fn park(&self, limit: Option<Duration>) -> bool {
        let mut woken = self.woken.lock().unwrap();
        while !*woken {
            match limit {
                None => woken = self.bell.wait(woken).unwrap(),
                Some(limit) => {
                    woken = self.bell.wait_timeout(woken, limit).unwrap().0;
                    break;
                }
            }
        }
        std::mem::take(&mut *woken)
    }

    pub(crate) fn unpark(&self) {
        let first = !std::mem::replace(&mut *self.woken.lock().unwrap(), true);
        if first {
            self.bell.notify_one();
        }
    }
}
