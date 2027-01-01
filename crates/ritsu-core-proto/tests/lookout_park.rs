//! Two workers leave on either side of the lookout's last sample. Track the
//! condition variable's registration explicitly so a lost signal fails without hanging.
#![cfg(not(miri))]
#[path = "../src/runtime/arming.rs"]
mod arming;
use arming::{waiting_work, Action, Cadence, State, Work, FAST_MS, SLOW_MS};

#[derive(Clone, Copy, PartialEq)]
enum Fault {
    None,
    SkipArm,
    EarlyRest,
    SplitWait,
}

const HOLDS: [u8; 3] = [8, 16, 100];

struct Gate {
    state: State,
    waiting: bool,
}

macro_rules! schedules {
    ($name:ident, $engine:ident, $run:expr) => {
        mod $name {
            use super::*;
            use $engine::{
                sync::{Arc, Mutex},
                thread,
            };

            fn race(fault: Fault, hold: u8) {
                let mut state = State::new();
                let mut clock = Cadence::new(false);
                clock.sampled(true, false, hold);
                for _ in 1..hold {
                    clock.sampled(false, false, hold);
                }
                state.enter();
                state.enter();
                if fault == Fault::EarlyRest {
                    state.quiet = true;
                }
                assert_ne!(
                    state.look(&[1, 1], &[1, 1]),
                    Action::Rest,
                    "no full quiet interval"
                );
                let gate = Arc::new(Mutex::new(Gate {
                    state,
                    waiting: false,
                }));
                let worker = || {
                    let gate = gate.clone();
                    thread::spawn(move || {
                        let mut g = gate.lock().unwrap();
                        if g.state.leave() && fault != Fault::SkipArm {
                            g.waiting = false;
                        }
                    })
                };
                let a = worker();
                let b = worker();
                let mut g = gate.lock().unwrap();
                assert_eq!(clock.millis(), FAST_MS);
                clock.sampled(false, false, hold);
                assert_eq!(clock.millis(), SLOW_MS);
                if g.state.look(&[1, 1], &[1, 2]) == Action::Rest {
                    if fault == Fault::SplitWait {
                        drop(g);
                        thread::yield_now();
                        g = gate.lock().unwrap();
                    }
                    g.waiting = true;
                }
                drop(g);
                a.join().unwrap();
                b.join().unwrap();
                let mut g = gate.lock().unwrap();
                assert!(!g.waiting, "all awake without a wake request");
                assert_eq!(g.state.look(&[1, 1], &[2, 1]), Action::Wait);
                assert_eq!(g.state.look(&[2, 1], &[2, 1]), Action::Collect);
                g.state.stop();
                assert_eq!(g.state.look(&[2, 1], &[2, 1]), Action::Stop);
            }

            #[test]
            fn a_stall_at_demotion_still_has_a_fast_confirmation() {
                for hold in HOLDS {
                    ($run)(move || stall_at_demotion(hold));
                }
            }

            fn stall_at_demotion(hold: u8) {
                let mut state = State::new();
                state.enter();
                state.enter();
                let gate = Arc::new(Mutex::new(state));
                let worker = {
                    let gate = gate.clone();
                    thread::spawn(move || assert!(!gate.lock().unwrap().leave()))
                };
                let mut clock = Cadence::new(false);
                clock.sampled(true, false, hold);
                for _ in 1..hold {
                    clock.sampled(false, false, hold);
                }
                assert_eq!(clock.millis(), FAST_MS);
                {
                    let mut g = gate.lock().unwrap();
                    assert_eq!(g.look(&[1, 1, 1], &[2, 1, 1]), Action::Wait);
                    clock.sampled(false, false, hold);
                    assert_eq!(clock.millis(), SLOW_MS);
                }
                worker.join().unwrap();
                let mut g = gate.lock().unwrap();
                let before = [2, 1, 1];
                let now = [3, 1, 1];
                assert_eq!(g.look(&before, &now), Action::Wait);
                assert_eq!(waiting_work(before[0], now[0], true), Work::Retry);
                clock.sampled(false, true, hold);
                assert_eq!(clock.millis(), FAST_MS);
                assert_eq!(g.look(&now, &now), Action::Wait);
                assert_eq!(waiting_work(now[0], now[0], true), Work::Help);
                clock.sampled(true, false, hold);
                assert_eq!(clock.left, hold);
                assert_eq!(clock.millis(), FAST_MS);
            }

            #[test]
            fn progress_or_departure_during_a_short_confirmation() {
                ($run)(|| {
                    let mut state = State::new();
                    state.enter();
                    let gate = Arc::new(Mutex::new((state, 1)));
                    let mut clock = Cadence::new(false);
                    clock.after_rest(50);
                    clock.sampled(true, false, 8);
                    assert_eq!(clock.micros(), 750);
                    assert_eq!(waiting_work(0, 1, true), Work::Retry);
                    clock.sampled(false, true, 8);
                    assert_eq!(clock.micros(), 150);
                    let other = gate.clone();
                    let worker = thread::spawn(move || {
                        let mut g = other.lock().unwrap();
                        g.1 += 1;
                        drop(g);
                        assert!(!other.lock().unwrap().0.leave());
                    });
                    let mut g = gate.lock().unwrap();
                    let now = [g.1, 0];
                    assert_eq!(g.0.look(&[1, 0], &now), Action::Wait);
                    let work = waiting_work(1, now[0], g.0.sleepers != 0);
                    assert_eq!(work == Work::Help, now[0] == 1);
                    clock.sampled(work == Work::Help, work == Work::Retry, 8);
                    assert_eq!(clock.left, if now[0] == 1 { 8 } else { 6 });
                    drop(g);
                    worker.join().unwrap();
                });
            }

            #[test]
            fn last_look_and_two_departures() {
                for hold in HOLDS {
                    ($run)(move || race(Fault::None, hold));
                }
            }
            #[test]
            #[should_panic(expected = "all awake without a wake request")]
            fn skipped_arm() {
                ($run)(|| race(Fault::SkipArm, 8));
            }
            #[test]
            #[should_panic(expected = "no full quiet interval")]
            fn early_rest() {
                ($run)(|| race(Fault::EarlyRest, 8));
            }
            #[test]
            #[should_panic(expected = "all awake without a wake request")]
            fn lost_between_look_and_rest() {
                ($run)(|| race(Fault::SplitWait, 8));
            }
        }
    };
}

schedules!(sc, loom, loom::model);
schedules!(sim, shuttle, shuttle_model);

fn shuttle_model(test: impl Fn() + Send + Sync + 'static) {
    shuttle::check_dfs(test, None);
}

// Model only: handoff and scheduling are instantaneous once attendance is requested.
fn local_alarm_at_demotion(ring: bool) {
    let mut lookout = State::new();
    lookout.enter(); // The peer is on its private bell: no I/O was registered.
    let mut clock = Cadence::new(true);
    assert_eq!(lookout.look(&[0, 0], &[1, 0]), Action::Wait);
    assert_eq!(waiting_work(0, 1, false), Work::None);
    clock.sampled(false, false, 100);

    // Just after the slow wait begins, the owner registers a 1 ms timer and blocks
    // in its poll. The watchdog cannot see it before its next sample without a signal.
    let registered = 1;
    let due = registered + 1_000;
    let attends = if ring { registered } else { clock.micros() };
    let lateness = attends.saturating_sub(due);
    assert_eq!(lateness, 0, "waited past alarm deadline by {lateness} us");
}

#[test]
fn a_local_alarm_can_give_a_sleeping_peer_the_event_role_before_its_deadline() {
    local_alarm_at_demotion(true);
}

#[test]
#[should_panic(expected = "waited past alarm deadline by 8999 us")]
fn dropping_the_local_alarm_ring_can_miss_its_deadline() {
    local_alarm_at_demotion(false);
}

#[test]
fn rest_ages_the_hold_and_retries_cannot_refill_it() {
    for hold in [1, 2, 8, 16, 100, u8::MAX] {
        let mut clock = Cadence::new(false);
        clock.sampled(true, false, hold);
        clock.after_rest(hold - 1);
        assert_eq!(clock.left, 1);
        assert_eq!(clock.millis(), FAST_MS);
        clock.sampled(false, true, hold);
        assert_eq!(clock.left, 0);
        assert_eq!(clock.millis(), SLOW_MS, "demotion cannot pay for a retry");
        clock.after_rest(8);
        assert_eq!(clock.millis(), SLOW_MS, "short rest cannot pay for rearm");
        clock.after_rest(9);
        assert_eq!(clock.millis(), FAST_MS);
        clock.sampled(false, true, hold);
        assert_eq!(clock.millis(), SLOW_MS, "rearm cannot pay for a retry");
        clock.sampled(true, false, hold);
        clock.after_rest(u8::MAX);
        assert_eq!(clock.left, 0);
        assert_eq!(clock.millis(), FAST_MS);
        clock.sampled(false, false, hold);
        for _ in 0..100 {
            assert_eq!(clock.millis(), SLOW_MS);
            clock.sampled(false, true, hold);
            assert_eq!(clock.millis(), FAST_MS);
            clock.sampled(false, true, hold);
        }
    }
}
