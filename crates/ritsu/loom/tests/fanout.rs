use loom::{
    sync::{Arc, Mutex},
    thread,
};
use std::collections::VecDeque;
#[path = "../../src/primitives/version_steps.rs"]
mod version_steps;
use version_steps::{advance, observe};
include!("../../src/channel/fanout_steps.rs");
macro_rules! run {
    ($($i:item)*)=>{ $($i)* };
}
fanout_steps!(run);

#[test]
fn competing_publication_and_close_leave_a_single_ordered_suffix() {
    loom::model(|| {
        let state = Arc::new(Mutex::new((VecDeque::new(), 0, false)));
        let jobs = [10, 20].map(|value| {
            let other = state.clone();
            thread::spawn(move || {
                let mut guard = other.lock().unwrap();
                let (revision, closed, accepted) = advance(guard.1, guard.2);
                guard.1 = revision;
                guard.2 = closed;
                if accepted {
                    append(&mut guard.0, 1, value);
                    Some((revision, value))
                } else {
                    None
                }
            })
        });
        state.lock().unwrap().2 = true;
        let mut sent = jobs
            .into_iter()
            .filter_map(|job| job.join().unwrap())
            .collect::<Vec<_>>();
        sent.sort_unstable();
        let guard = state.lock().unwrap();
        let (history, revision, closed) = &*guard;
        assert_eq!(sent.len() as u64, *revision);
        let mut latest = 0;
        let mut seen = 0;
        if let Some((last, value)) = sent.last() {
            assert_eq!(observe(*revision, *closed, &mut latest), Some(Some(*last)));
            if sent.len() > 1 {
                assert_eq!(
                    locate(*revision, 1, *closed, &mut seen),
                    Position::Lagged(1)
                );
            }
            assert_eq!(locate(*revision, 1, *closed, &mut seen), Position::Index(0));
            assert_eq!(history.front(), Some(value));
        }
        assert_eq!(observe(*revision, *closed, &mut latest), Some(None));
        assert_eq!(
            locate(*revision, history.len(), *closed, &mut seen),
            Position::Closed
        );
    });
}

#[test]
fn last_read_and_lagging_drop_release_once_across_eviction() {
    loom::model(|| {
        let mut history = VecDeque::new();
        append(&mut history, 1, (1u8, 0usize));
        let shared = Arc::new(Mutex::new((history, 2usize, 1u64)));
        let peer = shared.clone();
        let reader = thread::spawn(move || {
            let mut guard = peer.lock().unwrap();
            let (history, first, revision) = &mut *guard;
            let mut seen = 0;
            if *revision == 2 {
                assert_eq!(
                    locate(*revision, history.len(), false, &mut seen),
                    Position::Lagged(1)
                );
            }
            assert_eq!(
                locate(*revision, history.len(), false, &mut seen),
                Position::Index(0)
            );
            leave(first);
            add_readers(&mut history[0].1, 1);
            let value = history[0].0;
            let retired = release_front(history, first);
            assert_eq!(value as u64, *revision);
            retired
        });
        let peer = shared.clone();
        let cancel = thread::spawn(move || {
            let mut guard = peer.lock().unwrap();
            let (history, first, revision) = &mut *guard;
            assert_eq!(frontier(*revision, history.len(), 0), 0);
            leave(first);
            release_front(history, first)
        });
        let displaced = {
            let mut guard = shared.lock().unwrap();
            let (history, first, revision) = &mut *guard;
            let old = append(history, 1, (2, 0));
            if let Some((_, count)) = old {
                add_readers(first, count);
            }
            *revision += 1;
            old.map(|pair| pair.0)
        };
        let mut retired: Vec<_> = [reader.join().unwrap(), cancel.join().unwrap(), displaced]
            .into_iter()
            .flatten()
            .collect();
        let guard = shared.lock().unwrap();
        assert_eq!(guard.1, 1);
        retired.extend(guard.0.iter().map(|pair| pair.0));
        retired.sort_unstable();
        assert_eq!(retired, [1, 2]);
    });
}

#[test]
fn leaving_successive_boundaries_releases_the_same_prefix_once() {
    loom::model(|| {
        let history = VecDeque::from([(10, 0usize), (20, 1), (30, 0), (40, 1), (50, 0)]);
        let state = Arc::new(Mutex::new((history, 1usize)));
        let jobs = [0, 2].map(|seen| {
            let state = state.clone();
            thread::spawn(move || {
                let mut guard = state.lock().unwrap();
                let (history, first) = &mut *guard;
                let at = frontier(5, history.len(), seen);
                if at == 0 {
                    leave(first);
                } else {
                    leave(&mut history[at - 1].1);
                }
                release_prefix(history, first)
            })
        });
        let results = jobs.map(|job| job.join().unwrap());
        let mut retired: Vec<_> = results.into_iter().flatten().collect();
        retired.sort_unstable();
        assert_eq!(retired, [10, 20, 30, 40]);
        let guard = state.lock().unwrap();
        assert_eq!(guard.0, [(50, 0)]);
        assert_eq!(guard.1, 1);
    });
}

#[path = "../../src/channel/fanout/update.rs"]
mod update;

#[test]
fn two_watch_edits_of_the_same_snapshot_publish_once() {
    use update::Update;

    fn edit(state: &Mutex<(u64, bool, u8)>, expected: u64, input: u8) -> Result<u8, u8> {
        let mut guard = state.lock().unwrap();
        match update::prepare(guard.0, guard.1, Some(expected)) {
            Update::Publish(next, seal) => {
                let old = guard.2;
                *guard = (next, seal, input);
                Ok(old)
            }
            Update::Conflict => {
                assert!(expected < u64::MAX - 1);
                Err(input)
            }
            Update::Closed => {
                assert_eq!(expected, u64::MAX - 1);
                Err(input)
            }
        }
    }

    for snapshot in [0, u64::MAX - 1] {
        loom::model(move || {
            let state = Arc::new(Mutex::new((snapshot, false, 1)));
            let peer = state.clone();
            let left = thread::spawn(move || edit(&peer, snapshot, 2));
            let right = edit(&state, snapshot, 3);
            let winner = match (left.join().unwrap(), right) {
                (Ok(1), Err(3)) => 2,
                (Err(2), Ok(1)) => 3,
                pair => panic!("unexpected transfers {pair:?}"),
            };
            let next = snapshot + 1;
            assert_eq!(*state.lock().unwrap(), (next, next == u64::MAX, winner));
        });
    }
}
