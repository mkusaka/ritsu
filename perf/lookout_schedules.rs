//! Virtual schedules using the actual gate and clock, not threads or wall time.
#[path = "../crates/ritsu-core-proto/src/runtime/arming.rs"]
mod arming;
use arming::{waiting_work, Action, Cadence, State, Work};

// Mirror Shared::patrol for one busy helper followed by consecutive blocked
// peers. Stop at the first changed or unseen turn. Ignore queue service time.
fn busy(blocked: usize, events: bool) -> Vec<usize> {
    let mut seen = vec![false; blocked];
    let mut decisions = vec![0; blocked];
    let mut due = 1000;
    for turn in 1..=128 {
        let now = turn * 100;
        if (events || turn % 32 == 0) && now >= due {
            due = now + 1000;
            for peer in 0..blocked {
                if !seen[peer] {
                    seen[peer] = true;
                    break;
                }
                if decisions[peer] == 0 {
                    decisions[peer] = now;
                }
            }
        }
    }
    decisions
}

fn workers() {
    for sleepers in [1, 7, 31] {
        for resume in [0, 50] {
            let mut gate = State::new();
            let mut clock = Cadence::new(false);
            for _ in 0..sleepers {
                gate.enter();
            }
            let before = vec![0; sleepers + 1];
            let mut now = before.clone();
            now[0] = 1;
            let first = clock.millis().max(resume);
            assert_eq!(gate.look(&before, &now), Action::Wait);
            assert_eq!(waiting_work(0, 1, true), Work::Retry);
            clock.sampled(false, true, 8);
            let help = first + clock.millis();
            assert_eq!(gate.look(&now, &now), Action::Wait);
            assert_eq!(waiting_work(1, 1, true), Work::Help);
            assert_eq!(help, if resume == 0 { 11 } else { 51 });
            println!("2. sleepers={sleepers} CPU resumes at {resume} ms: help at {help} ms");
        }
    }
    // A blocks just after zero, B just after the slow sample. Assume C
    // steals immediately and is asleep again by the next sample.
    let mut gate = State::new();
    gate.enter();
    let mut clock = Cadence::new(false);
    let mut before = [0; 3];
    let mut at = 0;
    let mut helps = vec![];
    for now in [[1, 0, 0], [1, 1, 0], [1, 1, 0]] {
        at += clock.millis();
        assert_eq!(gate.look(&before, &now), Action::Wait);
        let mut retry = false;
        let mut found = false;
        for i in 0..2 {
            let pending = now[i] != 0 && !helps.iter().any(|&(w, _)| w == i);
            match waiting_work(before[i], now[i], pending) {
                Work::Help => {
                    helps.push((i, at));
                    found = true;
                }
                Work::Retry => retry = true,
                Work::None => (),
            }
        }
        clock.sampled(found, retry, 8);
        before = now;
    }
    assert_eq!(helps, [(0, 11), (1, 12)]);
    println!("2. staggered decisions (worker, ms) {helps:?}");
    for n in [1, 2, 8, 32] {
        let mut gate = State::new();
        let now = vec![1; n];
        assert_eq!(gate.look(&vec![0; n], &now), Action::Wait);
        assert_eq!(gate.look(&now, &now), Action::Collect);
        println!("2. all {n} blocked: no thief, I/O collect on sample two (changed then equal)");
    }
    for events in [true, false] {
        let help = busy(2, events);
        assert_eq!(help, if events { [2000, 3000] } else { [6400, 9600] });
        println!("2. one busy helper: events={events}, first and second peer us {help:?}");
    }
}

fn turns() {
    // Just before each look the owner pops its singleton and that poll
    // queues its own successor. Same availability, different child each time.
    for hold in [8, 16, 100] {
        let mut clock = Cadence::new(false);
        let mut at = 0;
        for turn in 1..=64 {
            at += clock.millis();
            assert_eq!(waiting_work(turn - 1, turn, true), Work::Retry);
            clock.sampled(false, true, hold);
            assert_eq!(clock.left, 0);
        }
        assert_eq!(at, 352);
        assert_eq!(waiting_work(64, 64, true), Work::Help);
        assert_eq!(at + clock.millis(), 362);
        println!("3. hold={hold}: 64 retries, 0 finds by {at} ms (old: 73 ms); freeze last turn: help at 362 ms");
    }
}

fn park(hold: u8) {
    // Both workers park just after a tick. Put leave or stop at each cut
    // around the two quiet samples, including the demotion boundary.
    let mut cases = 0;
    for left in 0..=hold {
        for cut in 0..=2 {
            for stop in [false, true] {
                let mut gate = State::new();
                let mut clock = Cadence {
                    left,
                    ..Cadence::new(false)
                };
                gate.enter();
                gate.enter();
                let mut elapsed = 0;
                for i in 0..cut {
                    elapsed += clock.millis();
                    let action = gate.look(&[1, 1], &[1, 1]);
                    if i == 0 {
                        assert_eq!(action, Action::Wait);
                        clock.sampled(false, false, hold);
                    } else {
                        assert_eq!(action, Action::Rest);
                        assert_eq!(
                            elapsed,
                            match left {
                                0 => 20,
                                1 => 11,
                                _ => 2,
                            }
                        );
                    }
                }
                if stop {
                    gate.stop();
                    assert!(!gate.resting);
                    assert_eq!(gate.look(&[1, 1], &[1, 1]), Action::Stop);
                } else {
                    assert_eq!(gate.leave(), cut == 2);
                    assert!(!gate.resting && !gate.quiet);
                    assert_eq!(gate.look(&[1, 1], &[2, 1]), Action::Wait);
                    if cut == 2 {
                        clock.sampled(false, false, hold);
                        for elapsed in [3, 25, 100] {
                            let mut resumed = Cadence {
                                left: clock.left,
                                ..Cadence::new(clock.confirming)
                            };
                            resumed.after_rest(elapsed);
                            assert_eq!(
                                resumed.millis(),
                                if resumed.left > 0 || elapsed >= 9 {
                                    1
                                } else {
                                    10
                                }
                            );
                            resumed.sampled(false, false, hold);
                            let wait = resumed.millis();
                            assert_eq!(waiting_work(2, 3, true), Work::Retry);
                            resumed.sampled(false, true, hold);
                            assert_eq!(waiting_work(3, 3, true), Work::Help);
                            let delay = wait + resumed.millis();
                            assert_eq!(delay, if left > 4 + elapsed { 2 } else { 11 });
                            if left == hold {
                                println!("4. hold={hold}, rest={elapsed} ms (no looks): stall after empty rearm waits {delay} ms");
                            }
                        }
                    }
                }
                cases += 1;
            }
        }
    }
    assert_eq!(cases, (u32::from(hold) + 1) * 6);
    println!("4. hold={hold}: {cases} gate cuts, rest in 2/11/20 ms, leave signals iff resting, stop wins");
}

// The older cuts above use millis(), the unadvanced grid. Here use the
// actual waits, including two quiet samples then rest between children.
fn series(hold: u8, slack: u64, handoff: u64) -> (u64, u64) {
    let mut clock = Cadence::new(false);
    let mut waits = Vec::new();
    for i in 0..500 {
        if i % 8 == 0 {
            clock.after_rest(50);
            clock.sampled(false, true, hold); // discarded seed
            clock.sampled(true, false, hold);
        }
        let gap = match i % 7 {
            0 => handoff,
            ms => handoff + ms * 1000 + slack,
        };
        let mut at = 0;
        for quiet in 1..=2 {
            let due = at + clock.micros() + slack;
            if due > gap {
                break;
            }
            at = due;
            clock.sampled(false, false, hold);
            if quiet == 2 {
                clock.after_rest(((gap - at) / 1000) as u8);
                at = gap;
            }
        }
        at += clock.micros() + slack;
        clock.sampled(false, true, hold);
        at += clock.micros() + slack;
        clock.sampled(true, false, hold);
        waits.push(at - gap + handoff);
    }
    waits.sort_unstable();
    (waits[250], waits[495])
}

fn confirmation() {
    for hold in [8, 16, 100] {
        for (slack, handoff) in [(0, 0), (60, 20), (85, 50), (180, 80), (300, 80)] {
            let (p50, p99) = series(hold, slack, handoff);
            println!(
                "hold={hold} slack/wait={slack} handoff={handoff} series p50/p99={p50}/{p99} us"
            );
            assert_eq!(p99 <= 1500, slack < 300);
        }
    }
    // Compare every prefix of a light second, even with a changed turn
    // next to work on every look. Neither path has had a confirmed find.
    for retry in [false, true] {
        let mut clock = Cadence::new(false);
        let mut at = 0;
        let mut looks = 0;
        while at + clock.micros() <= 1_000_000 {
            assert_eq!(clock.micros(), clock.millis() * 1000);
            at += clock.micros();
            clock.sampled(false, retry, 8);
            looks += 1;
        }
        // The inclusive endpoint includes the slow look at 990 + 10 ms.
        assert_eq!(
            (at, looks),
            (1_000_000, if retry { 2 * 90 + 1 } else { 100 })
        );
        println!("no finds, retry={retry}: {looks} looks per 5000 replies");
    }
    // Retries spend the reserve even if there is always another child.
    let mut clock = Cadence::new(false);
    clock.after_rest(50);
    clock.sampled(true, false, 8);
    for due in [750, 150, 150, 150, 1000, 1000, 1000, 1000, 10000] {
        assert_eq!(clock.micros(), due);
        clock.sampled(false, true, 8);
    }
    // A new turn starts 0..999 us before a funded sample. The owner
    // removes the child at poll end, before a tied confirmation.
    for (poll, expected) in [(100, 0), (151, 1), (250, 100), (1000, 850)] {
        let mut offers = 0;
        let mut cold = 0;
        for age in 0..1000 {
            let mut c = Cadence::new(false);
            c.after_rest(50);
            c.sampled(true, false, 8);
            c.sampled(false, age < poll, 8);
            offers += usize::from(waiting_work(1, 1, age + c.micros() < poll) == Work::Help);
            let mut c = Cadence::new(false);
            c.sampled(false, age < poll, 8);
            cold += usize::from(waiting_work(1, 1, age + c.micros() < poll) == Work::Help);
        }
        assert_eq!((cold, offers), (0, expected));
        println!("poll={poll} us: cold/held {cold}/{offers} potential false offers per 1000");
    }
}

fn main() {
    confirmation();
    workers();
    turns();
    for hold in [8, 16, 100] {
        park(hold);
    }
}
