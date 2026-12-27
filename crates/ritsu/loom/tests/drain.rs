use loom::{
    sync::{Arc, Mutex},
    thread,
};
#[path = "../../../verus-async/src/waiter.rs"]
mod waiter;
use waiter::claim;
#[path = "../../src/sync/lock_steps.rs"]
mod lock_steps;
use lock_steps::restore;
#[path = "../../src/sync/drain_steps.rs"]
mod drain_steps;
use drain_steps::{add_reader, finish_reader, reserve, wait_writer};
#[allow(dead_code)]
#[path = "../../src/sync/guard_steps.rs"]
mod guard_steps;
use guard_steps::restore_guard;

#[test]
fn releasing_arc_before_reporting_cannot_admit_writer_early() {
    loom::model(|| {
        let base = Arc::new(42);
        let mut count = 1;
        let first = base.clone();
        add_reader(&mut count);
        let second = base.clone();
        add_reader(&mut count);
        let shared = Arc::new(Mutex::new((Some(base), count, None)));
        let workers = [first, second].map(|reader| {
            let other = shared.clone();
            thread::spawn(move || {
                drop(reader);
                let mut cell = other.lock().unwrap();
                let (_, refs, slot) = &mut *cell;
                finish_reader(refs, slot)
            })
        });
        let ready = {
            let mut cell = shared.lock().unwrap();
            let (data, refs, slot) = &mut *cell;
            let (ready, old) = wait_writer(*refs, slot, 7);
            if ready {
                assert_eq!(old, Some(7));
                let owner = reserve(data, *refs).unwrap();
                assert_eq!(Arc::strong_count(&owner), 1);
                let mut borrowed = Some(owner);
                let mut gate = Some(7);
                let (owned, mut guard) = guard_steps::transfer_writer(&mut gate, &mut borrowed);
                assert!(borrowed.is_none() && gate.is_none());
                restore_guard(data, &mut guard);
                assert!(guard.is_none());
                assert_eq!(owned, Some(7));
            } else {
                assert!(old.is_none());
                assert!(reserve(data, *refs).is_none());
            }
            ready
        };
        let delivered = workers
            .into_iter()
            .filter_map(|w| w.join().unwrap())
            .collect::<Vec<_>>();
        if ready {
            assert!(delivered.is_empty());
        } else {
            assert_eq!(delivered, [7]);
        }
        let mut cell = shared.lock().unwrap();
        let (data, refs, slot) = &mut *cell;
        assert!(slot.is_none());
        let owner = reserve(data, *refs).unwrap();
        assert_eq!(Arc::strong_count(&owner), 1);
        assert_eq!(*owner, 42);
    });
}

#[test]
fn cancellation_retires_only_the_previous_observer() {
    loom::model(|| {
        let shared = Arc::new(Mutex::new((2, Some(1))));
        let other = shared.clone();
        let reader = thread::spawn(move || {
            let mut cell = other.lock().unwrap();
            let (refs, slot) = &mut *cell;
            finish_reader(refs, slot)
        });
        let cancelled = claim(&mut shared.lock().unwrap().1);
        let mut permit = Some(7);
        let (ready, unused) = {
            let mut cell = shared.lock().unwrap();
            let (refs, slot) = &mut *cell;
            wait_writer(*refs, slot, 2)
        };
        let wake = reader.join().unwrap();
        assert_eq!(ready, unused == Some(2));
        if !ready {
            let mut cell = shared.lock().unwrap();
            let (refs, slot) = &mut *cell;
            assert_eq!(wait_writer(*refs, slot, 3), (true, Some(3)));
        }
        assert_eq!(lock_steps::withdraw(&mut permit), Some(7));
        assert!(permit.is_none());
        let mut returned = [cancelled, wake, unused]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();
        returned.sort_unstable();
        assert_eq!(returned, [1, 2]);
        assert_eq!(*shared.lock().unwrap(), (1, None));
    });
}

#[test]
fn final_report_before_during_or_after_a_writer_probe() {
    loom::model(|| {
        let shared = Arc::new(Mutex::new((Some(42), 2, Some(1))));
        let other = shared.clone();
        let reader = thread::spawn(move || {
            let mut state = other.lock().unwrap();
            let (_, refs, observer) = &mut *state;
            finish_reader(refs, observer)
        });

        let probe = {
            let mut state = shared.lock().unwrap();
            let (slot, refs, _) = &mut *state;
            reserve(slot, *refs)
        };
        let (value, retired) = if let Some(value) = probe {
            (Some(value), None)
        } else {
            let mut state = shared.lock().unwrap();
            let (slot, refs, observer) = &mut *state;
            let (ready, old) = wait_writer(*refs, observer, 2);
            let grant = if ready { reserve(slot, *refs) } else { None };
            (grant, old)
        };
        let wake = reader.join().unwrap();
        match (value, retired, wake) {
            (Some(42), None, Some(1)) => assert!(probe.is_some()),
            (Some(42), Some(2), Some(1)) => assert!(probe.is_none()),
            (None, Some(1), Some(2)) => {
                let mut state = shared.lock().unwrap();
                let (slot, refs, _) = &mut *state;
                assert_eq!(reserve(slot, *refs), Some(42));
            }
            other => panic!("unexpected writer ownership {other:?}"),
        }
        assert_eq!(*shared.lock().unwrap(), (None, 1, None));
    });
}
