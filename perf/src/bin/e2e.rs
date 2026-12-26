//! Remote producer -> registered one-shot -> local child -> waiting parent.
//! The producer cannot publish until the child's first Pending.
#![forbid(unsafe_code)]
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{
    alloc::System,
    future::{poll_fn, Future},
    sync::mpsc::sync_channel,
    task::Poll,
    time::Instant,
};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;
const N: usize = 2048;

macro_rules! trial {
    ($close:expr,$sender:ty,$make:expr,$spawn:expr) => {{
        let (handoff, commands) = sync_channel::<($sender, usize)>(1);
        let close = $close;
        let producer = std::thread::spawn(move || {
            for (tx, id) in commands {
                if !close {
                    tx.send(id).unwrap();
                }
            }
        });
        let mut samples = Vec::with_capacity(N);
        for id in 0..N + 32 {
            let start = Instant::now();
            let (tx, rx) = $make;
            let mut begin = Some((handoff.clone(), tx));
            let child = async move {
                let mut rx = std::pin::pin!(rx);
                poll_fn(move |cx| {
                    let state = rx.as_mut().poll(cx);
                    if let Some((publish, tx)) = begin.take() {
                        assert!(state.is_pending());
                        publish.send((tx, id)).unwrap();
                        return Poll::Pending;
                    }
                    state.map(Result::ok)
                })
                .await
            };
            let outcome = ($spawn)(child).await.unwrap();
            assert_eq!(outcome, (!close).then_some(id));
            if id >= 32 {
                samples.push(start.elapsed().as_nanos());
            }
        }
        drop(handoff);
        producer.join().unwrap();
        samples
    }};
}

fn main() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let set = tokio::task::LocalSet::new();
    let local = ritsu::LocalExecutor::new();
    let compact = ritsu::compact::Executor::with_capacity(8);
    println!("round,engine,case,n,p50_ns,p95_ns,p99_ns,max_ns,allocations,bytes");
    for round in 0..=12 {
        for close in [false, true] {
            for step in 0..5 {
                let index = (step + round) % 5;
                let region = Region::new(GLOBAL);
                let mut samples = match index {
                    0 => set.block_on(&rt, async {
                        trial!(
                            close,
                            tokio::sync::oneshot::Sender<usize>,
                            tokio::sync::oneshot::channel(),
                            tokio::task::spawn_local
                        )
                    }),
                    1 => local.run_until(async {
                        trial!(
                            close,
                            ritsu::oneshot::Sender<usize>,
                            ritsu::oneshot::channel(),
                            |job| local.spawn_local(job)
                        )
                    }),
                    3 => set.block_on(&rt, async {
                        trial!(
                            close,
                            ritsu::oneshot::Sender<usize>,
                            ritsu::oneshot::channel(),
                            tokio::task::spawn_local
                        )
                    }),
                    4 => local.run_until(async {
                        trial!(
                            close,
                            tokio::sync::oneshot::Sender<usize>,
                            tokio::sync::oneshot::channel(),
                            |job| local.spawn_local(job)
                        )
                    }),
                    _ => compact.run_until(async {
                        trial!(
                            close,
                            ritsu::oneshot::Sender<usize>,
                            ritsu::oneshot::channel(),
                            |job| compact.spawn_local(job)
                        )
                    }),
                };
                let stats = region.change();
                samples.sort_unstable();
                let q = |p: usize| samples[(p * N).div_ceil(100) - 1];
                let name = ["tokio", "local", "compact", "tokio_ritsu", "local_tokio"][index];
                let case = if close { "close" } else { "send" };
                println!(
                    "{round},{name},{case},{N},{},{},{},{},{},{}",
                    q(50),
                    q(95),
                    q(99),
                    q(100),
                    stats.allocations,
                    stats.bytes_allocated
                );
            }
        }
    }
}
