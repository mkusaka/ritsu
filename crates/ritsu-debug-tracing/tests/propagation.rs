#![cfg(not(miri))]

use ritsu_core_proto::{local, runtime::Builder};
use ritsu_debug::{history, named, Filter};
use ritsu_debug_tracing::Timeline;
use std::{
    future::{pending, poll_fn},
    sync::mpsc,
    task::Poll,
    thread,
    time::Duration,
};
use tracing::{info, info_span, Instrument, Span};
use tracing_subscriber::prelude::*;

const LIMIT: Duration = Duration::from_secs(3);

fn current() -> Option<&'static str> {
    Span::current().metadata().map(|m| m.name())
}

#[test]
fn spans_follow_polls_on_both_cores_and_manual_guard_leaks_are_visible() {
    tracing::subscriber::set_global_default(
        tracing_subscriber::registry()
            .with(Timeline::with_fields(&["request"]))
            .with(tracing_subscriber::fmt::layer().with_test_writer()),
    )
    .unwrap();
    ritsu_debug::start();

    let present = ritsu::Runtime::new(1, 8).unwrap();
    let mut polls = 0;
    let span = info_span!("present_request");
    let task = present
        .spawn(
            poll_fn(move |cx| {
                assert_eq!(current(), Some("present_request"));
                polls += 1;
                if polls == 2 {
                    Poll::Ready(())
                } else {
                    cx.waker().wake_by_ref();
                    Poll::Pending
                }
            })
            .instrument(span),
        )
        .unwrap();
    ritsu::LocalExecutor::new().run_until(task).unwrap();
    let neighbor = present
        .spawn(async {
            assert_eq!(current(), None);
        })
        .unwrap();
    ritsu::LocalExecutor::new().run_until(neighbor).unwrap();
    drop(present);

    let moving = Builder::new(2)
        .watch(Some(Duration::from_millis(1)))
        .build()
        .unwrap();
    let (ready, registered) = mpsc::channel();
    let (blocked, blocking) = mpsc::channel();
    let (release, held) = mpsc::channel();
    let (resumed, result) = mpsc::channel();
    let mut first = Some((ready, blocked, held));
    let span = info_span!("moving_request", request = 17, secret = "do not copy this");
    let moving_task = moving.spawn(named(
        "moving request",
        poll_fn(move |cx| {
            assert_eq!(current(), Some("moving_request"));
            let worker = thread::current().id();
            if let Some((ready, blocked, held)) = first.take() {
                local::spawn_local(async move {
                    assert_eq!(current(), None);
                    blocked.send(()).unwrap();
                    let _ = held.recv_timeout(LIMIT);
                })
                .detach();
                ready.send((worker, cx.waker().clone())).unwrap();
                Poll::Pending
            } else {
                info!(request = 17, secret = "not in a trace", "resumed");
                resumed.send(worker).unwrap();
                Poll::Ready(())
            }
        })
        .instrument(span),
    ));
    let (first, wake) = registered.recv_timeout(LIMIT).unwrap();
    blocking.recv_timeout(LIMIT).unwrap();
    wake.wake();
    assert_ne!(first, result.recv_timeout(LIMIT).unwrap());
    release.send(()).unwrap();
    moving.block_on(moving_task).unwrap();
    let captured = history(Filter::Name("moving request"));
    assert_eq!(captured.tasks.len(), 1);
    assert!(captured.tasks[0]
        .segments
        .iter()
        .any(|s| s.moved_from.is_some()));
    assert!(captured.guard_leaks.is_empty());
    let mut trace = Vec::new();
    captured.write_trace(&mut trace).unwrap();
    let trace = String::from_utf8(trace).unwrap();
    assert!(trace.contains("\"request\",\"17\""));
    assert!(!trace.contains("not in a trace") && !trace.contains("do not copy this"));
    assert!(trace.contains("\"file\":\"propagation.rs\""));
    assert!(!trace.contains("tests/propagation.rs"));
    let value: serde_json::Value = serde_json::from_str(&trace).unwrap();
    let events = value["traceEvents"].as_array().unwrap();
    for phase in ["enter", "exit"] {
        assert_eq!(
            events
                .iter()
                .filter(|event| event["cat"] == "application" && event["args"]["phase"] == phase)
                .count(),
            2
        );
    }
    assert_eq!(
        events
            .iter()
            .filter(|event| event["cat"] == "application span")
            .count(),
        2
    );

    struct Dropped(mpsc::Sender<Option<&'static str>>);
    impl Drop for Dropped {
        fn drop(&mut self) {
            self.0.send(current()).unwrap();
        }
    }
    let (drop_spans, dropped) = mpsc::channel();
    let (entered, running) = mpsc::channel();
    let cancelled = moving.spawn(
        async move {
            let _guard = Dropped(drop_spans);
            entered.send(()).unwrap();
            pending::<()>().await;
        }
        .instrument(info_span!("cancelled_request")),
    );
    running.recv_timeout(LIMIT).unwrap();
    cancelled.abort();
    assert!(moving.block_on(cancelled).is_err());
    assert_eq!(
        dropped.recv_timeout(LIMIT).unwrap(),
        Some("cancelled_request")
    );
    let neighbor = moving.spawn(async {
        assert_eq!(current(), None);
    });
    moving.block_on(neighbor).unwrap();

    let (checked, check) = mpsc::channel();
    moving
        .spawn(async move {
            local::spawn_local(async move {
                let span = info_span!("planted_held_guard");
                let _entered = span.enter();
                let (send, receive) = ritsu::channel::oneshot::channel();
                local::spawn_local(async move {
                    send.send(current()).unwrap();
                })
                .detach();
                let leaked = ritsu_debug::at(receive).await.unwrap();
                assert_eq!(leaked, Some("planted_held_guard"));
                checked.send(()).unwrap();
            })
            .detach();
        })
        .detach();
    check.recv_timeout(LIMIT).unwrap();
    let history = history(Filter::All);
    assert!(history
        .guard_leaks
        .iter()
        .any(|row| row.span == "planted_held_guard" && row.await_site.is_some()));
}
