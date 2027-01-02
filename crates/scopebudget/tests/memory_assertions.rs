use scopebudget::{
    assert_future_size, assert_heap,
    heap::{Allocator, Heap, Limits},
    Level::*,
    Scope,
    Verdict::*,
};
use std::{
    future::{poll_fn, Future},
    hint::black_box,
    pin::pin,
    task::{Context, Poll, Waker},
    thread,
};

#[global_allocator]
static ALLOCATOR: Allocator = Allocator;

#[inline(never)]
fn hidden() -> Option<Box<[u8; 32]>> {
    Some(black_box(Box::new([0; 32])))
}

#[inline(never)]
fn dispatch(f: &dyn Fn() -> Option<Box<[u8; 32]>>) {
    drop(black_box(f)());
}

#[test]
fn dynamic_call_and_diagnostic() {
    assert_heap!(
        Scope::new("clean dynamic dispatch", Deny),
        Limits::NO_ALLOC,
        { dispatch(&|| None) }
    );
    let miss = std::panic::catch_unwind(|| {
        assert_heap!(
            Scope::new("hidden dynamic dispatch", Deny),
            Limits::NO_ALLOC,
            { dispatch(&hidden) }
        );
    })
    .unwrap_err();
    let text = miss.downcast_ref::<String>().unwrap();
    assert!(text.contains("hidden dynamic dispatch: Over") && text.contains("observed 1, limit 0"));
    assert!(text.contains("allocation: 32 bytes, realloc=false"));
    if !cfg!(miri) {
        assert!(text.contains("memory_assertions::hidden"), "{text}");
    }
    assert_heap!(
        Scope::new("scope restored after panic", Deny),
        Limits::NO_ALLOC,
        { black_box(()) }
    );
}

#[test]
fn growth_is_one_call_at_the_new_size() {
    let mut v = vec![0u8; 8];
    let scope = Heap::checked(Limits {
        calls: 1,
        bytes: 63,
        peak: 63,
        ..Limits::NONE
    });
    scope.enter(|| v.reserve_exact(56));
    let c = scope.counts();
    assert_eq!(
        (c.allocations, c.reallocations, c.bytes, c.peak, c.live),
        (0, 1, 64, 64, 64)
    );
    assert_eq!(scope.check(Scope::new("Vec growth", Warn)), Over);
    assert_heap!(
        Scope::new("Vec push with spare capacity", Deny),
        Limits::NO_ALLOC,
        { v.push(1) }
    );
    drop(v);
    assert_eq!(scope.counts().live, 0);
}

#[test]
fn forgotten_allocation_counts_as_retained() {
    let limit = Limits {
        live: 0,
        peak: 128,
        ..Limits::NONE
    };
    let (_, clean) = assert_heap!(Scope::new("freed", Deny), limit, {
        drop(black_box(vec![0u8; 128]))
    });
    assert_eq!(clean, Pass);
    let ((ptr, len, cap), leaked) = assert_heap!(Scope::new("forgotten", Warn), limit, {
        let mut bytes = black_box(vec![0u8; 128]);
        let parts = (bytes.as_mut_ptr(), bytes.len(), bytes.capacity());
        std::mem::forget(bytes);
        parts
    });
    assert_eq!(leaked, Over);
    // SAFETY: these are the original parts of the forgotten Vec; nobody else owns its buffer.
    drop(unsafe { Vec::from_raw_parts(ptr, len, cap) });
}

#[test]
fn moving_poll_and_unmarked_foreign_free() {
    let scope = Heap::checked(Limits {
        calls: 1,
        ..Limits::NONE
    });
    let mut first = None;
    let mut future = pin!(scope.poll(poll_fn(|_| {
        if first.is_none() {
            first = hidden();
            Poll::Pending
        } else {
            Poll::Ready((first.take().unwrap(), black_box(Box::new([0u8; 64]))))
        }
    })));
    let mut poll = || {
        future
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
    };
    let first_poll = thread::scope(|threads| threads.spawn(&mut poll).join().unwrap());
    assert!(first_poll.is_pending());
    assert_eq!(scope.counts().live, 32);
    let second_poll = thread::scope(|threads| threads.spawn(&mut poll).join().unwrap());
    let Poll::Ready(both) = second_poll else {
        panic!("second poll did not finish")
    };
    assert_eq!(scope.counts().live, 96);
    drop(both);
    assert_eq!(scope.counts().live, 0);
    assert_eq!(
        scope.check(Scope::new("same future on two owners", Allow)),
        Over
    );
    assert_eq!(scope.counts().peak, 96);
}

#[test]
fn unrelated_threads_and_nested_windows_do_not_pollute_counts() {
    let missing = Heap::checked(Limits::NO_ALLOC);
    assert_eq!(missing.check(Scope::new("never called", Allow)), NotFound);
    let noise = std::sync::Barrier::new(2);
    thread::scope(|threads| {
        let go = || noise.wait();
        let scope = Heap::checked(Limits::NO_ALLOC);
        threads.spawn(move || {
            go(); // Warm the barrier's lazy mutex before either window.
            go();
            let other = Heap::trace(1);
            other.enter(|| drop(hidden()));
            assert_eq!(other.counts().calls(), 1);
            assert!(!other.sites().1);
            go();
        });
        go();
        scope.enter(|| {
            go();
            go();
        });
        assert_eq!(scope.check(Scope::new("other test thread", Deny)), Pass);
    });
    let outer = Heap::checked(Limits::NO_ALLOC);
    outer.enter(|| {
        let inner = Heap::checked(Limits::NONE);
        inner.enter(|| drop(hidden()));
        assert_eq!(inner.counts().calls(), 1);
    });
    assert_eq!(
        outer.check(Scope::new("nested attribution is innermost only", Deny)),
        Pass
    );
}

#[test]
#[ignore = "diagnostic timing on hosted runners"]
fn meter_overhead() {
    use std::time::Instant;
    const N: usize = 512;
    let work = || (0..N).for_each(|i| drop(black_box(Box::new(i))));
    let mut samples = [[0; 3]; 7];
    for (round, timing) in samples.iter_mut().enumerate() {
        for arm in (round..round + 3).map(|i| i % 3) {
            let scope = match arm {
                1 => Some(Heap::checked(Limits::NONE)),
                2 => Some(Heap::trace(N)),
                _ => None,
            };
            let start = Instant::now();
            if let Some(scope) = &scope {
                scope.enter(work);
            } else {
                work();
            }
            timing[arm] = start.elapsed().as_nanos() / N as u128;
            if let Some(scope) = scope {
                assert_eq!(scope.counts().calls(), N);
            }
        }
    }
    for (arm, name) in ["inactive", "count", "trace"].into_iter().enumerate() {
        let mut ns = samples.map(|round| round[arm]);
        ns.sort_unstable();
        println!("meter,{name},ns/call,{},{},{}", ns[3], ns[0], ns[6]);
    }
}

#[test]
fn future_layout_is_not_stack_or_heap_usage() {
    let big = black_box([0u8; 4096]);
    let (_, verdict) = assert_future_size!(
        Scope::new("large captured future", Allow),
        1024,
        async move { black_box(big) }
    );
    assert_eq!(verdict, Over);
    let (_, verdict) = assert_future_size!(
        Scope::new("ready future", Deny),
        16,
        std::future::ready(1u8)
    );
    assert_eq!(verdict, Pass);
}
