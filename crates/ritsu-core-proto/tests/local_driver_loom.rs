//! Real readiness tables; the two watches, kernel edge and executor shutdown are modeled.
#![cfg(not(miri))]
use loom::{sync::Arc, thread};
use ritsu_core_loom::readiness::{Readiness, Side, Signs};

#[derive(Clone, Copy)]
enum Rule {
    Independent,
    Stay,
    WrongTable,
}

fn migration(rule: Rule, shutdown: bool) {
    loom::model(move || {
        let old = Arc::new(Readiness::<u8>::default());
        let new = Arc::new(Readiness::<u8>::default());
        // Both tables can issue the same ticket number. The old waiter cancels
        // while a different reader moves and the peer sends its last bytes.
        let mut cancelled = None;
        assert!(old.wait(Side::Read, &mut cancelled, 1));
        let mut writer = None;
        assert!(old.wait(Side::Write, &mut writer, 2));
        let target = if matches!(rule, Rule::Stay) {
            &old
        } else {
            &new
        };
        let mut moved = None;
        let from = old.clone();
        let to = new.clone();
        let delivery = thread::spawn(move || {
            let mut wakes = Vec::new();
            let closed = Signs {
                closed: true,
                ..Signs::default()
            };
            // A queue that is idle sees nothing. Shutdown, unlike idleness,
            // marks both sides ready and drains their waiters.
            if shutdown {
                for side in [Side::Read, Side::Write] {
                    from.edge(side, closed).wake(|id| wakes.push(id));
                }
            }
            to.edge(Side::Read, closed).wake(|id| wakes.push(id));
            wakes
        });
        let pending = target.wait(Side::Read, &mut moved, 3);
        let table = if matches!(rule, Rule::WrongTable) {
            &new
        } else {
            &old
        };
        table.leave(cancelled.unwrap());
        let wakes = delivery.join().unwrap();
        assert!(!pending || wakes.contains(&3), "lost moved reader");
        assert_eq!(wakes.contains(&2), shutdown, "lost split writer");
        if let Some(ticket) = moved {
            target.leave(ticket);
        }
        old.leave(writer.unwrap());
    });
}

#[test]
fn cancel_and_peer_close_during_move() {
    migration(Rule::Independent, false);
}
#[test]
fn shutdown_during_move_wakes_both_sides() {
    migration(Rule::Independent, true);
}
#[test]
#[should_panic(expected = "lost moved reader")]
fn refuses_leaving_the_reader_on_an_idle_queue() {
    migration(Rule::Stay, false);
}
#[test]
#[should_panic(expected = "lost moved reader")]
fn refuses_cancelling_by_number_on_the_destination() {
    migration(Rule::WrongTable, false);
}

#[test]
fn publication_prevents_sleep_or_leaves_a_ring() {
    loom::model(|| {
        // (queued, parked, sticky notification). The actual kernel is trusted.
        let state = Arc::new(loom::sync::Mutex::new((false, false, false)));
        let sender = state.clone();
        let publish = thread::spawn(move || {
            let mut ready = sender.lock().unwrap();
            ready.0 = true;
            if std::mem::take(&mut ready.1) {
                drop(ready);
                sender.lock().unwrap().2 = true;
            }
        });
        let sleep = {
            let mut ready = state.lock().unwrap();
            ready.1 = !ready.0;
            ready.1
        };
        publish.join().unwrap();
        let ready = state.lock().unwrap();
        assert!(ready.0 && (!sleep || ready.2));
    });
}
