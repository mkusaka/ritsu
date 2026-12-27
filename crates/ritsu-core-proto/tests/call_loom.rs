//! Every order in which one thread calls a sleeper while that one wakes by itself and sleeps
//! again. The rules of the sleep are the production files.
#![cfg(not(miri))]
#![allow(dead_code)]
use loom::thread::JoinHandle;

mod sys {
    pub(crate) use loom::sync;
}
#[path = "../src/duty.rs"]
mod duty;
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
    fn look(&mut self, _: &mut Me) -> bool {
        false
    }
    fn sleep(&mut self, me: &mut Me) {
        self.sleeps += 1;
        if self.sleeps == 1 {
            return;
        }
        self.caller.take().unwrap().join().unwrap();
        // If its bit was taken, then it is woken. Otherwise others can still call it.
        assert!(!self.duty.is_asleep(me.worker()) || self.duty.call(&mut None).is_some());
    }
    fn sleep_and_look(&mut self, _: &mut Me) -> bool {
        unreachable!("nobody watches")
    }
    fn is_over(&mut self, _: &mut Me) -> bool {
        unreachable!("nobody watches")
    }
    fn end_rest(&mut self, _: &mut Me, _: usize) {}
    fn relieve(&mut self, _: &mut Me, _: usize) {}
}

#[test]
fn a_worker_that_sleeps_does_not_count_as_searching() {
    loom::model(|| {
        let (duty, mut places) = Duty::new(1, false);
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
        duty.sleep(&mut places[0], &mut worker);
        duty.sleep(&mut places[0], &mut worker);
    });
}
