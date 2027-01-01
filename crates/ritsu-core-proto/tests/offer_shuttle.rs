//! Every order in which spare work appears while a worker falls asleep. The rules of the sleep
//! are the production files.
//!
//! This is Shuttle and not Loom. Each side writes one word and then reads the other, and Loom
//! treats a SeqCst load as an acquire load. So it would let both miss each other.
#![cfg(not(miri))]
#![allow(dead_code)]
use shuttle::thread::JoinHandle;

mod moving_core {
    #[cfg(feature = "counters")]
    pub(crate) use super::metrics;
    pub(crate) use super::sys;
}
mod sys {
    pub(crate) use shuttle::sync;
}
#[path = "../src/duty.rs"]
mod duty;
// The model has no registered measurement threads.
#[cfg(feature = "counters")]
mod metrics {
    pub(crate) fn add(_: usize, _: u64) {}
}
#[path = "../../ritsu/src/core/marks.rs"]
mod marks;
use duty::{Duty, Note, Sleeper};
use marks::{Empty, Me, Pile, RingAt};
use shuttle::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

#[test]
fn releasing_the_role_does_not_release_the_watcher() {
    shuttle::check_dfs(marks::check_role_and_watcher, None);
}

/// A worker whose peer has a queue. Another thread makes the work in it spare.
struct Looker {
    duty: Arc<Duty>,
    peer: Arc<Mutex<usize>>,
    /// Returns whether it has called a sleeper. The sleep lasts until it is done.
    giver: Option<JoinHandle<bool>>,
}
impl Sleeper for Looker {
    fn ends(&mut self) -> bool {
        false
    }
    fn has_work(&mut self, _: &mut Me) -> bool {
        false
    }
    fn waits_at(&mut self, _: &mut Me, peer: usize) -> bool {
        let mut queue = self.peer.lock().unwrap();
        let found = *queue > 0;
        if !found {
            self.duty.withdraw(Empty::seen(peer, &mut queue));
        }
        found
    }
    fn wait(&mut self, _: &mut Me, _: bool, _: bool) {
        let called = self.giver.take().unwrap().join().unwrap();
        assert!(called, "nobody has seen the other");
    }
    fn has_events(&mut self) -> bool {
        false
    }
    fn keep(&mut self, _: bool) {}
    fn kept(&mut self) -> Option<bool> {
        None
    }
    fn deliver(&mut self, _: &mut Me, _: bool) {}
    fn patrol(&mut self, _: &mut Me) {}
    fn ring(&mut self, _: RingAt) {}
    fn note(&mut self, _: Note) {}
}

/// A worker whose delivery makes work spare twice while another one falls asleep. The bit is set at
/// once, and one call at the end, before the first turn, stands for both. In between the other one
/// can end the offer, because it finds the queue empty.
fn delivery(calls_at_the_end: bool) {
    let (duty, mut places) = Duty::new(2, false);
    let duty = Arc::new(duty);
    let peer = Arc::new(Mutex::new(0));
    let (there, tasks) = (duty.clone(), peer.clone());
    let giver = shuttle::thread::spawn(move || {
        let mut held = None;
        for movable in 2..4 {
            *tasks.lock().unwrap() = movable;
            let more = there.offer(Pile::grown(1, movable));
            there.hold(&mut held, more);
        }
        calls_at_the_end && there.call(&mut held).is_some()
    });
    let mut looker = Looker {
        duty: duty.clone(),
        peer,
        giver: Some(giver),
    };
    duty.sleep(&mut places[0], &mut looker);
}

#[test]
fn one_call_after_a_delivery_is_enough() {
    shuttle::check_dfs(|| delivery(true), None);
}

#[test]
#[should_panic(expected = "nobody has seen the other")]
fn a_delivery_without_its_call_leaves_a_sleeper() {
    shuttle::check_dfs(|| delivery(false), None);
}

#[test]
fn spare_work_and_a_worker_that_falls_asleep_see_each_other() {
    // An old offer is out of date, and the looker withdraws it at the same time.
    for old_offer in [false, true] {
        let count = std::sync::Arc::new(AtomicUsize::new(0));
        let counted = count.clone();
        let test = move || {
            counted.fetch_add(1, Relaxed);
            let (duty, mut places) = Duty::new(2, false);
            let duty = Arc::new(duty);
            let peer = Arc::new(Mutex::new(0));
            if old_offer {
                let _nobody = duty.call(&mut duty.offer(Pile::grown(1, 2)));
            }
            let (there, tasks) = (duty.clone(), peer.clone());
            let giver = shuttle::thread::spawn(move || {
                *tasks.lock().unwrap() = 2;
                there.call(&mut there.offer(Pile::grown(1, 2))).is_some()
            });
            let mut looker = Looker {
                duty: duty.clone(),
                peer,
                giver: Some(giver),
            };
            duty.sleep(&mut places[0], &mut looker);
        };
        shuttle::check_dfs(test, None);
        println!("{} orders", count.load(Relaxed));
    }
}
