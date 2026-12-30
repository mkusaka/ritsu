//! Fixed work on two workers. Exclude startup and the peer's asynchronous parking.
#![cfg(all(feature = "counters", not(miri)))]
use ritsu_core_proto::{metrics::workers, runtime::Builder};
use std::{future::poll_fn, task::Poll, thread};

#[test]
fn ready_turn_counts() {
    let cpus = thread::available_parallelism().unwrap().get();
    for owned in [false, true] {
        let builder = Builder::new(2).watch(None);
        #[cfg(feature = "own-event-queues")]
        let builder = if owned {
            builder.own_event_queues()
        } else {
            builder
        };
        #[cfg(not(feature = "own-event-queues"))]
        if owned {
            continue;
        }
        let runtime = builder.build().unwrap();
        let task = runtime.spawn(async move {
            let me: usize = thread::current()
                .name()
                .unwrap()
                .rsplit('-')
                .next()
                .unwrap()
                .parse()
                .unwrap();
            let sample = || workers().into_iter().find(|(i, _)| *i == me).unwrap().1;
            let before = sample();
            let mut turns = 0;
            poll_fn(|cx| {
                if turns == 1000 {
                    return Poll::Ready(());
                }
                turns += 1;
                cx.waker().wake_by_ref();
                Poll::Pending
            })
            .await;
            let after = sample();
            let delta = |key| {
                before
                    .iter()
                    .zip(after)
                    .find(|((k, _), _)| *k == key)
                    .map(|((_, a), (_, b))| b - a)
                    .unwrap()
            };
            let mut counts = Vec::new();
            for key in [
                "polls",
                "locks",
                "calls",
                "offers",
                "moves",
                "sleeps",
                "lookout_locks",
                "fetches",
                "fetch_role_miss",
            ] {
                let n = delta(key);
                counts.push((key, n));
                assert_eq!(
                    n,
                    if matches!(key, "polls" | "locks") {
                        1000
                    } else {
                        0
                    },
                    "{key}"
                );
            }
            #[cfg(feature = "few-cpus")]
            {
                let scans = delta("sweeps");
                assert_eq!(scans > 0, cfg!(target_os = "linux") && owned && cpus < 2);
                counts.push(("sweeps", scans));
            }
            println!(
                "workers=2 cpus={cpus} owned={owned} trial={} {counts:?}",
                cfg!(feature = "few-cpus")
            );
        });
        runtime.block_on(task).unwrap();
    }
}
