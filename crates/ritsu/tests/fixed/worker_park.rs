//! Present core only: a pinned submission must reach the worker in the callback.
//! A wakeup supplied by the user runs on worker threads. It may block, and
//! blocking primitives consume the park token the worker sleeps on.
#[path = "../support/runtimes.rs"]
mod runtimes;
use std::{
    future::{pending, Future},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, RecvTimeoutError, SyncSender},
        Arc,
    },
    task::{Context, Wake, Waker},
    thread,
    time::{Duration, Instant},
};

const LIMIT: Duration = Duration::from_secs(20);
const WORKERS: usize = 4;
const CAPACITY: usize = 8;

// Reports its worker, then blocks it in thread::park until released.
struct Block {
    entered: mpsc::Sender<usize>,
    gate: SyncSender<()>,
}
impl Wake for Block {
    fn wake(self: Arc<Self>) {
        let name = thread::current().name().unwrap_or_default().to_owned();
        if let Some(id) = name.strip_prefix("ritsu-") {
            let _ = self.entered.send(id.parse().unwrap());
            let _ = self.gate.send(());
        }
    }
}

fn blocked_waker_leaves_worker_reachable(start: runtimes::Start, waiters: usize) {
    let rt = start(WORKERS, CAPACITY).unwrap();
    let spawner = rt.spawner();
    let (entered, blocked) = mpsc::channel();
    let (gate, release) = mpsc::sync_channel(0);
    let waker = Waker::from(Arc::new(Block { entered, gate }));
    // Park every waiter behind full workers. None is polled again, so each
    // later release, on whatever path, runs exactly one callback.
    let held: Vec<_> = (0..WORKERS * CAPACITY)
        .map(|_| loop {
            // A job stolen during the visit can hide the last free slot.
            match spawner.spawn(pending::<()>()) {
                Ok(task) => break task,
                Err(error) => assert!(error.is_full()),
            }
            thread::yield_now();
        })
        .collect();
    let mut waits: Vec<_> = (0..waiters)
        .map(|_| Box::pin(spawner.spawn_wait(async {})))
        .collect();
    for wait in &mut waits {
        let parked = wait.as_mut().poll(&mut Context::from_waker(&waker));
        assert!(parked.is_pending());
    }
    drop(held);
    // Movable work at one worker makes idle peers race for it and lose.
    let stop = Arc::new(AtomicBool::new(false));
    let flood = {
        let spawner = spawner.clone();
        let stop = stop.clone();
        thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                match spawner.spawn_preferred(0, async {}) {
                    Ok(task) => task.detach(),
                    Err(_) => thread::yield_now(),
                }
            }
        })
    };
    let mut callbacks = 0;
    let mut lost = false;
    while callbacks < waiters && !lost {
        let worker = blocked.recv_timeout(LIMIT).unwrap();
        callbacks += 1;
        // This worker is inside the waker. Submit to it, then let it go on.
        let (done, reached) = mpsc::channel();
        let submitted = spawner.spawn_on(worker, async move {
            let _ = done.send(());
        });
        release.recv_timeout(LIMIT).unwrap();
        let Ok(task) = submitted else { continue };
        task.detach();
        let deadline = Instant::now() + LIMIT;
        while let Err(error) = reached.recv_timeout(Duration::from_micros(100)) {
            assert_eq!(error, RecvTimeoutError::Timeout);
            // Other callbacks may block this worker again in the meantime.
            while blocked.try_recv().is_ok() {
                callbacks += 1;
                release.recv_timeout(LIMIT).unwrap();
            }
            lost = Instant::now() > deadline;
            if lost {
                break;
            }
        }
    }
    stop.store(true, Ordering::Relaxed);
    // Unblock every waker from here on.
    drop(release);
    flood.join().unwrap();
    if lost {
        // Shutdown can hang as well, so leave the workers behind.
        std::mem::forget(rt);
        panic!("a worker slept through a submission after {callbacks} callbacks");
    }
    drop(waits);
    let (done, joined) = mpsc::channel();
    thread::spawn(move || {
        rt.shutdown();
        let _ = done.send(());
    });
    joined.recv_timeout(LIMIT).expect("shutdown lost a worker");
}

fn every(starts: &[runtimes::Start]) {
    let waiters = if cfg!(miri) { 8 } else { 2000 };
    // Each round loses the race only with some probability.
    for start in starts.iter().chain(starts) {
        blocked_waker_leaves_worker_reachable(*start, waiters);
    }
}

#[test]
fn a_waiter_callback_cannot_consume_the_wakeup_of_its_worker() {
    every(runtimes::ALL);
}

// These workers sleep in a kernel queue, which Miri does not support.
#[cfg_attr(miri, ignore)]
#[test]
fn a_waiter_callback_cannot_consume_the_wakeup_of_a_polling_worker() {
    every(runtimes::POLLING);
}
