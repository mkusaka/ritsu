use loom::{
    sync::{Arc, Mutex},
    thread,
};
use std::collections::VecDeque;
include!("../../src/primitives/version_steps.rs");
include!("../../src/channel/fanout_steps.rs");
macro_rules! run {
    ($($i:item)*)=>{ $($i)* };
}
version_steps!(run);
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
