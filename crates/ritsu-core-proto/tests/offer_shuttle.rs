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
#[path = "../src/runtime/arming.rs"]
mod arming;
#[path = "../src/duty.rs"]
mod duty;
// The model has no registered measurement threads.
#[cfg(feature = "counters")]
mod metrics {
    pub(crate) fn add(_: usize, _: u64) {}
}
#[path = "../src/marks.rs"]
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

struct Offered<'a> {
    duty: &'a Arc<Duty>,
    callers: Vec<JoinHandle<Option<RingAt>>>,
    notices_after_park: bool,
}

impl Offered<'_> {
    fn rings(&mut self) -> usize {
        self.callers
            .drain(..)
            .filter_map(|c| c.join().unwrap())
            .map(|ring| {
                assert_eq!(ring.worker, 0);
                1
            })
            .sum()
    }
}

impl Sleeper for Offered<'_> {
    fn ends(&mut self) -> bool {
        false
    }
    fn has_work(&mut self, _: &mut Me) -> bool {
        false
    }
    fn waits_at(&mut self, _: &mut Me, peer: usize) -> bool {
        peer == 1
    }
    fn wait(&mut self, _: &mut Me, _: bool, _: bool) {
        if self.notices_after_park {
            self.callers.push(confirm(self.duty.clone(), false));
            let other = self.duty.clone();
            self.callers
                .push(shuttle::thread::spawn(move || other.notify(0)));
        }
        let rings = self.rings();
        assert!(
            rings > 0 && !self.duty.is_parked(0),
            "the pending claim was forgotten"
        );
        assert_eq!(rings, 1);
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

fn confirm(producer: Arc<Duty>, forget: bool) -> JoinHandle<Option<RingAt>> {
    shuttle::thread::spawn(move || {
        // The owner's turn and offer are fixed at this previously mixed cut.
        let mut gate = arming::State::new();
        gate.enter();
        assert_eq!(gate.look(&[0, 1], &[0, 1]), arming::Action::Wait);
        assert_eq!(arming::waiting_work(1, 1, true), arming::Work::Help);
        let mut need = producer.offer(Pile::behind(1, 1));
        let claim = producer.call(&mut need);
        if forget {
            None
        } else {
            claim.and_then(|wake| producer.wake(wake))
        }
    })
}

#[derive(Clone, Copy)]
enum Notice {
    None,
    AfterPark,
    Racing,
}

fn confirmed_offer(notice: Notice, forget: bool) {
    let count = std::sync::Arc::new(AtomicUsize::new(0));
    let counted = count.clone();
    shuttle::check_dfs(
        move || {
            counted.fetch_add(1, Relaxed);
            let (duty, mut places) = Duty::new(2, false);
            let duty = Arc::new(duty);
            let mut callers = match notice {
                Notice::AfterPark => vec![],
                _ => vec![confirm(duty.clone(), forget)],
            };
            if matches!(notice, Notice::Racing) {
                let other = duty.clone();
                callers.push(shuttle::thread::spawn(move || other.notify(0)));
            }
            let mut helper = Offered {
                duty: &duty,
                callers,
                notices_after_park: matches!(notice, Notice::AfterPark),
            };
            let me = &mut places[0];
            duty.sleep(me, &mut helper);
            assert!(helper.rings() <= 1);
            // The local-work arm can clear the search mark without inspecting the
            // victim. The offer belongs to its queue, not to this claim.
            duty.found(me);
            assert_eq!(duty.offers(me), 1 << 1);
        },
        None,
    );
    println!("{} complete offer/park schedules", count.load(Relaxed));
}

#[test]
fn a_confirmed_offer_reaches_the_sleep_check_or_token() {
    confirmed_offer(Notice::None, false);
}

#[test]
fn a_confirmed_offer_and_an_independent_notice_share_the_token() {
    confirmed_offer(Notice::AfterPark, false);
}

#[test]
#[ignore = "full three-thread cut; about 1.5 million schedules"]
fn confirmation_notice_and_park_all_race() {
    confirmed_offer(Notice::Racing, false);
}

#[test]
#[should_panic(expected = "the pending claim was forgotten")]
fn forgetting_the_confirmed_claim_can_leave_the_helper_parked() {
    confirmed_offer(Notice::None, true);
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
