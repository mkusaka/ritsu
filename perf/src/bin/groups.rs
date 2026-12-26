//! Compare matched signal patterns with the same caller and no executor
//! handoff. Readiness and wake counts are checked for each operation.
use ritsu::sync::{
    AutoResetEvent, Barrier, CountdownLatch, ManualResetEvent, VersionedEvent, WaitGroup,
};
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{
    alloc::System,
    future::Future,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    task::{Context, Poll, Wake, Waker},
    time::Instant,
};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;
const COUNT: usize = 16_384;

#[derive(Default)]
struct Calls(AtomicUsize);
impl Wake for Calls {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

macro_rules! measure {
    ($engine:literal,$case:literal,$round:expr,$calls:expr,$expected:expr,$body:block) => {{
        let wake_start=$calls.0.load(Ordering::Relaxed);
        let region=Region::new(GLOBAL);
        let start=Instant::now();
        for _ in 0..COUNT $body
        let elapsed=start.elapsed().as_nanos();
        let delta=region.change();
        let wakes=$calls.0.load(Ordering::Relaxed)-wake_start;
        assert_eq!(wakes,$expected*COUNT);
        println!("{},{},{},{},{},{},{},{}",$engine,$case,$round,COUNT,elapsed,delta.allocations,delta.bytes_allocated,wakes);
    }};
}

macro_rules! barrier {
    ($engine:literal,$barrier:expr,$cx:ident,$calls:ident,$round:expr) => {{
        let barrier = $barrier;
        measure!($engine, "barrier2", $round, $calls, 1, {
            let mut early = std::pin::pin!(barrier.wait());
            let mut late = std::pin::pin!(barrier.wait());
            assert!(early.as_mut().poll($cx).is_pending());
            let Poll::Ready(leader) = late.as_mut().poll($cx) else {
                panic!()
            };
            let Poll::Ready(peer) = early.as_mut().poll($cx) else {
                panic!()
            };
            assert!(leader.is_leader());
            assert!(!peer.is_leader());
        });
    }};
}

macro_rules! pair {
    ($future:expr,$pulse:block,$cx:ident) => {{
        let mut first=std::pin::pin!($future);
        let mut second=std::pin::pin!($future);
        assert!(first.as_mut().poll($cx).is_pending());
        assert!(second.as_mut().poll($cx).is_pending());
        $pulse
        assert!(first.as_mut().poll($cx).is_ready());
        assert!(second.as_mut().poll($cx).is_ready());
    }};
}

fn native(round: usize, cx: &mut Context<'_>, calls: &Calls) {
    barrier!("ritsu", Barrier::new(2), cx, calls, round);
    let manual = ManualResetEvent::default();
    measure!("ritsu", "pulse2", round, calls, 2, {
        pair!(
            manual.wait(),
            {
                assert!(manual.set());
                assert!(manual.reset());
            },
            cx
        );
    });
    let auto = AutoResetEvent::default();
    measure!("ritsu", "coalesce", round, calls, 0, {
        auto.set();
        auto.set();
        assert!(std::pin::pin!(auto.wait()).poll(cx).is_ready());
    });
    let versioned = VersionedEvent::new();
    let mut listener = versioned.subscribe();
    measure!("ritsu", "revision", round, calls, 1, {
        let mut next = std::pin::pin!(listener.changed());
        assert!(next.as_mut().poll(cx).is_pending());
        let _ = versioned.notify().unwrap();
        let last = versioned.notify().unwrap();
        assert_eq!(next.as_mut().poll(cx), Poll::Ready(Some(last)));
    });
    measure!("ritsu", "latch4", round, calls, 1, {
        let latch = CountdownLatch::new(4);
        let mut waiter = std::pin::pin!(latch.wait());
        assert!(waiter.as_mut().poll(cx).is_pending());
        for i in 0..4 {
            assert_eq!(latch.count_down(), i == 3);
        }
        assert!(waiter.as_mut().poll(cx).is_ready());
    });
    measure!("ritsu", "workers4", round, calls, 1, {
        let group = WaitGroup::new();
        let workers = std::array::from_fn::<_, 4, _>(|_| group.worker());
        let mut waiter = std::pin::pin!(group.wait());
        assert!(waiter.as_mut().poll(cx).is_pending());
        drop(workers);
        assert!(waiter.as_mut().poll(cx).is_ready());
    });
}

fn reference(round: usize, cx: &mut Context<'_>, calls: &Calls) {
    barrier!("async-lock", async_lock::Barrier::new(2), cx, calls, round);
    barrier!("tokio", tokio::sync::Barrier::new(2), cx, calls, round);
    let notify = tokio::sync::Notify::new();
    measure!("tokio", "pulse2", round, calls, 2, {
        pair!(
            notify.notified(),
            {
                notify.notify_waiters();
            },
            cx
        );
    });
    measure!("tokio", "coalesce", round, calls, 0, {
        notify.notify_one();
        notify.notify_one();
        assert!(std::pin::pin!(notify.notified()).poll(cx).is_ready());
    });
    let (tx, mut rx) = tokio::sync::watch::channel(0u64);
    let mut revision = 0u64;
    measure!("tokio", "revision", round, calls, 1, {
        {
            let mut next = std::pin::pin!(rx.changed());
            assert!(next.as_mut().poll(cx).is_pending());
            tx.send_replace(revision + 1);
            revision += 2;
            tx.send_replace(revision);
            assert!(matches!(next.as_mut().poll(cx), Poll::Ready(Ok(()))));
        }
        assert_eq!(*rx.borrow(), revision);
    });
}

fn main() {
    println!("engine,case,round,iterations,elapsed_ns,allocations,bytes,wakes");
    let calls = Arc::new(Calls::default());
    let waker = Waker::from(calls.clone());
    let cx = &mut Context::from_waker(&waker);
    for round in 0..=10 {
        if round % 2 == 0 {
            native(round, cx, &calls);
            reference(round, cx, &calls);
        } else {
            reference(round, cx, &calls);
            native(round, cx, &calls);
        }
    }
}
