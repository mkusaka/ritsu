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
