//! Rejected submissions on every worker backend.
use ritsu::{
    runtime::{SpawnError, SpawnErrorKind},
    LocalExecutor, Runtime,
};
use std::{
    future::{pending, Future},
    sync::{Arc, Barrier},
    thread,
};

type Start = fn(usize, usize) -> std::io::Result<Runtime>;
const BACKENDS: &[Start] = &[
    Runtime::new,
    Runtime::with_work_stealing,
    #[cfg(target_has_atomic = "64")]
    Runtime::with_ticket_stealing,
    #[cfg(target_has_atomic = "64")]
    Runtime::with_inline_tasks,
    #[cfg(target_has_atomic = "64")]
    Runtime::with_atomic_stealing,
    #[cfg(target_has_atomic = "64")]
    Runtime::with_atomic_slots,
    #[cfg(target_has_atomic = "64")]
    Runtime::with_embedded_wakes,
];

// The error must be usable even though neither the future nor its output
// implements Debug.
struct Token(Arc<()>);
fn job(marker: &Arc<()>) -> impl Future<Output = Token> + Send + 'static {
    let token = Token(marker.clone());
    async move { token }
}
fn recover<F: Future<Output = Token>>(error: SpawnError<F>, kind: SpawnErrorKind) {
    assert_eq!(error.kind(), kind);
    assert_eq!(error.is_full(), kind == SpawnErrorKind::Full);
    assert_eq!(error.is_closed(), kind == SpawnErrorKind::Closed);
    assert_eq!(
        format!("{error:?}"),
        format!("SpawnError {{ kind: {kind:?}, .. }}")
    );
    let Token(marker) = LocalExecutor::new().run_until(error.into_inner());
    assert_eq!(Arc::strong_count(&marker), 2);
}

#[test]
fn every_rejection_returns_the_unstarted_future() {
    for start in BACKENDS {
        let rt = start(2, 1).unwrap();
        let spawner = rt.spawner();
        let marker = Arc::new(());
        let mut group = rt.group();
        let mut set = rt.join_set();
        let held: Vec<_> = (0..2)
            .map(|id| spawner.spawn_on(id, pending::<()>()).unwrap())
            .collect();
        let mut reject_all = |kind| {
            let job = || job(&marker);
            recover(spawner.spawn(job()).err().unwrap(), kind);
            recover(spawner.spawn_on(1, job()).err().unwrap(), kind);
            recover(spawner.spawn_preferred(1, job()).err().unwrap(), kind);
            recover(group.spawn(job()).err().unwrap(), kind);
            recover(set.spawn(job()).err().unwrap(), kind);
            assert!(group.is_empty() && set.is_empty());
            let kind = SpawnErrorKind::InvalidWorker;
            recover(spawner.spawn_on(2, job()).err().unwrap(), kind);
            recover(spawner.spawn_preferred(2, job()).err().unwrap(), kind);
        };
        reject_all(SpawnErrorKind::Full);
        rt.shutdown();
        reject_all(SpawnErrorKind::Closed);
        drop(held);
        assert_eq!(Arc::strong_count(&marker), 1);
    }
}

#[test]
fn submissions_racing_shutdown_are_accepted_or_returned() {
    let rounds = if cfg!(miri) { 2 } else { 64 };
    for start in BACKENDS {
        for _ in 0..rounds {
            let rt = start(2, 16).unwrap();
            let gate = Arc::new(Barrier::new(4));
            let marker = Arc::new(());
            thread::scope(|scope| {
                for _ in 0..3 {
                    let spawner = rt.spawner();
                    let gate = gate.clone();
                    let marker = marker.clone();
                    scope.spawn(move || {
                        let ex = LocalExecutor::new();
                        gate.wait();
                        loop {
                            match spawner.spawn(job(&marker)) {
                                // Accepted work finishes or is cancelled.
                                Ok(task) => drop(ex.run_until(task)),
                                Err(error) => {
                                    let closed = error.is_closed();
                                    drop(ex.run_until(error.into_inner()));
                                    if closed {
                                        break;
                                    }
                                }
                            }
                        }
                    });
                }
                gate.wait();
                rt.shutdown();
            });
            assert_eq!(Arc::strong_count(&marker), 1);
        }
    }
}
