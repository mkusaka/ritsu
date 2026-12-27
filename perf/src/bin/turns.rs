//! A producer and a consumer on one thread cannot change readiness while
//! their peer is polling. This guards against a busy-wait optimization
//! making single-thread backpressure substantially more expensive.
use ritsu::{channel as mpmc, LocalExecutor};
use std::time::Instant;

macro_rules! measure {
    ($engine:ident,$round:expr,$capacity:expr) => {{
        let count = 32_768;
        let (tx, rx) = $engine::bounded($capacity);
        let driver = LocalExecutor::new();
        let start = Instant::now();
        driver.run_until(smol::future::zip(
            async {
                for i in 0..count {
                    tx.send(i).await.unwrap();
                }
            },
            async {
                for i in 0..count {
                    assert_eq!(rx.recv().await, Ok(i));
                }
            },
        ));
        println!(
            "{},{},{},{},{}",
            stringify!($engine),
            $round,
            $capacity,
            count,
            start.elapsed().as_nanos()
        );
    }};
}
fn main() {
    println!("engine,round,capacity,messages,elapsed_ns");
    for round in 0..=12 {
        for capacity in [1, 64] {
            if round % 2 == 0 {
                measure!(mpmc, round, capacity);
                measure!(async_channel, round, capacity);
            } else {
                measure!(async_channel, round, capacity);
                measure!(mpmc, round, capacity);
            }
        }
    }
}
