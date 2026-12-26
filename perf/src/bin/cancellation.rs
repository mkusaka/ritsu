//! Cancellation token creation, registered broadcast and late arrival.
//! Each comparator has an atomic sticky flag and shared ownership.
use ritsu::sync::{CancellationToken, Event};
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{
    alloc::System,
    future::Future,
    hint::black_box,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    task::{Context, Waker},
    time::Instant,
};
#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

macro_rules! reference {
    ($name:ident,$event:ty,$notify:expr) => {
        #[derive(Default)]
        struct $name(Arc<(AtomicBool, $event)>);
        impl $name {
            fn cancel(&self) -> bool {
                if self.0 .0.swap(true, Ordering::AcqRel) {
                    return false;
                }
                $notify(&self.0 .1);
                true
            }
            async fn cancelled(&self) {
                if self.0 .0.load(Ordering::Acquire) {
                    return;
                }
                let listener = self.0 .1.listen();
                if !self.0 .0.load(Ordering::Acquire) {
                    listener.await;
                }
            }
        }
    };
}
reference!(Separate, Event, |event: &Event| event.notify_all());
reference!(
    External,
    event_listener::Event,
    |event: &event_listener::Event| event.notify(usize::MAX)
);

macro_rules! sample {
    ($work:literal,$engine:literal,$round:expr,$count:expr,$body:block) => {{
        let region=Region::new(GLOBAL);
        let start=Instant::now();
        for _ in 0..$count $body
        let ns=start.elapsed().as_nanos();
        let stats=region.change();
        println!("{},{},{},{},{},{},{}", $work,$engine,$round,$count,ns,stats.allocations,stats.bytes_allocated);
        stats.allocations
    }}
}

macro_rules! bench {
    ($engine:literal,$token:ty,$round:expr) => {{
        let cx = &mut Context::from_waker(Waker::noop());
        let allocations = sample!("create", $engine, $round, 20000, {
            drop(black_box(<$token>::default()));
        });
        if $engine == "inline" {
            assert_eq!(allocations, 20000);
        }
        let token = <$token>::default();
        assert!(token.cancel());
        let late = sample!("late", $engine, $round, 50000, {
            let mut waiter = std::pin::pin!(black_box(&token).cancelled());
            assert!(waiter.as_mut().poll(cx).is_ready());
        });
        assert_eq!(late, 0);
        sample!("broadcast8", $engine, $round, 4000, {
            let token = <$token>::default();
            let mut waiters = [
                std::pin::pin!(token.cancelled()),
                std::pin::pin!(token.cancelled()),
                std::pin::pin!(token.cancelled()),
                std::pin::pin!(token.cancelled()),
                std::pin::pin!(token.cancelled()),
                std::pin::pin!(token.cancelled()),
                std::pin::pin!(token.cancelled()),
                std::pin::pin!(token.cancelled()),
            ];
            for waiter in &mut waiters {
                assert!(waiter.as_mut().poll(cx).is_pending());
            }
            assert!(token.cancel());
            for waiter in &mut waiters {
                assert!(waiter.as_mut().poll(cx).is_ready());
            }
        });
    }};
}
fn main() {
    println!("workload,backend,round,count,ns,allocations,bytes");
    for round in 0..=10 {
        if round % 2 == 0 {
            bench!("inline", CancellationToken, round);
            bench!("separate", Separate, round);
            bench!("event-listener", External, round);
        } else {
            bench!("event-listener", External, round);
            bench!("separate", Separate, round);
            bench!("inline", CancellationToken, round);
        }
    }
}
