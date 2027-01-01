//! The sleep of a thread that is not a worker, with a token that remembers a wake.
use crate::moving_core::sys::sync::{Condvar, Mutex};
#[path = "park_token.rs"]
mod park_token;
use park_token::{consume_wake, offer_wake};

#[derive(Default)]
pub(crate) struct Parker {
    woken: Mutex<bool>,
    bell: Condvar,
}

impl Parker {
    /// Sleep until `unpark` was called since the last return.
    pub(crate) fn park(&self) {
        let mut woken = self.woken.lock().unwrap();
        while !consume_wake(&mut woken) {
            woken = self.bell.wait(woken).unwrap();
        }
    }

    pub(crate) fn unpark(&self) {
        let first = offer_wake(&mut self.woken.lock().unwrap());
        if first {
            self.bell.notify_one();
        }
    }
}

#[cfg(all(test, not(ritsu_core_model)))]
mod tests {
    use super::*;

    #[test]
    fn early_unparks_are_remembered_and_consumed_once() {
        let parker = Parker::default();
        parker.unpark();
        parker.unpark();
        assert!(*parker.woken.lock().unwrap());
        parker.park();
        assert!(!*parker.woken.lock().unwrap());
    }
}
