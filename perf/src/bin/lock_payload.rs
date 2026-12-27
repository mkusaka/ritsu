//! Cost of a mutex as a function of the size of the protected value.
//!
//! Engines and cases rotate inside every round. Most samples are short, so a
//! loaded machine preempts few of them. Compare medians and quartiles. The
//! `ritsu-box` rows protect a `Box`, which is what boxing the value inside the
//! mutex would cost. Round zero is a warmup.
use ritsu::LocalExecutor;
use std::{
    future::Future,
    hint::black_box,
    mem::size_of_val,
    pin::pin,
    sync::Barrier,
    task::{Context, Poll, Waker},
    thread,
    time::Instant,
};

const THREADS: usize = 4;

fn row(engine: &str, case: &str, bytes: usize, round: usize, ops: usize, value: u128) {
    println!("{engine},{case},{bytes},{round},{ops},{value}");
}

macro_rules! engine {
    ($name:literal, $mutex:path, $make:expr, $bytes:expr, $round:expr) => {{
        use $mutex as Mutex;
        let (bytes, round) = ($bytes, $round);
        let ops = if bytes > 4096 { 64 } else { 1024 };
        let executor = LocalExecutor::new();

        // The lock is free on every call.
        let lock = Mutex::new($make);
        let start = Instant::now();
        executor.run_until(async {
            for _ in 0..ops {
                let mut guard = lock.lock().await;
                guard[0] = black_box(guard[0].wrapping_add(1));
            }
        });
        row($name, "free", bytes, round, ops, start.elapsed().as_nanos());

        // A queued waiter receives the lock from the previous guard.
        let mut cx = Context::from_waker(Waker::noop());
        let mut guard = executor.run_until(lock.lock());
        if round == 0 {
            row(
                $name,
                "guard_size",
                bytes,
                round,
                1,
                size_of_val(&guard) as u128,
            );
        }
        let start = Instant::now();
        for _ in 0..ops {
            let mut waiter = pin!(lock.lock());
            assert!(waiter.as_mut().poll(&mut cx).is_pending());
            drop(guard);
            let Poll::Ready(next) = waiter.as_mut().poll(&mut cx) else {
                panic!("the waiter was selected");
            };
            guard = next;
            guard[0] = black_box(guard[0].wrapping_add(1));
        }
        row(
            $name,
            "handoff",
            bytes,
            round,
            ops,
            start.elapsed().as_nanos(),
        );
        drop(guard);

        // Construction and destruction without any locking.
        let start = Instant::now();
        for _ in 0..ops {
            let _ = black_box(Mutex::new($make));
        }
        row(
            $name,
            "build",
            bytes,
            round,
            ops,
            start.elapsed().as_nanos(),
        );

        // Threads with their own executors race for one lock.
        let gate = Barrier::new(THREADS + 1);
        let elapsed = thread::scope(|scope| {
            let workers: Vec<_> = (0..THREADS)
                .map(|_| {
                    scope.spawn(|| {
                        let executor = LocalExecutor::new();
                        gate.wait();
                        executor.run_until(async {
                            for _ in 0..ops {
                                let mut guard = lock.lock().await;
                                guard[0] = black_box(guard[0].wrapping_add(1));
                            }
                        });
                    })
                })
                .collect();
            gate.wait();
            let start = Instant::now();
            for worker in workers {
                worker.join().unwrap();
            }
            start.elapsed().as_nanos()
        });
        row($name, "threads", bytes, round, THREADS * ops, elapsed);

        // Visit many locks in a fixed scattered order, as with one lock per
        // connection. An extra pointer costs an extra cache miss here.
        if bytes <= 1024 {
            let count = (16 << 20) / bytes.max(256);
            let locks: Vec<_> = (0..count).map(|_| Mutex::new($make)).collect();
            let start = Instant::now();
            executor.run_until(async {
                let mut at = 0;
                for _ in 0..ops {
                    at = (at + 40_503) % count;
                    let mut guard = locks[at].lock().await;
                    guard[0] = black_box(guard[0].wrapping_add(1));
                }
            });
            row(
                $name,
                "scattered",
                bytes,
                round,
                ops,
                start.elapsed().as_nanos(),
            );
        }
    }};
}

fn suite<const N: usize>(round: usize) {
    for i in 0..4 {
        match (i + round) % 4 {
            0 => engine!("ritsu", ritsu::sync::Mutex, [0u8; N], N, round),
            1 => engine!(
                "ritsu-box",
                ritsu::sync::Mutex,
                Box::new([0u8; N]),
                N,
                round
            ),
            2 => engine!("tokio", tokio::sync::Mutex, [0u8; N], N, round),
            _ => engine!("async-lock", async_lock::Mutex, [0u8; N], N, round),
        }
    }
}

fn main() {
    let rounds = std::env::args()
        .nth(1)
        .map_or(20, |n| n.parse().expect("a number of rounds"));
    println!("engine,case,bytes,round,ops,value");
    for round in 0..=rounds {
        suite::<8>(round);
        suite::<1024>(round);
        suite::<65536>(round);
    }
}
