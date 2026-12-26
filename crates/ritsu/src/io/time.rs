//! Monotonic deadlines. Every registration has a unique cancellation key.
use std::{
    collections::BTreeMap,
    future::Future,
    pin::Pin,
    sync::{Condvar, Mutex, OnceLock},
    task::{Context, Poll, Waker},
    time::{Duration, Instant},
};
include!("timer_steps.rs");
macro_rules! rust_items { ($($i:item)*) => { $($i)* }; }
timer_steps!(rust_items);
include!("clock_owner.rs");
clock_owner!(rust_items);
include!("deadline_steps.rs");
deadline_steps!(rust_items);
type Key = (Instant, u64);
#[derive(Default)]
struct Deadlines {
    worker: Option<std::thread::JoinHandle<()>>,
    high: u64,
    examined: Option<Instant>,
    waiting: Option<Instant>,
    queue: BTreeMap<Key, Waker>,
}
#[derive(Default)]
struct Clock {
    state: Mutex<Deadlines>,
    changed: Condvar,
}
fn clock() -> &'static Clock {
    static CLOCK: OnceLock<Clock> = OnceLock::new();
    CLOCK.get_or_init(Clock::default)
}

/// Join the shared timer worker when no deadlines are registered.
/// Returns false if absent, busy or called from the worker. A concurrent
/// registration can start a new worker before this function returns.
/// Do not hold locks needed by an outstanding wake callback while joining.
pub fn shutdown_idle_timer() -> std::io::Result<bool> {
    let clock = clock();
    let worker = {
        let mut state = clock.state.lock().unwrap();
        let me = std::thread::current().id();
        let on_worker = state.worker.as_ref().is_some_and(|w| w.thread().id() == me);
        let empty = state.queue.is_empty();
        let Some(worker) = detach_worker(&mut state.worker, empty, on_worker) else {
            return Ok(false);
        };
        state.waiting = None;
        // Notify before unlocking so the old waiter cannot steal a
        // notification intended for a replacement.
        clock.changed.notify_all();
        worker
    };
    worker
        .join()
        .map_err(|_| std::io::Error::other("timer worker panicked"))?;
    Ok(true)
}

impl Clock {
    fn run(&self) {
        let me = std::thread::current().id();
        let mut state = self.state.lock().unwrap();
        while drives_clock(state.worker.as_ref().map(|w| w.thread().id() == me)) {
            let now = Instant::now();
            state.examined = Some(now);
            let (wait, wake) = check_clock(&mut state.queue, now);
            state.waiting = wait;
            if let Some(wake) = wake {
                drop(state);
                let _ = crate::blocking::isolated(|| wake.wake());
                state = self.state.lock().unwrap();
            } else if let Some(due) = wait {
                state = self.changed.wait_timeout(state, due - now).unwrap().0;
            } else {
                state = self.changed.wait(state).unwrap();
            }
        }
    }
}

/// A one-shot timer. Out-of-range relative durations never fire.
pub struct Timer {
    deadline: Option<Instant>,
    key: Option<Key>,
}
impl Timer {
    pub fn after(d: Duration) -> Self {
        Self {
            deadline: Instant::now().checked_add(d),
            key: None,
        }
    }
    pub fn at(d: Instant) -> Self {
        Self {
            deadline: Some(d),
            key: None,
        }
    }
    pub fn never() -> Self {
        Self {
            deadline: None,
            key: None,
        }
    }
    fn remove(&mut self) {
        if let Some(key) = unregister(&mut self.key) {
            let driver = clock();
            // Cancellation can only postpone the next deadline. A driver
            // still sleeping until this deadline will recheck early.
            let old = remove_timer(&mut driver.state.lock().unwrap().queue, key);
            crate::primitives::retire_observer(old);
        }
    }
    pub fn set_at(&mut self, d: Instant) {
        self.remove();
        self.deadline = Some(d)
    }
    pub fn set_after(&mut self, d: Duration) {
        self.remove();
        self.deadline = Instant::now().checked_add(d)
    }
}
impl Drop for Timer {
    fn drop(&mut self) {
        self.remove()
    }
}
impl Future for Timer {
    type Output = Instant;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Instant> {
        let Some(due) = self.deadline else {
            return Poll::Pending;
        };
        if elapsed(due, Instant::now()) {
            self.remove();
            self.deadline = None;
            return Poll::Ready(due);
        }
        let driver = clock();
        if let Some(key) = self.key {
            if driver
                .state
                .lock()
                .unwrap()
                .queue
                .get(&key)
                .is_some_and(|old| old.will_wake(cx.waker()))
            {
                return Poll::Pending;
            }
        }
        let next = cx.waker().clone();
        let mut state = driver.state.lock().unwrap();
        if state.worker.is_none() {
            // The worker must acquire this lock before taking its first
            // deadline. Publish its identity and the entry together.
            match std::thread::Builder::new()
                .name("ritsu-timers".into())
                .spawn(move || driver.run())
            {
                Ok(worker) => state.worker = Some(worker),
                Err(error) => {
                    drop(state);
                    panic!("cannot start timer thread: {error}");
                }
            }
        }
        let key = if let Some(key) = self.key {
            key
        } else {
            let Some(stamp) = new_stamp(state.high) else {
                drop(state);
                panic!("timer identity exhausted");
            };
            state.high = stamp;
            (due, stamp)
        };
        // A delayed registration cannot enter the prefix that the driver
        // has already begun draining. Only the driver advances this time.
        let elapsed = state.examined.is_some_and(|now| elapsed(due, now));
        let (old, unused) = update_timer(&mut state.queue, key, next, elapsed);
        if unused.is_some() {
            self.key = None;
            self.deadline = None;
            drop(state);
            drop((old, unused));
            return Poll::Ready(due);
        }
        self.key = Some(key);
        let signal = advance_sleep(&mut state.waiting, due);
        drop(state);
        if signal {
            driver.changed.notify_one()
        }
        drop(old);
        Poll::Pending
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_turn_selects_earliest_deadline_and_respects_equal_deadline_order() {
        let mut queue = BTreeMap::new();
        let now = Instant::now();
        let next = now + Duration::from_secs(1);
        let end = next + Duration::from_secs(1);
        assert_eq!(check_clock::<_, u8>(&mut queue, now), (None, None));
        for (deadline, stamp) in [(end, 1), (next, 2), (next, 3)] {
            assert_eq!(
                update_timer(&mut queue, (deadline, stamp), stamp as u8, false),
                (None, None)
            );
        }
        assert_eq!(check_clock(&mut queue, now), (Some(next), None));
        assert_eq!(check_clock(&mut queue, next), (None, Some(2)));
        let displaced = update_timer(&mut queue, (next, 3), 4, elapsed(next, next));
        assert_eq!(displaced, (Some(3), Some(4)));
        assert_eq!(check_clock(&mut queue, next), (Some(end), None));
        assert_eq!(check_clock(&mut queue, end), (None, Some(1)));
        assert!(queue.is_empty());
    }
}
