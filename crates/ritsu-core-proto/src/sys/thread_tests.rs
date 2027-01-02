pub(crate) use super::chosen::thread::*;
use crate::{
    runtime::{block_on, Builder as RuntimeBuilder},
    task::JoinError,
};
use std::{
    cell::{Cell, RefCell},
    future::{pending, Future},
    io,
    pin::pin,
    sync::Arc,
    task::{Context, Wake, Waker},
    time::Duration,
};

thread_local! {
    static LEFT: Cell<Option<usize>> = const { Cell::new(None) };
    static LIVE: Arc<()> = Arc::new(());
    static BEFORE: RefCell<Option<Box<dyn FnOnce() + Send>>> = const { RefCell::new(None) };
}

pub(crate) fn before_next_spawn(before: impl FnOnce() + Send + 'static) {
    BEFORE.with(|slot| assert!(slot.borrow_mut().replace(Box::new(before)).is_none()));
}

pub(crate) struct Builder(std::thread::Builder);
impl Builder {
    pub(crate) fn new() -> Self {
        Self(std::thread::Builder::new())
    }

    pub(crate) fn name(self, name: String) -> Self {
        Self(self.0.name(name))
    }

    pub(crate) fn spawn(self, run: impl FnOnce() + Send + 'static) -> io::Result<JoinHandle<()>> {
        let before = BEFORE.with(|slot| slot.borrow_mut().take());
        let run = move || {
            if let Some(before) = before {
                before();
            }
            run();
        };
        if let Some(left) = LEFT.get() {
            LEFT.set(left.checked_sub(1));
            if left == 0 {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            let live = LIVE.with(Arc::clone);
            return self.0.spawn(move || {
                run();
                drop(live);
            });
        }
        self.0.spawn(run)
    }
}

#[test]
fn a_failed_worker_or_lookout_start_unwinds_the_partial_runtime() {
    for allowed in 0..=2 {
        LEFT.set(Some(allowed));
        let result = RuntimeBuilder::new(2).build();
        assert_eq!(result.err().unwrap().kind(), io::ErrorKind::WouldBlock);
        assert_eq!(LEFT.get(), None);
        assert_eq!(LIVE.with(Arc::strong_count), 1, "worker left behind");
    }
    let runtime = RuntimeBuilder::new(2).build().unwrap();
    assert_eq!(block_on(runtime.spawn(async { 7 })), Ok(7));
    runtime.shutdown(Duration::from_secs(60)).unwrap();
}

#[test]
fn a_failed_notification_thread_returns_the_batch_to_the_closer() {
    struct Report(
        std::sync::mpsc::Sender<std::thread::ThreadId>,
        std::sync::mpsc::Sender<()>,
    );
    impl Wake for Report {
        fn wake(self: Arc<Self>) {
            self.0.send(current().id()).unwrap();
            self.1.send(()).unwrap();
        }
    }
    let runtime = RuntimeBuilder::new(1).limit(1).build().unwrap();
    // The worker keeps the place until the waiter was called. Otherwise it could cancel the task
    // before the closer refuses the waiter, and pass the place on.
    let (entered, begun) = std::sync::mpsc::channel();
    let (open, gate) = std::sync::mpsc::channel();
    let held = runtime.spawn(async move {
        entered.send(()).unwrap();
        gate.recv().unwrap();
        pending::<()>().await
    });
    begun.recv().unwrap();
    let spawner = runtime.spawner();
    let mut wait = pin!(spawner.spawn_wait(async {}));
    let (tx, rx) = std::sync::mpsc::channel();
    let waker = Waker::from(Arc::new(Report(tx, open)));
    assert!(wait
        .as_mut()
        .poll(&mut Context::from_waker(&waker))
        .is_pending());
    LEFT.set(Some(0));
    runtime.shutdown(Duration::from_secs(60)).unwrap();
    assert_eq!(LEFT.get(), None);
    assert_eq!(rx.try_recv().unwrap(), current().id());
    assert!(rx.try_recv().is_err());
    assert_eq!(block_on(block_on(wait)), Err(JoinError::Closed));
    assert!(block_on(held).unwrap_err().is_cancelled());
}
