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
type Key = (Instant, u64);
#[derive(Default)]
struct Deadlines {
    high: u64,
    queue: BTreeMap<Key, Waker>,
}
#[derive(Default)]
struct Clock {
    state: Mutex<Deadlines>,
    changed: Condvar,
}
fn clock() -> &'static Clock {
    static CLOCK: OnceLock<Clock> = OnceLock::new();
    CLOCK.get_or_init(|| {
        std::thread::Builder::new()
            .name("ritsu-timers".into())
            .spawn(|| clock().run())
            .expect("cannot start timer thread");
        Clock::default()
    })
}
impl Clock {
    fn run(&self) {
        let mut state = self.state.lock().unwrap();
        loop {
            let Some((&(due, _), _)) = state.queue.first_key_value() else {
                state = self.changed.wait(state).unwrap();
                continue;
            };
            let now = Instant::now();
            if due > now {
                state = self.changed.wait_timeout(state, due - now).unwrap().0;
            } else {
                let (_, wake) = state.queue.pop_first().unwrap();
                drop(state);
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| wake.wake()));
                state = self.state.lock().unwrap();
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
            let old = driver.state.lock().unwrap().queue.remove(&key);
            driver.changed.notify_one();
            drop(old);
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
        if Instant::now() >= due {
            self.remove();
            self.deadline = None;
            return Poll::Ready(due);
        }
        let next = cx.waker().clone();
        let driver = clock();
        let mut state = driver.state.lock().unwrap();
        let key = *self.key.get_or_insert_with(|| {
            state.high = new_stamp(state.high).expect("timer identity exhausted");
            (due, state.high)
        });
        let old = state.queue.insert(key, next);
        let first = state.queue.first_key_value().unwrap().0 == &key;
        drop(state);
        if first && old.is_none() {
            driver.changed.notify_one()
        }
        drop(old);
        Poll::Pending
    }
}
