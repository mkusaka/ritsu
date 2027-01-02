//! A discrete schedule using the real lookout cadence. No OS timing.
#![allow(dead_code, unexpected_cfgs)]
#[path = "../src/runtime/arming.rs"]
mod arming;

use arming::{waiting_work, Action, Cadence, State, Work};

#[test]
fn a_first_miss_needs_coverage_before_the_reader_can_block() {
    // A byte arriving before ADD is reported by ADD. Later it generates an edge.
    // A reader may block its worker indefinitely as soon as the poll returns.
    for arrival in 0..=4 {
        for attend in [false, true] {
            let mut ready = false;
            let mut subscribed = false;
            let mut notified = false;
            let mut consumed = false;
            for step in 0..=4 {
                if step == arrival && step >= 2 && attend {
                    ready = true;
                    notified = subscribed;
                }
                match step {
                    0 if arrival == 0 => {
                        consumed = true;
                        break;
                    }
                    1 => ready = attend && arrival <= 1, // Register after WouldBlock.
                    2 if ready => {
                        consumed = true;
                        break;
                    }
                    2 => subscribed = true,
                    _ => {}
                }
            }
            assert_eq!(consumed || notified, arrival == 0 || attend);
        }
    }
}

#[test]
fn deferring_all_spawn_calls_fails_while_the_lookout_is_slow() {
    let mut lookout = State::new();
    lookout.enter(); // The free peer is asleep throughout.
    let mut cadence = Cadence::new(true);
    let previous = [3, 0];
    let soon = [4, 0];
    assert_eq!(lookout.look(&previous, &soon), Action::Wait);
    assert_eq!(waiting_work(previous[0], soon[0], false), Work::None);
    cadence.sampled(false, false, 100);

    // In the next poll the owner publishes two children and waits synchronously
    // for one, with no next poll and no I/O or alarm to disturb the clock.
    // The ordinary second spawn calls a sleeper. A deferred call has to await
    // the next lookout observation even if the offer is already visible.
    let bound = 3_000;
    let first_look = cadence.micros();
    for spawn_after in [1, 500, 6_000] {
        assert!(first_look - spawn_after > bound);
    }
    assert_eq!(lookout.look(&soon, &[5, 0]), Action::Wait);
    assert_eq!(waiting_work(soon[0], 5, true), Work::Retry);
    cadence.sampled(false, true, 100);
    assert_eq!(waiting_work(5, 5, true), Work::Help);
    assert_eq!(first_look + cadence.micros() - 1, 10_999);
}
