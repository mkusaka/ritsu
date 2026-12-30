//! Two workers leave on either side of the lookout's last sample. Track the
//! condition variable's registration explicitly so a lost signal fails without hanging.
#![cfg(not(miri))]
#[path = "../src/runtime/arming.rs"]
mod arming;
use arming::{waiting_work, Action, Cadence, State, Work, FAST_LOOKS, FAST_MS, SLOW_MS};

#[derive(Clone, Copy, PartialEq)]
enum Fault {
    None,
    SkipArm,
    EarlyRest,
    SplitWait,
}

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

            fn race(fault: Fault) {
                let mut state = State::new();
                let mut clock = Cadence::slow();
                clock.sampled(true, false);
                for _ in 1..FAST_LOOKS {
                    clock.sampled(false, false);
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
                assert_eq!(clock.millis(false), FAST_MS);
                clock.sampled(false, false);
                assert_eq!(clock.millis(false), SLOW_MS);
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
                ($run)(|| {
                    let mut state = State::new();
                    state.enter();
                    state.enter();
                    let gate = Arc::new(Mutex::new(state));
                    let worker = {
                        let gate = gate.clone();
                        thread::spawn(move || assert!(!gate.lock().unwrap().leave()))
                    };
                    let mut clock = Cadence::slow();
                    clock.sampled(true, false);
                    for _ in 1..FAST_LOOKS {
                        clock.sampled(false, false);
                    }
                    assert_eq!(clock.millis(false), FAST_MS);
                    {
                        let mut g = gate.lock().unwrap();
                        assert_eq!(g.look(&[1, 1, 1], &[2, 1, 1]), Action::Wait);
                        clock.sampled(false, false);
                        assert_eq!(clock.millis(false), SLOW_MS);
                    }
                    worker.join().unwrap();
                    let mut g = gate.lock().unwrap();
                    let before = [2, 1, 1];
                    let now = [3, 1, 1];
                    assert_eq!(g.look(&before, &now), Action::Wait);
                    assert_eq!(waiting_work(before[0], now[0], true), Work::Retry);
                    clock.sampled(false, true);
                    assert_eq!(clock.millis(false), FAST_MS);
                    assert_eq!(g.look(&now, &now), Action::Wait);
                    assert_eq!(waiting_work(now[0], now[0], true), Work::Help);
                    clock.sampled(true, false);
                    assert_eq!(clock.left, FAST_LOOKS);
                    assert_eq!(clock.millis(false), FAST_MS);
                });
            }

            #[test]
            fn last_look_and_two_departures() {
                ($run)(|| race(Fault::None));
            }
            #[test]
            #[should_panic(expected = "all awake without a wake request")]
            fn skipped_arm() {
                ($run)(|| race(Fault::SkipArm));
            }
            #[test]
            #[should_panic(expected = "no full quiet interval")]
            fn early_rest() {
                ($run)(|| race(Fault::EarlyRest));
            }
            #[test]
            #[should_panic(expected = "all awake without a wake request")]
            fn lost_between_look_and_rest() {
                ($run)(|| race(Fault::SplitWait));
            }
        }
    };
}

schedules!(sc, loom, loom::model);
schedules!(sim, shuttle, |test: fn()| shuttle::check_dfs(test, None));
