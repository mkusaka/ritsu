// This file also runs under Loom with the same atomic orderings.
include!("park_steps.rs");
macro_rules! park_items {
    ($($i:item)*) => { $($i)* };
}
park_steps!(park_items);

#[derive(Default)]
struct ParkState {
    signal: AtomicU8,
    sleeping: Mutex<()>,
    changed: Condvar,
}

impl ParkState {
    fn claim(&self) -> bool {
        // Only one owner can call park at a time. On the slow path,
        // register WAITING before inspecting the condition under the lock.
        consumed(self.signal.fetch_sub(1, Ordering::Acquire))
    }

    fn waiting(&self) -> bool {
        self.signal.load(Ordering::Acquire) == WAITING
    }

    fn finish(&self) -> bool {
        // A wake racing a timeout is either consumed here or buffered
        // by a subsequent swap. A timed-out waiter cannot lose the token.
        consumed(self.signal.swap(IDLE, Ordering::Acquire))
    }

    fn park(&self) {
        if self.claim() {
            return;
        }
        let mut guard = self.sleeping.lock().unwrap();
        while self.waiting() {
            guard = self.changed.wait(guard).unwrap();
        }
        let ready = self.finish();
        debug_assert!(ready);
    }

    fn wake(&self) {
        // Always publish, including coalesced signals. Synchronize with
        // the consumer's final check before parking only if necessary.
        if must_notify(self.signal.swap(SIGNAL, Ordering::Release)) {
            let _guard = self.sleeping.lock().unwrap();
            self.changed.notify_one();
        }
    }
}
