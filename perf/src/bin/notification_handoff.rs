//! Real two-driver notification and barrier handoffs. One outstanding
//! exchange keeps watch revisions distinct and avoids notification merges.
use ritsu::{
    sync::{VersionListener, VersionedEvent},
    LocalExecutor,
};
use std::{future::Future, sync::Arc, thread, time::Instant};
use tokio::sync::watch;

#[path = "../worker_cpu.rs"]
mod worker_cpu;

const WARMUP: u64 = 128;
const COUNT: u64 = 2048;

trait Side: Send {
    async fn signal(&mut self, revision: u64);
    async fn wait(&mut self, revision: u64);
    fn leaders(&self) -> u64 {
        0
    }
}

struct Revision(VersionedEvent, VersionListener);
impl Side for Revision {
    async fn signal(&mut self, n: u64) {
        assert_eq!(self.0.notify(), Some(n));
    }
    async fn wait(&mut self, n: u64) {
        assert_eq!(self.1.changed().await, Some(n));
    }
}
struct Watch(watch::Sender<u64>, watch::Receiver<u64>);
impl Side for Watch {
    async fn signal(&mut self, n: u64) {
        self.0.send(n).unwrap();
    }
    async fn wait(&mut self, n: u64) {
        self.1.changed().await.unwrap();
        assert_eq!(*self.1.borrow(), n);
    }
}
struct Signal<N>(Arc<N>, Arc<N>);
struct Meeting<B>(Arc<B>, u64);
macro_rules! primitive {
    ($notify:ty,$barrier:ty) => {
        impl Side for Signal<$notify> {
            async fn signal(&mut self, _: u64) {
                self.0.notify_one();
            }
            async fn wait(&mut self, _: u64) {
                self.1.notified().await;
            }
        }
        impl Side for Meeting<$barrier> {
            async fn signal(&mut self, _: u64) {
                self.1 += u64::from(self.0.wait().await.is_leader());
            }
            async fn wait(&mut self, n: u64) {
                self.signal(n).await;
            }
            fn leaders(&self) -> u64 {
                self.1
            }
        }
    };
}
primitive!(ritsu::sync::Notify, ritsu::sync::Barrier);
primitive!(tokio::sync::Notify, tokio::sync::Barrier);

fn drive<F: Future>(tokio: bool, work: F) -> F::Output {
    if tokio {
        tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(work)
    } else {
        LocalExecutor::new().run_until(work)
    }
}

fn sample<S: Side>(tokio: bool, round: usize, engine: &str, case: &str, mut a: S, mut b: S) {
    let (elapsed, mut latency, leaders) = thread::scope(|scope| {
        let peer = scope.spawn(move || {
            worker_cpu::bind_worker("RITSU_HANDOFF_CPUS", 1);
            drive(tokio, async {
                for n in 1..=WARMUP + COUNT {
                    b.wait(n).await;
                    b.signal(n).await;
                }
                b.leaders()
            })
        });
        let (elapsed, latency) = drive(tokio, async {
            let mut latency = Vec::with_capacity(COUNT as usize);
            for n in 1..=WARMUP {
                a.signal(n).await;
                a.wait(n).await;
            }
            let start = Instant::now();
            for n in WARMUP + 1..=WARMUP + COUNT {
                let now = Instant::now();
                a.signal(n).await;
                a.wait(n).await;
                latency.push(now.elapsed().as_nanos());
            }
            (start.elapsed().as_nanos(), latency)
        });
        (elapsed, latency, a.leaders() + peer.join().unwrap())
    });
    if case == "barrier" {
        assert_eq!(leaders, 2 * (WARMUP + COUNT));
    }
    latency.sort_unstable();
    let pct = |n: usize| latency[(latency.len() * n).div_ceil(1000) - 1];
    let driver = if tokio { "tokio" } else { "ritsu" };
    println!(
        "{driver},{engine},{case},{round},{COUNT},{elapsed},{},{},{}",
        pct(500),
        pct(990),
        pct(999)
    );
}

fn run(tokio: bool, round: usize, native: bool) {
    macro_rules! cases {
        ($name:literal,$notify:ty,$barrier:ty) => {
            let one = Arc::new(<$notify>::new());
            let two = Arc::new(<$notify>::new());
            sample(
                tokio,
                round,
                $name,
                "notify",
                Signal(one.clone(), two.clone()),
                Signal(two, one),
            );
            let shared = Arc::new(<$barrier>::new(2));
            sample(
                tokio,
                round,
                $name,
                "barrier",
                Meeting(shared.clone(), 0),
                Meeting(shared, 0),
            );
        };
    }
    if native {
        let a = VersionedEvent::new();
        let b = VersionedEvent::new();
        let (rx, ry) = (a.subscribe(), b.subscribe());
        sample(
            tokio,
            round,
            "ritsu",
            "revision",
            Revision(a, ry),
            Revision(b, rx),
        );
        cases!("ritsu", ritsu::sync::Notify, ritsu::sync::Barrier);
    } else {
        let (a, rx) = watch::channel(0);
        let (b, ry) = watch::channel(0);
        sample(
            tokio,
            round,
            "tokio",
            "revision",
            Watch(a, ry),
            Watch(b, rx),
        );
        cases!("tokio", tokio::sync::Notify, tokio::sync::Barrier);
    }
}

fn main() {
    worker_cpu::bind_worker("RITSU_HANDOFF_CPUS", 0);
    println!("driver,engine,case,round,exchanges,elapsed_ns,p50_ns,p99_ns,p999_ns");
    for r in 0..=8 {
        for first in [true, false] {
            let tokio = first == (r % 2 == 0);
            let native = (r % 4 < 2) == first;
            run(tokio, r, native);
            run(tokio, r, !native);
        }
    }
}
