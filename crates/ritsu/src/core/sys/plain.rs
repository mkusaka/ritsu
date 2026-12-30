//! An event queue without sources, for systems whose sockets have a driver of their own. On Windows
//! that is the thread of async-io, which `ritsu` uses. It wakes a task as any other thread does.
use super::Event;
use std::{
    io,
    sync::{Condvar, Mutex, PoisonError},
    time::Instant,
};

#[derive(Default)]
pub struct Queue {
    /// Stays until a wait takes it.
    rung: Mutex<bool>,
    bell: Condvar,
}

/// There are no raw events.
pub struct Buffer;

impl Queue {
    pub fn new() -> io::Result<Self> {
        Ok(Self::default())
    }

    #[cfg(all(miri, target_os = "macos"))]
    pub fn add(&self, _: &impl std::os::fd::AsFd, _: u64) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }

    #[cfg(all(miri, target_os = "macos"))]
    pub fn delete(&self, _: &impl std::os::fd::AsFd) {}

    pub fn buffer(_: usize) -> Buffer {
        Buffer
    }

    /// See the version for epoll. A wait that has begun has to be ended for a new first timer.
    pub fn set_alarm(&self, _: impl FnOnce() -> Option<Instant>) -> bool {
        false
    }

    /// Wait for a call of `notify`, the first timer or the limit. `look` does not wait.
    pub fn wait(
        &self,
        _: &mut Buffer,
        _: &mut Vec<Event>,
        look: bool,
        first: impl FnOnce() -> Option<Instant>,
        limit: Option<Instant>,
    ) {
        let limit = super::limit(look, first().into_iter().chain(limit).min());
        // Nothing can fail under this lock.
        let mut rung = self.rung.lock().unwrap_or_else(PoisonError::into_inner);
        if !*rung {
            rung = match limit {
                // An early return is allowed.
                Some(limit) => {
                    let result = self.bell.wait_timeout(rung, limit);
                    result.unwrap_or_else(PoisonError::into_inner).0
                }
                None => {
                    let result = self.bell.wait(rung);
                    result.unwrap_or_else(PoisonError::into_inner)
                }
            };
        }
        *rung = false;
    }

    /// Make one present or future `wait` return.
    pub fn notify(&self) {
        *self.rung.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.bell.notify_one();
    }
}
