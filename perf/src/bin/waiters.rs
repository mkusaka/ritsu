//! Immediate waiter operations. No background executor, thread startup
//! or external I/O in the timed region. A sampled batch includes the
//! observer callbacks and terminal readiness assertions.
use ritsu::{
    internal::{AtomicWaker, Parker, WaitQueue},
    primitives::{Event, Notify},
};
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{
    alloc::System,
    future::Future,
    hint::black_box,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    task::{Context, Wake, Waker},
    time::Instant,
};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

const OPS: usize = 50_000;
#[derive(Default)]
struct Observer(AtomicUsize);
impl Wake for Observer {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

macro_rules! measure {
    ($name:literal,$round:expr,$engine:literal,$count:expr,$operation:block) => {{
        let region = Region::new(GLOBAL);
        let start = Instant::now();
        for _ in 0..$count $operation
        let ns = start.elapsed().as_nanos();
        let stats = region.change();
        println!("{},{},{},{},{},{},{}", $name, $round, $engine, $count, ns, stats.allocations, stats.bytes_allocated);
    }};
}

macro_rules! await_signal {
    ($listen:expr,$notify:expr,$cx:expr) => {{
        let mut future = std::pin::pin!($listen);
        assert!(future.as_mut().poll($cx).is_pending());
        $notify;
        assert!(future.as_mut().poll($cx).is_ready());
    }};
}

fn native(round: usize) {
    let calls = Arc::new(Observer::default());
    let w = Waker::from(calls.clone());
    let cx = &mut Context::from_waker(&w);
    let single = AtomicWaker::new();
    measure!("register_wake", round, "ritsu", OPS, {
        single.register(black_box(&w));
        single.wake();
    });
    let queue = WaitQueue::new();
    measure!("queue_one", round, "ritsu", OPS, {
        await_signal!(queue.register(), assert!(queue.wake_one()), cx);
    });
    let event = Event::new();
    measure!("broadcast8", round, "ritsu", OPS / 8, {
        let mut batch = std::array::from_fn::<_, 8, _>(|_| event.listen());
        for f in &mut batch {
            assert!(std::pin::Pin::new(f).poll(cx).is_pending());
        }
        assert_eq!(event.notify_all(), 8);
        for f in &mut batch {
            assert!(std::pin::Pin::new(f).poll(cx).is_ready());
        }
    });
    let notify = Notify::new();
    measure!("notify_registered", round, "ritsu", OPS, {
        await_signal!(notify.notified(), notify.notify_one(), cx);
    });
    assert_eq!(calls.0.load(Ordering::Relaxed), OPS * 4);
    let mut parker = Parker::new();
    let wake = parker.unparker();
    measure!("prepark", round, "ritsu", OPS, {
        wake.unpark();
        parker.park();
    });
}

fn reference(round: usize) {
    let calls = Arc::new(Observer::default());
    let w = Waker::from(calls.clone());
    let cx = &mut Context::from_waker(&w);
    let single = atomic_waker::AtomicWaker::new();
    measure!("register_wake", round, "atomic-waker", OPS, {
        single.register(black_box(&w));
        single.wake();
    });
    let event = event_listener::Event::new();
    measure!("queue_one", round, "event-listener", OPS, {
        await_signal!(event.listen(), assert_eq!(event.notify(1), 1), cx);
    });
    measure!("broadcast8", round, "event-listener", OPS / 8, {
        let mut batch = std::array::from_fn::<_, 8, _>(|_| event.listen());
        for f in &mut batch {
            assert!(std::pin::Pin::new(f).poll(cx).is_pending());
        }
        assert_eq!(event.notify(usize::MAX), 8);
        for f in &mut batch {
            assert!(std::pin::Pin::new(f).poll(cx).is_ready());
        }
    });
    measure!("notify_registered", round, "event-listener", OPS, {
        await_signal!(event.listen(), assert_eq!(event.notify(1), 1), cx);
    });
    assert_eq!(calls.0.load(Ordering::Relaxed), OPS * 4);
    let parker = parking::Parker::new();
    let wake = parker.unparker();
    measure!("prepark", round, "parking", OPS, {
        wake.unpark();
        parker.park();
    });
}

fn main() {
    println!("operation,round,engine,batches,ns,allocations,bytes");
    for round in 0..=12 {
        if round % 2 == 0 {
            native(round);
            reference(round);
        } else {
            reference(round);
            native(round);
        }
    }
}
