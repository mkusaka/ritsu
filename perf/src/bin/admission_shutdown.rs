//! Release an in-flight poll after close. Count cancelled, unstarted tasks.
#[path = "../../../crates/ritsu/tests/support/backends.rs"]
mod backends;
use ritsu::{runtime::SpawnErrorKind, Cancelled, LocalExecutor};
use std::{
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

fn main() {
    println!("engine,capacity,round,ns");
    for capacity in [64, 1024, 4096] {
        for atomic in [false, true] {
            for round in 0..=8 {
                let runtime = if atomic {
                    backends::slots(1, capacity)
                } else {
                    backends::atomic(1, capacity)
                }
                .unwrap();
                let engine = if atomic { "slots" } else { "legacy" };
                let spawner = runtime.spawner();
                let (send, wait) = mpsc::channel();
                let (release, blocked) = mpsc::channel();
                let blocker = runtime
                    .spawn(async move {
                        send.send(()).unwrap();
                        blocked.recv_timeout(Duration::from_secs(5)).unwrap();
                    })
                    .unwrap();
                wait.recv_timeout(Duration::from_secs(5)).unwrap();
                let queued: Vec<_> = (1..capacity)
                    .map(|_| runtime.spawn(async {}).unwrap())
                    .collect();
                let closing = thread::spawn(move || runtime.shutdown());
                while !matches!(spawner.spawn(async {}), Err(e) if e.kind() == SpawnErrorKind::Closed)
                {
                    thread::yield_now();
                }
                let start = Instant::now();
                release.send(()).unwrap();
                closing.join().unwrap();
                let ns = start.elapsed().as_nanos();
                let ex = LocalExecutor::new();
                ex.run_until(blocker).unwrap();
                for task in queued {
                    assert_eq!(ex.run_until(task), Err(Cancelled.into()));
                }
                println!("{engine},{capacity},{round},{ns}");
            }
        }
    }
}
