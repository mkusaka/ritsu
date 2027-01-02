//! Two workers leave on either side of the lookout's last sample. Track the
//! condition variable's registration explicitly so a lost signal fails without hanging.
#![cfg(not(miri))]
#[path = "../src/runtime/alarm_look.rs"]
mod alarm_look;
#[path = "../src/runtime/arming.rs"]
mod arming;
use alarm_look::{AlarmLook, Enroll};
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

#[derive(Clone, Copy)]
enum AlarmFault {
    None,
    Silent,
    Split,
}

fn alarm_registration_race(fault: AlarmFault) {
    loom::model(move || {
        use loom::{
            sync::{Arc, Mutex},
            thread,
        };
        // The second field is the wait the OS has committed; the third records direct attendance.
        let gate = Arc::new(Mutex::new((AlarmLook::new(), None, false)));
        let waiting = gate.clone();
        let look = thread::spawn(move || {
            let mut gate = waiting.lock().unwrap();
            let deadline = gate.0.wait_until(10_000);
            if matches!(fault, AlarmFault::Split) {
                // Publish the wait, then wrongly leave a gap before actually waiting.
                drop(gate);
                thread::yield_now();
                gate = waiting.lock().unwrap();
            }
            gate.1 = Some(deadline);
        });
        let scheduler = gate.clone();
        let enroll = thread::spawn(move || {
            let mut gate = scheduler.lock().unwrap();
            match gate.0.enroll(1_001) {
                Enroll::Direct => gate.2 = true,
                Enroll::Waiting => panic!("the existing look is too late"),
                Enroll::Shorten if !matches!(fault, AlarmFault::Silent) && gate.1.is_some() => {
                    gate.1 = Some(gate.0.wait_until(10_000));
                }
                Enroll::Shorten => {}
            }
        });
        look.join().unwrap();
        enroll.join().unwrap();
        let mut gate = gate.lock().unwrap();
        if !gate.2 {
            let next = gate.1.unwrap();
            assert!(
                next <= 1_001,
                "waited past a deferred alarm by {} us",
                next - 1_001
            );
            assert!(gate.0.take_due(next));
            gate.0.leave_wait();
            gate.0.follow(None);
        }
    });
}

#[test]
fn an_alarm_enrollment_is_seen_before_the_wait_or_shortens_it() {
    alarm_registration_race(AlarmFault::None);
    let mut alarm = AlarmLook::new();
    assert_eq!(alarm.wait_until(500), 500);
    assert_eq!(alarm.enroll(1_001), Enroll::Waiting);
    alarm.leave_wait();
    assert!(!alarm.take_due(500));
    let mut clock = State::new();
    clock.enter();
    clock.enter();
    for _ in 0..2 {
        if alarm.pending() {
            clock.quiet = false;
        }
        assert_eq!(clock.look(&[1, 1], &[1, 1]), Action::Wait);
    }
    assert_eq!(alarm.wait_until(10_000), 1_001);
}

#[test]
#[should_panic(expected = "waited past a deferred alarm by 8999 us")]
fn publishing_without_signalling_misses_an_earlier_alarm() {
    alarm_registration_race(AlarmFault::Silent);
}

#[test]
#[should_panic(expected = "waited past a deferred alarm by 8999 us")]
fn publishing_a_wait_before_entering_it_loses_an_alarm_update() {
    alarm_registration_race(AlarmFault::Split);
}

#[test]
fn a_callback_is_not_a_wait_even_with_a_remembered_deadline() {
    loom::model(|| {
        use loom::{
            sync::{Arc, Mutex},
            thread,
        };
        let mut alarm = AlarmLook::new();
        alarm.follow(Some(1));
        assert_eq!(alarm.wait_until(10), 1);
        assert!(alarm.covers(3));
        assert!(alarm.take_due(1));
        alarm.leave_wait();
        alarm.follow(Some(2)); // Cancelled after detach, before the callback returns.
        let gate = Arc::new(Mutex::new((alarm, false)));
        let peer = gate.clone();
        let callback = thread::spawn(move || {
            let mut g = peer.lock().unwrap();
            assert_eq!(g.0.wait_until(10), 2);
            g.1 = true; // OS wait committed under the gate.
        });
        {
            let mut g = gate.lock().unwrap();
            let called = !g.0.covers(3) && g.0.enroll(3) == Enroll::Direct;
            assert!(
                called || g.1,
                "a blocked callback cannot cover the new alarm"
            );
        }
        callback.join().unwrap();
    });
}

#[test]
fn either_the_lookout_or_the_departing_queue_waiter_asks_for_attendance() {
    loom::model(|| {
        use loom::sync::{
            atomic::{fence, AtomicBool, Ordering::*},
            Arc, Mutex,
        };
        let gate = Arc::new(Mutex::new(()));
        let calling = Arc::new(AtomicBool::new(false));
        let held = Arc::new(AtomicBool::new(true));
        let lookout = {
            let (gate, calling, held) = (gate.clone(), calling.clone(), held.clone());
            loom::thread::spawn(move || {
                let _gate = gate.lock().unwrap();
                calling.store(true, Release);
                fence(SeqCst);
                !held.load(SeqCst)
            })
        };
        held.store(false, SeqCst);
        drop(gate.lock().unwrap()); // Asleep::kept leaves the gate after end_role.
        let worker = calling.load(SeqCst);
        assert!(lookout.join().unwrap() || worker);
    });
}

// Stop each caller at entry to its waker. No callback return can repair a missing call.
fn self_wait_handoff(old: bool) {
    for lookout_first in [true, false] {
        shuttle_model(move || {
            use shuttle::{
                sync::{
                    atomic::{fence, AtomicBool, Ordering::*},
                    Arc, Mutex,
                },
                thread,
            };
            const FIRST: u8 = 1;
            const SECOND: u8 = 2;
            const OWN: u8 = 3;
            let mut alarm = AlarmLook::new();
            alarm.follow(Some(FIRST));
            assert_eq!(alarm.wait_until(10), FIRST);
            // The lookout either blocks now or takes SECOND after the event wait.
            if lookout_first {
                assert!(alarm.take_due(FIRST));
                alarm.leave_wait();
                alarm.follow(None); // No other alarm yet; no sleeper to call.
            }
            let calling = Arc::new(AtomicBool::new(lookout_first));
            let mut deferred = Some(OWN);
            let role = Arc::new(AtomicBool::new(true));
            alarm.begin_event_wait();
            let own = deferred.take().unwrap(); // Transfer to the queue's fresh scan.
            assert!(alarm.covers(own));
            let idle = Arc::new(AtomicBool::new(false));
            let sleeper = {
                let (idle, role) = (idle.clone(), role.clone());
                thread::spawn(move || {
                    idle.store(true, SeqCst);
                    if !role.load(SeqCst) {
                        idle.store(false, SeqCst); // Takes the free role instead of the bell.
                    }
                })
            };
            // Detach the queue's blocking callback and remember the remaining minimum.
            alarm.end_event_wait();
            alarm.cover(if lookout_first { own } else { SECOND });
            let gate = Arc::new(Mutex::new(alarm));
            let lookout = {
                let (gate, calling, role, idle) =
                    (gate.clone(), calling.clone(), role.clone(), idle.clone());
                thread::spawn(move || {
                    if !lookout_first {
                        // The lookout can also take a duty *during* the role handoff.
                        let mut alarm = gate.lock().unwrap();
                        assert!(alarm.take_due(SECOND));
                        alarm.leave_wait();
                        alarm.follow(Some(own));
                        calling.store(true, Release);
                        fence(SeqCst);
                        if !role.load(SeqCst) {
                            idle.store(false, SeqCst); // Call any sleeper.
                        }
                    }
                })
            };
            role.store(false, SeqCst);
            if !old && calling.load(SeqCst) {
                idle.store(false, SeqCst);
            }
            sleeper.join().unwrap();
            lookout.join().unwrap();
            assert!(deferred.is_none());
            assert!(
                gate.lock().unwrap().covers(own) || !idle.load(SeqCst),
                "idle sleeper and two blocked wakers left the self alarm unattended"
            );
        });
    }
}

#[test]
fn a_self_wait_hands_off_before_both_wakers_block() {
    self_wait_handoff(false);
}

#[test]
#[should_panic(expected = "two blocked wakers left the self alarm unattended")]
fn remembering_the_self_alarm_without_a_wait_can_strand_it() {
    self_wait_handoff(true);
}

fn signal_after_unlock(recheck: bool) {
    loom::model(move || {
        use loom::sync::{Arc, Mutex};
        let mut alarm = AlarmLook::new();
        let committed = alarm.wait_until(10_000);
        let gate = Arc::new(Mutex::new((alarm, committed)));
        let peer = gate.clone();
        let notify = move |gate: &Mutex<(AlarmLook<u64>, u64)>, due| {
            let owed = gate.lock().unwrap().0.enroll(due) == Enroll::Shorten;
            if owed {
                loom::thread::yield_now();
                let mut state = gate.lock().unwrap();
                // Model the receiver seeing the signal, not a second enrollment.
                if !recheck || !state.0.covers(due) {
                    state.1 = state.0.wait_until(10_000);
                }
            }
        };
        let publisher = loom::thread::spawn(move || notify(&peer, 1_001));
        notify(&gate, 2_000);
        publisher.join().unwrap();
        assert_eq!(gate.lock().unwrap().1, 1_001, "lost a promised signal");
    });
}

#[test]
fn a_signal_earned_before_unlock_survives_a_second_publisher() {
    signal_after_unlock(false);
}

#[test]
#[should_panic(expected = "lost a promised signal")]
fn rechecking_coverage_after_unlock_can_cancel_the_only_signal() {
    signal_after_unlock(true);
}

fn event_departure_race(skip_rest_wake: bool) {
    loom::model(move || {
        use loom::{
            sync::{Arc, Mutex},
            thread,
        };
        const DUE: u64 = 1_001;
        const REGULAR: u64 = 10_000;
        let mut alarm = AlarmLook::new();
        alarm.begin_event_wait();
        assert!(alarm.covers(DUE));
        assert!(!alarm.pending());
        let gate = Arc::new(Mutex::new((alarm, false, None)));
        let observer = gate.clone();
        let look = thread::spawn(move || {
            let mut g = observer.lock().unwrap();
            if g.0.event_waiting() {
                g.1 = true;
            } else {
                g.2 = Some(g.0.wait_until(REGULAR));
            }
        });
        {
            let mut g = gate.lock().unwrap();
            g.0.end_event_wait();
            let shortened = g.0.cover(DUE);
            if (shortened || g.1) && !skip_rest_wake {
                g.1 = false;
                g.2 = Some(g.0.wait_until(REGULAR));
            }
        }
        look.join().unwrap();
        let g = gate.lock().unwrap();
        let late = g.2.unwrap_or(REGULAR).saturating_sub(DUE);
        assert_eq!(late, 0, "left a resting lookout {late} us late");
    });
}

#[test]
fn departing_from_event_coverage_rearms_even_if_the_lookout_rests() {
    event_departure_race(false);
}

#[test]
#[should_panic(expected = "left a resting lookout 8999 us late")]
fn departing_event_coverage_without_waking_a_resting_lookout_loses_the_deadline() {
    event_departure_race(true);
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
