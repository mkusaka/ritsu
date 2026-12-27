//! What the look at other workers costs with 2, 8 and 64 workers. Counts for each second.
//!
//!     cargo run --release -p ritsu-core-proto --features counters --example watching
use ritsu_core_proto::runtime::{counts, Builder, Runtime};
use std::{
    future::poll_fn,
    hint::spin_loop,
    task::Poll,
    thread,
    time::{Duration, Instant},
};

/// Starts the load on this many workers.
type Start = fn(&Runtime, usize);

const TIME: Duration = Duration::from_secs(2);

async fn yield_now() {
    let mut first = true;
    poll_fn(|context| {
        if std::mem::take(&mut first) {
            context.waker().wake_by_ref();
            return Poll::Pending;
        }
        Poll::Ready(())
    })
    .await
}

/// Short turns until the end of the measurement.
async fn compute(turn: Duration) {
    let end = Instant::now() + 2 * TIME;
    while Instant::now() < end {
        let next = Instant::now() + turn;
        while Instant::now() < next {
            spin_loop();
        }
        yield_now().await;
    }
}

fn main() {
    println!("| Workers | Load | Looks | Reads of a worker | Sleeps that ended by their limit | All sleeps |");
    println!("| ---: | --- | ---: | ---: | ---: | ---: |");
    for workers in [2, 8, 64] {
        let load: [(&str, Start); 5] = [
            ("idle", |_, _| ()),
            ("one long turn", |runtime, _| {
                runtime.spawn(async { thread::sleep(2 * TIME) }).detach();
            }),
            ("one worker with turns of 20 µs", |runtime, _| {
                runtime.spawn(compute(Duration::from_micros(20))).detach();
            }),
            ("1,000 short tasks a second", |_, _| ()),
            ("all busy with turns of 20 µs", |runtime, workers| {
                for _ in 0..workers {
                    runtime.spawn(compute(Duration::from_micros(20))).detach();
                }
            }),
        ];
        for (at, (name, start)) in load.into_iter().enumerate() {
            let runtime = Builder::new(workers).build().unwrap();
            start(&runtime, workers);
            thread::sleep(Duration::from_millis(500));
            let (begin, before) = (Instant::now(), counts());
            while begin.elapsed() < TIME {
                if at == 3 {
                    runtime.spawn(async { yield_now().await }).detach();
                    thread::sleep(Duration::from_millis(1));
                } else {
                    thread::sleep(TIME / 10);
                }
            }
            let seconds = begin.elapsed().as_secs_f64();
            let after = counts();
            let rate = |name| {
                let at = after.iter().position(|(other, _)| *other == name).unwrap();
                (after[at].1 - before[at].1) as f64 / seconds
            };
            let values = ["looks", "reads", "limits", "sleeps"].map(rate);
            println!(
                "| {workers} | {name} | {:.0} | {:.0} | {:.0} | {:.0} |",
                values[0], values[1], values[2], values[3]
            );
            // A long turn would only delay the next row.
            let _ = runtime.shutdown(Duration::from_secs(5));
        }
    }
}
