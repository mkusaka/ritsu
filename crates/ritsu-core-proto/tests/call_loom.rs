//! Every order in which one thread calls a sleeper while that one wakes by itself and sleeps
//! again. The rules of the sleep are the production files.
#![cfg(not(miri))]
#![allow(dead_code)]
use loom::thread::JoinHandle;

mod sys {
    pub(crate) use loom::sync;
}
#[path = "../src/sleep.rs"]
mod duty;
// The model has no registered measurement threads.
#[cfg(feature = "counters")]
mod metrics {
    pub(crate) fn add(_: usize, _: u64) {}
}
#[path = "../src/marks.rs"]
mod marks;
use duty::{Duty, Sleeper};
use loom::sync::Arc;
use marks::Me;

struct Worker {
    duty: Arc<Duty>,
    /// The other thread. The second sleep lasts until it is done.
    caller: Option<JoinHandle<()>>,
    sleeps: usize,
}
impl Sleeper for Worker {
    fn ends(&mut self) -> bool {
        false
    }
    fn has_work(&mut self, _: &mut Me) -> bool {
        false
    }
    fn waits_at(&mut self, _: &mut Me, _: usize) -> bool {
        false
    }
    fn wait(&mut self, me: &mut Me) {
        self.sleeps += 1;
        if self.sleeps == 1 {
            return;
        }
        self.caller.take().unwrap().join().unwrap();
        // If its bit was taken, then it is woken. Otherwise others can still call it.
        assert!(!self.duty.is_asleep(me.worker()) || self.duty.call(&mut None).is_some());
    }
    fn awake(&mut self) {}
}

#[test]
fn a_worker_that_sleeps_does_not_count_as_searching() {
    loom::model(|| {
        let (duty, mut places) = Duty::new(1);
        let duty = Arc::new(duty);
        let here = duty.clone();
        let caller = loom::thread::spawn(move || {
            // Setting the token comes later. The worker may wake without it.
            let _wake = here.call(&mut None);
        });
        let mut worker = Worker {
            duty: duty.clone(),
            caller: Some(caller),
            sleeps: 0,
        };
        duty.sleep(&mut places[0], &mut worker, false);
        duty.sleep(&mut places[0], &mut worker, false);
    });
}
