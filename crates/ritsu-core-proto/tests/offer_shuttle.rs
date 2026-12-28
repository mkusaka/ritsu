//! Every order in which spare work appears while a worker falls asleep. The rules of the sleep
//! are the production files.
//!
//! This is Shuttle and not Loom. Each side writes one word and then reads the other, and Loom
//! treats a SeqCst load as an acquire load. So it would let both miss each other.
#![cfg(not(miri))]
#![allow(dead_code)]
use shuttle::thread::JoinHandle;

mod sys {
    pub(crate) use shuttle::sync;
}
#[path = "../src/duty.rs"]
mod duty;
#[path = "../src/marks.rs"]
mod marks;
use duty::{Duty, Note, Sleeper};
use marks::{Empty, Me, Pile, RingAt};
use shuttle::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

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
    fn deliver(&mut self, _: &mut Me, _: bool) {}
    fn patrol(&mut self, _: &mut Me) {}
    fn ring(&mut self, _: RingAt) {}
    fn note(&mut self, _: Note) {}
}

#[test]
fn spare_work_and_a_worker_that_falls_asleep_see_each_other() {
    // An old offer is out of date, and the looker withdraws it at the same time.
    for old_offer in [false, true] {
        let count = std::sync::Arc::new(AtomicUsize::new(0));
        let counted = count.clone();
        let test = move || {
            counted.fetch_add(1, Relaxed);
            let (duty, mut places) = Duty::new(2, false, true);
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

/// Notes where a worker waits. Its waits end at once and for no reason.
#[derive(Default)]
struct Places {
    in_queue: Vec<bool>,
}
impl Sleeper for Places {
    fn ends(&mut self) -> bool {
        false
    }
    fn has_work(&mut self, _: &mut Me) -> bool {
        false
    }
    fn waits_at(&mut self, _: &mut Me, _: usize) -> bool {
        false
    }
    fn wait(&mut self, _: &mut Me, in_queue: bool, _: bool) {
        self.in_queue.push(in_queue);
    }
    fn has_events(&mut self) -> bool {
        false
    }
    fn deliver(&mut self, _: &mut Me, _: bool) {}
    fn patrol(&mut self, _: &mut Me) {}
    fn ring(&mut self, _: RingAt) {}
    fn note(&mut self, _: Note) {}
}

// A looks into the event queue between its turns. That must not win it the place, or all events
// would wait behind these turns.
#[test]
fn the_event_queue_stays_with_the_last_one_that_slept_there() {
    let test = || {
        for keeps_role in [true, false] {
            let (duty, mut places) = Duty::new(3, false, keeps_role);
            let (mut a, mut b) = (places.remove(0), places.remove(0));
            // Something can bring events.
            let (_one, by) = duty.add();
            let mut by = Some(by);
            assert_eq!(duty.needs_waiter(&mut by), !keeps_role, "A and B are awake");
            // B gets the place at the end, when it is the only one that insists.
            assert!(duty.take_role(&mut b, true));
            duty.end_role(&mut b);
            let mut seen = Places::default();
            duty.sleep(&mut b, &mut seen);
            assert_eq!(seen.in_queue, [!keeps_role], "others are awake");
            duty.sleep_at_end(&mut b, &mut seen);
            assert!(seen.in_queue[1], "it insists");
            // Now B was there last. A only looks.
            assert!(duty.take_role(&mut a, true));
            duty.end_role(&mut a);
            duty.sleep(&mut b, &mut seen);
            assert!(seen.in_queue[2], "B comes back to its place");
            let mut other = Places::default();
            duty.sleep(&mut a, &mut other);
            assert_eq!(
                other.in_queue,
                [!keeps_role],
                "B is awake and has the place"
            );
        }
    };
    shuttle::check_random(test, 1);
}
