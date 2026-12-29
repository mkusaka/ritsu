//! Look inside the last destructor, before the worker can report retirement.
use super::{block_on, current, Builder, Rolls};
use crate::local::spawn_local;
use std::{future::poll_fn, sync::mpsc, task::Poll, time::Duration};

struct Observe(mpsc::Sender<(usize, usize, bool, bool)>);

impl Drop for Observe {
    fn drop(&mut self) {
        let owner = current().unwrap();
        let pinned = owner.pinned_count.get();
        let seen = owner.home.shared.with(0, |roll| {
            (
                roll.iter().count(),
                pinned,
                roll.is_done(),
                owner.told.get(),
            )
        });
        // A panic in Drop can become a task error. Check the observation outside.
        self.0.send(seen).unwrap();
    }
}

#[test]
fn listed_through_destruction() {
    for pinned in [false, true] {
        for cancel in [false, true] {
            let runtime = Builder::new(1).build().unwrap();
            let spawner = runtime.spawner();
            let (send, seen) = mpsc::channel();
            let guard = Observe(send);
            let (send, started) = mpsc::channel();
            let mut first = Some(send);
            let work = poll_fn(move |cx| {
                let _ = &guard;
                if let Some(send) = first.take() {
                    send.send(cx.waker().clone()).unwrap();
                    return Poll::Pending;
                }
                Poll::Ready(())
            });
            if pinned {
                block_on(runtime.spawn(async move { spawn_local(work).detach() })).unwrap();
            } else {
                runtime.spawn(work).detach();
            }
            let wake = started.recv().unwrap();
            spawner.shared().refuse();
            let limit = Duration::from_secs(5);
            if cancel {
                runtime.shutdown(limit).unwrap();
            } else {
                wake.wake();
                runtime.shutdown_graceful(limit, limit).unwrap();
            }
            let (listed, local, done, told) = seen.recv().unwrap();
            assert!(!done);
            assert_eq!(local, usize::from(pinned));
            if pinned {
                // Its parent may still await deferred removal from the roll.
                assert!(!told);
            } else {
                assert_eq!(listed, 1);
            }
            assert!(spawner.shared().with(0, |roll| roll.is_done()));
        }
    }
}
