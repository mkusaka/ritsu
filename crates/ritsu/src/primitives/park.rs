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

include!("park_atomic.rs");
macro_rules! runtime_atomics {
    ($(fn $name:ident($word:ident) $body:block)*) => {
        $(
            #[inline]
            fn $name(&self) -> bool {
                let $word = &self.signal;
                $body
            }
        )*
    };
}

impl ParkState {
    park_atomic!(runtime_atomics);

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

    fn notify_registered(&self) {
        let _guard = self.sleeping.lock().unwrap();
        self.changed.notify_one();
    }

    fn wake(&self) {
        if self.advertise() {
            self.notify_registered();
        }
    }
}
