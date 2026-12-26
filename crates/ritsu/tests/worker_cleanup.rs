//! Force transfer before the first poll and control the terminal poll from the test.
use ritsu::{runtime::SpawnError, Cancelled, LocalExecutor, Runtime};
use std::{
    future::pending,
    sync::mpsc,
    thread::{self, ThreadId},
    time::Duration,
};

const LIMIT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy)]
enum Finish {
    ReadyAfterAbort,
    Panic,
    Withdraw,
}

struct Output(mpsc::Sender<ThreadId>);

impl Drop for Output {
    fn drop(&mut self) {
        let _ = self.0.send(thread::current().id());
    }
}

fn stolen_poll(finish: Finish) {
    let rt = Runtime::with_work_stealing(2, 2).unwrap();
    let spawner = rt.spawner();
    let ex = LocalExecutor::new();
    let (hold, gate) = mpsc::channel();
    let (started, owners) = mpsc::channel();
    let home = started.clone();
    let blocker = spawner
        .spawn_on(0, async move {
            home.send(thread::current().id()).unwrap();
            gate.recv_timeout(LIMIT).unwrap();
        })
        .unwrap();
    let source = owners.recv_timeout(LIMIT).unwrap();
    let fixed = spawner.spawn_on(1, pending::<()>()).unwrap();
    let (release, resume) = mpsc::channel();
    let (notify, destroyed) = mpsc::channel();
    let task = spawner
        .spawn_preferred(0, async move {
            started.send(thread::current().id()).unwrap();
            resume.recv_timeout(LIMIT).unwrap();
            if matches!(finish, Finish::Panic) {
                panic!("panic after transfer");
            }
            Output(notify)
        })
        .unwrap();
    let destination = owners.recv_timeout(LIMIT).unwrap();
    assert_ne!(source, destination);
    assert!(matches!(
        spawner.spawn_on(1, async {}),
        Err(SpawnError::Full)
    ));
    // The transfer already freed a source slot, even with the poll blocked.
    let queued = spawner
        .spawn_on(0, async { thread::current().id() })
        .unwrap();
    match finish {
        Finish::ReadyAfterAbort => {
            task.abort();
            release.send(()).unwrap();
            drop(ex.run_until(task).unwrap());
            assert_eq!(
                destroyed.recv_timeout(LIMIT).unwrap(),
                thread::current().id()
            );
        }
        Finish::Panic => {
            release.send(()).unwrap();
            assert!(matches!(ex.run_until(task), Err(Cancelled)));
        }
        Finish::Withdraw => {
            drop(task);
            release.send(()).unwrap();
            assert_eq!(destroyed.recv_timeout(LIMIT).unwrap(), destination);
        }
    }
    let next = spawner
        .spawn_on(1, async { thread::current().id() })
        .unwrap();
    assert_eq!(ex.run_until(next), Ok(destination));
    hold.send(()).unwrap();
    ex.run_until(blocker).unwrap();
    assert_eq!(ex.run_until(queued), Ok(source));
    rt.shutdown();
    assert_eq!(ex.run_until(fixed), Err(Cancelled));
}

#[test]
fn abort_after_cancel_check_can_lose_to_ready() {
    stolen_poll(Finish::ReadyAfterAbort);
}

#[test]
fn caught_panic_releases_destination_before_observation() {
    stolen_poll(Finish::Panic);
}

#[test]
fn withdrawn_result_is_destroyed_on_destination() {
    stolen_poll(Finish::Withdraw);
}
