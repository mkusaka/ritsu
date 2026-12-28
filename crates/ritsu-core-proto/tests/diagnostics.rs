//! Names and counters of `ritsu::diagnostics` with tasks of the new core.
#![cfg(feature = "diagnostics")]
use ritsu::{
    coop,
    diagnostics::{instrument, snapshot, Event},
};
use ritsu_core_proto::{
    local::spawn_local,
    runtime::{block_on, Builder},
};
use std::{
    future::pending,
    sync::{mpsc, Arc, Mutex},
    time::Duration,
};

const LIMIT: Duration = Duration::from_secs(60);

#[test]
fn hooks_see_every_step_of_a_task_and_may_fail() {
    let runtime = Builder::new(2).build().unwrap();
    let events = Arc::new(Mutex::new(Vec::new()));
    let log = events.clone();
    let work = async {
        coop::yield_now().await;
        42
    };
    let job = instrument("lookup", work, move |name, event| {
        log.lock().unwrap().push((name, event));
        assert_ne!(event, Event::Ready, "scripted");
    });
    // The failure of a hook is not one of the task.
    assert_eq!(block_on(runtime.spawn(job)), Ok(42));
    let polled = [Event::Poll, Event::Pending, Event::Poll, Event::Ready];
    let expected: Vec<_> = polled.map(|event| ("lookup", event)).into();
    assert_eq!(*events.lock().unwrap(), expected);

    let (sender, seen) = mpsc::channel();
    let hook = move |name, event| sender.send((name, event)).unwrap();
    let cancelled = runtime.spawn(instrument("waits", pending::<()>(), hook));
    assert_eq!(seen.recv_timeout(LIMIT), Ok(("waits", Event::Poll)));
    assert_eq!(seen.recv_timeout(LIMIT), Ok(("waits", Event::Pending)));
    drop(cancelled);
    assert_eq!(seen.recv_timeout(LIMIT), Ok(("waits", Event::Abandoned)));
    runtime.shutdown(LIMIT).unwrap();
}

// In a poll and in a destructor, of a task that can move and of a local one.
#[test]
fn a_stuck_worker_names_the_innermost_future() {
    struct Slow(mpsc::Sender<()>, mpsc::Receiver<()>);
    impl Drop for Slow {
        fn drop(&mut self) {
            self.0.send(()).unwrap();
            self.1.recv().unwrap();
        }
    }
    for local in [false, true] {
        for in_drop in [false, true] {
            let runtime = Builder::new(2).build().unwrap();
            let (started, running) = mpsc::channel();
            let (release, wait) = mpsc::channel();
            let slow = Slow(started, wait);
            let inner = async move {
                let slow = slow;
                if in_drop {
                    // Its destructor runs when the task is cancelled.
                    slow.0.send(()).unwrap();
                    pending::<()>().await;
                }
                drop(slow);
            };
            let named = instrument("request", instrument("query", inner, |_, _| {}), |_, _| {});
            let parent = runtime.spawn(async move {
                if local {
                    spawn_local(named).detach();
                } else {
                    named.await;
                }
            });
            running.recv_timeout(LIMIT).unwrap();
            let stuck = std::thread::spawn(move || runtime.shutdown(Duration::from_millis(300)));
            if in_drop {
                running.recv_timeout(LIMIT).unwrap();
            }
            let stuck = stuck.join().unwrap().unwrap_err();
            assert_eq!(stuck.workers.len(), 1);
            assert_eq!(stuck.task_names, [Some("query")], "{local} {in_drop}");
            let text = stuck.to_string();
            assert!(text.contains("in \"query\""), "{text}");
            release.send(()).unwrap();
            drop(parent);
        }
    }
}

#[test]
fn counters_see_the_turns_of_a_worker() {
    let runtime = Builder::new(1).build().unwrap();
    let before = snapshot();
    block_on(runtime.spawn(async {
        for _ in 0..=coop::DEFAULT_BUDGET {
            coop::checkpoint().await;
        }
        coop::yield_now().await;
    }))
    .unwrap();
    let after = snapshot();
    // Other tests of this process count as well.
    assert!(after.polls - before.polls >= 3);
    assert!(after.budget_yields - before.budget_yields >= 1);
    assert!(after.explicit_yields - before.explicit_yields >= 1);
    runtime.shutdown(LIMIT).unwrap();
}
