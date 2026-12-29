#![cfg(feature = "diagnostics")]

use ritsu::{
    coop,
    diagnostics::{instrument, Event},
    LocalExecutor, Runtime,
};
use std::sync::mpsc;

#[test]
fn traces_pending_ready_and_unpolled_drop() {
    let mut events = Vec::new();
    let job = instrument(
        "lookup",
        async {
            coop::yield_now().await;
            17
        },
        |name, event| events.push((name, event)),
    );
    assert_eq!(LocalExecutor::new().run_until(job), 17);
    drop(instrument(
        "cancelled",
        std::future::pending::<()>(),
        |name, event| events.push((name, event)),
    ));
    assert_eq!(
        events,
        [
            ("lookup", Event::Poll),
            ("lookup", Event::Pending),
            ("lookup", Event::Poll),
            ("lookup", Event::Ready),
            ("cancelled", Event::Abandoned),
        ]
    );
}

#[test]
fn remote_hook_failure_disconnects_without_failing_user_poll() {
    let rt = Runtime::new(1, 1).unwrap();
    let (tx, rx) = mpsc::channel();
    let job = instrument(
        "report",
        async {
            coop::yield_now().await;
            42
        },
        move |name, event| {
            tx.send((name, event)).unwrap();
            panic!("collector failure");
        },
    );
    assert_eq!(
        LocalExecutor::new()
            .run_until(rt.spawn(job).unwrap())
            .unwrap(),
        42
    );
    rt.shutdown();
    assert_eq!(
        rx.into_iter().collect::<Vec<_>>(),
        [("report", Event::Poll)]
    );
}

#[test]
fn hook_and_hook_destructor_can_fail_independently() {
    use std::cell::Cell;
    struct Bomb<'a>(&'a Cell<u32>);
    impl Drop for Bomb<'_> {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
            panic!("collector destructor");
        }
    }
    let count = Cell::new(0);
    let bomb = Bomb(&count);
    let job = instrument("faulty", async { 3 }, move |_, _| {
        let _keep = &bomb;
        panic!("collector callback");
    });
    assert_eq!(LocalExecutor::new().run_until(job), 3);
    assert_eq!(count.get(), 1);
}

#[test]
fn pending_drop_reports_abandonment() {
    use std::{
        future::{pending, Future},
        task::{Context, Waker},
    };
    let mut events = Vec::new();
    {
        let mut job =
            std::pin::pin!(instrument("pending", pending::<()>(), |_, event| events.push(event)));
        assert!(job
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending());
    }
    assert_eq!(events, [Event::Poll, Event::Pending, Event::Abandoned]);
}

#[test]
fn a_shutdown_that_gives_up_names_the_blocked_future() {
    use std::time::Duration;
    const LIMIT: Duration = Duration::from_secs(60);
    fn current_index() -> usize {
        std::thread::current()
            .name()
            .unwrap()
            .rsplit('-')
            .next()
            .unwrap()
            .parse()
            .unwrap()
    }
    struct Slow(mpsc::Sender<usize>, mpsc::Receiver<()>);
    impl Drop for Slow {
        fn drop(&mut self) {
            self.0.send(current_index()).unwrap();
            self.1.recv_timeout(LIMIT).unwrap();
        }
    }
    let runtime = Runtime::new(3, 4).unwrap();
    let spawner = runtime.spawner();
    let (started, wait) = mpsc::channel();
    let (release, gate) = mpsc::channel();
    let polling = spawner.spawn(instrument(
        "request",
        async move {
            // A finished child leaves no name behind.
            instrument("parse", async {}, |_, _| {}).await;
            let query = async move {
                started.send(current_index()).unwrap();
                gate.recv_timeout(LIMIT).unwrap();
            };
            instrument("query", query, |_, _| {}).await;
        },
        |_, _| {},
    ));
    let query = wait.recv_timeout(LIMIT).unwrap();
    let (finish, gate) = mpsc::channel();
    let (started, wait) = mpsc::channel();
    let slow = Slow(started, gate);
    let dropping = spawner.spawn(instrument(
        "session",
        async move {
            let _slow = slow;
            std::future::pending::<()>().await;
        },
        |_, _| {},
    ));
    let dropping = dropping.unwrap();
    dropping.abort();
    let session = wait.recv_timeout(LIMIT).unwrap();
    let (block, gate) = mpsc::channel();
    let (started, wait) = mpsc::channel();
    let anonymous = spawner.spawn(async move {
        started.send(()).unwrap();
        gate.recv_timeout(LIMIT).unwrap();
    });
    wait.recv_timeout(LIMIT).unwrap();
    let error = runtime.shutdown_timeout(Duration::ZERO).unwrap_err();
    let mut names = [None; 3];
    assert_ne!(query, session);
    names[query] = Some("query");
    names[session] = Some("session");
    assert_eq!(error.workers().len(), names.len());
    let descriptions = names
        .into_iter()
        .enumerate()
        .map(|(index, name)| {
            let worker = &error.workers()[index];
            assert_eq!(worker.index(), index);
            assert_eq!(worker.task_name(), name);
            match name {
                Some(name) => format!("worker {index} in \"{name}\""),
                None => format!("worker {index}"),
            }
        })
        .collect::<Vec<_>>();
    assert_eq!(
        error.to_string(),
        format!("still running after shutdown: {}", descriptions.join(", "))
    );
    release.send(()).unwrap();
    finish.send(()).unwrap();
    block.send(()).unwrap();
    let ex = LocalExecutor::new();
    ex.run_until(polling.unwrap()).unwrap();
    assert!(ex.run_until(dropping).is_err());
    ex.run_until(anonymous.unwrap()).unwrap();
}
