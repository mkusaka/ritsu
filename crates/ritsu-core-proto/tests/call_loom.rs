//! Every order in which one thread calls a sleeper while that one wakes by itself and sleeps
//! again. The rules of the sleep are the production files.
#![cfg(not(miri))]
#![allow(dead_code)]
use loom::thread::JoinHandle;

mod moving_core {
    #[cfg(feature = "counters")]
    pub(crate) use super::metrics;
    pub(crate) use super::sys;
}
mod sys {
    pub(crate) use loom::sync;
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
use loom::sync::Arc;
use marks::{Me, Pile, RingAt};

#[test]
fn releasing_the_role_does_not_release_the_watcher() {
    loom::model(marks::check_role_and_watcher);
}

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
    fn wait(&mut self, me: &mut Me, _: bool, _: bool) {
        self.sleeps += 1;
        if self.sleeps == 1 {
            return;
        }
        self.caller.take().unwrap().join().unwrap();
        // If its bit was taken, then it is woken. Otherwise others can still call it.
        assert!(!self.duty.is_asleep(me.worker()) || self.duty.call(&mut None).is_some());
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

/// A worker whose wait runs this, and which then calls a waker.
struct Called<W, D> {
    wait: Option<W>,
    waker: Option<D>,
    kept: Option<bool>,
}

#[test]
fn owned_sleep_clears_the_sleeping_bit_before_callback() {
    loom::model(|| {
        let (duty, mut places) = Duty::new(1, false);
        let mut nap = Called {
            wait: Some(|| assert!(duty.is_asleep(0))),
            waker: Some(|| assert!(!duty.is_asleep(0))),
            kept: None,
        };
        duty.sleep_owned(&mut places[0], &mut nap, false);
        assert!(nap.wait.is_none() && nap.waker.is_none());
    });
}
impl<W: FnOnce(), D: FnOnce()> Sleeper for Called<W, D> {
    fn ends(&mut self) -> bool {
        false
    }
    fn has_work(&mut self, _: &mut Me) -> bool {
        false
    }
    fn waits_at(&mut self, _: &mut Me, _: usize) -> bool {
        false
    }
    fn wait(&mut self, _: &mut Me, _: bool, _: bool) {
        self.wait.take().unwrap()();
    }
    fn has_events(&mut self) -> bool {
        true
    }
    fn keep(&mut self, waited: bool) {
        self.kept = Some(waited);
    }
    fn kept(&mut self) -> Option<bool> {
        self.kept.take()
    }
    fn deliver(&mut self, _: &mut Me, _: bool) {
        self.waker.take().unwrap()();
    }
    fn patrol(&mut self, _: &mut Me) {}
    fn ring(&mut self, _: RingAt) {}
    fn note(&mut self, _: Note) {}
}

/// A waker can block the worker that calls it. So by then the calls have to reach others, although
/// this worker was called itself just before.
#[test]
fn others_are_called_while_a_worker_is_in_a_waker() {
    loom::model(|| {
        let (duty, mut places) = Duty::new(2, false);
        let (duty, [first, second]) = (&duty, &mut places[..]) else {
            unreachable!()
        };
        let mut is_called = false;
        let calls = &mut is_called;
        // The second worker sleeps for as long as the first one goes through all of this.
        let while_it_sleeps = move || {
            // Only now, or the second worker would wait for the events.
            let (one, _attend) = duty.add();
            let mut called = Called {
                wait: Some(|| {
                    let wake = duty.call(&mut None).expect("it sleeps");
                    let _it_is_awake_already = duty.wake(wake);
                }),
                waker: Some(|| *calls = duty.call(&mut None).is_some()),
                kept: None,
            };
            duty.sleep(first, &mut called);
            duty.remove(one);
        };
        let mut sleeper = Called {
            wait: Some(while_it_sleeps),
            waker: None::<fn()>,
            kept: None,
        };
        duty.sleep(second, &mut sleeper);
        assert!(is_called, "nobody is called while a waker blocks");
    });
}

#[test]
fn a_claim_and_an_independent_notice_ring_once_if_parked() {
    loom::model(|| {
        let (marks, mut workers) = marks::Marks::new(1);
        let marks = Arc::new(marks);
        let me = &mut workers[0];
        marks.set_asleep(me);
        let publisher = marks.clone();
        let call = loom::thread::spawn(move || {
            let Ok(wake) = publisher.tell(marks::Queued::at(0)) else {
                panic!("the only publisher missed the bit");
            };
            publisher.wake(wake).map(|ring| publisher.find(ring))
        });
        let other = marks.clone();
        let notice = loom::thread::spawn(move || other.notify(0).map(|ring| other.find(ring)));
        marks.make_bed(me, true);
        let waited = marks.try_park(me);
        let rings = [call.join().unwrap(), notice.join().unwrap()];
        assert_eq!(rings.iter().flatten().count(), usize::from(waited));
        for ring in rings.into_iter().flatten() {
            assert_eq!(ring.worker, 0);
            assert!(ring.in_queue);
        }
        assert!(marks.take_token(me));
        assert!(!marks.sees_bit(me));
        assert!(marks.try_park(me));
        assert!(!marks.take_token(me));
    });
}

// The thief emptied the first prefix. It can now arm before or after the final offer.
fn last_batch_offer(skip: bool) {
    loom::model(move || {
        // Loom 0.7 models SC accesses as AcqRel. Model the SC store-load edges explicitly.
        use loom::sync::atomic::{fence, Ordering::SeqCst};
        let (marks, mut seats) = marks::Marks::new(2);
        let marks = Arc::new(marks);
        let mut initial = Some(marks.offer(marks::Pile::behind(0, 1)));
        assert_eq!(marks.sleepers(&mut initial), 0);
        assert!(initial.is_none());
        marks.withdraw(marks::Empty::seen(0, &mut ()));
        let publisher = marks.clone();
        let signal = loom::thread::spawn(move || {
            if skip {
                return false;
            }
            let mut need = Some(publisher.offer(marks::Pile::behind(0, 1)));
            fence(SeqCst);
            publisher.sleepers(&mut need) & 2 != 0
        });
        marks.set_asleep(&mut seats[1]);
        fence(SeqCst);
        let visible = marks.offers(&mut seats[1]) & 1 != 0;
        assert!(signal.join().unwrap() || visible, "missed the final prefix");
    });
}

#[test]
fn a_last_offer_covers_a_peer_reparking_after_theft() {
    last_batch_offer(false);
}

#[test]
#[should_panic(expected = "missed the final prefix")]
fn the_first_offer_can_be_withdrawn_before_the_last_push() {
    last_batch_offer(true);
}

#[test]
#[should_panic(expected = "concurrent callers selected two helpers for one queue")]
fn one_queue_offer_is_not_a_unique_search_claim() {
    loom::model(|| {
        let (duty, mut workers) = Duty::new(3, false);
        let duty = Arc::new(duty);
        let [first, second, _owner] = &mut workers[..] else {
            unreachable!()
        };
        let both_parked = || {
            let callers: Vec<_> = (0..2)
                .map(|_| {
                    let duty = duty.clone();
                    loom::thread::spawn(move || {
                        let mut need = duty.offer(Pile::behind(2, 1));
                        duty.call(&mut need).and_then(|call| duty.wake(call))
                    })
                })
                .collect();
            let rings: Vec<_> = callers
                .into_iter()
                .filter_map(|c| c.join().unwrap())
                .collect();
            if let [a, b] = &rings[..] {
                assert_ne!(a.worker, b.worker, "one seat rang twice");
            }
            assert!(
                rings.len() <= 1,
                "concurrent callers selected two helpers for one queue"
            );
        };
        let wait = || {
            duty.sleep(
                second,
                &mut Called {
                    wait: Some(both_parked),
                    waker: None::<fn()>,
                    kept: None,
                },
            )
        };
        duty.sleep(
            first,
            &mut Called {
                wait: Some(wait),
                waker: None::<fn()>,
                kept: None,
            },
        );
    });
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
