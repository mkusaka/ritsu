//! Allocations and bytes of one task. These numbers do not depend on the load.
use ritsu_core_proto::{
    runtime::Builder,
    scope::{Limits, Scope},
    task::{self, Runnable, Schedule},
};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
    future::Future,
    pin::Pin,
    task::{Context, Poll, Waker},
    time::Duration,
};

struct Counting;
thread_local! {
    static COUNT: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
    static LIVE: Cell<isize> = const { Cell::new(0) };
}
// SAFETY: every call goes to the system allocator unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = COUNT.try_with(|count| {
            let (calls, bytes) = count.get();
            count.set((calls + 1, bytes + layout.size()));
        });
        let _ = LIVE.try_with(|live| live.set(live.get() + layout.size() as isize));
        // SAFETY: promised by the caller.
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        let _ = LIVE.try_with(|live| live.set(live.get() - layout.size() as isize));
        // SAFETY: promised by the caller.
        unsafe { System.dealloc(at, layout) }
    }
}
#[global_allocator]
static ALLOCATOR: Counting = Counting;

// Compare warmed owner allocations, not thread setup or the peer. Every read
// must first return Pending, so a ready byte cannot bypass the wait.
#[test]
#[cfg(all(unix, not(miri)))]
fn local_wait_costs() {
    use std::{
        future::poll_fn,
        io::{Read, Write},
        os::unix::net::UnixStream,
    };
    fn count(mut f: impl FnMut()) -> usize {
        for _ in 0..4 {
            f();
        }
        let before = COUNT.get().0;
        for _ in 0..32 {
            f();
        }
        COUNT.get().0 - before
    }
    macro_rules! costs {
        ($executor:path, $sleep:path, $socket:path) => {{
            let ex = <$executor>::new();
            let spawn = count(|| ex.run_until(ex.spawn_local(async { 1 })).map(drop).unwrap());
            let timer = count(|| {
                ex.run_until($sleep(Duration::from_millis(1)));
            });
            let (reader, mut writer) = UnixStream::pair().unwrap();
            reader.set_nonblocking(true).unwrap();
            let reader = <$socket>::new(reader).unwrap();
            let socket = count(|| {
                let mut read = std::pin::pin!(reader.read_with(|mut fd| fd.read(&mut [0])));
                let mut sent = false;
                let n = ex
                    .run_until(poll_fn(|cx| {
                        let result = read.as_mut().poll(cx);
                        if !sent {
                            assert!(result.is_pending());
                            writer.write_all(&[1]).unwrap();
                            sent = true;
                        }
                        result
                    }))
                    .unwrap();
                assert_eq!(n, 1);
            });
            [spawn, timer, socket]
        }};
    }
    let present = costs!(
        ritsu::LocalExecutor,
        ritsu::time::sleep,
        ritsu::io::Async<UnixStream>
    );
    let new = costs!(
        ritsu_core_proto::LocalExecutor,
        ritsu_core_proto::source::sleep,
        ritsu_core_proto::io::Async<UnixStream>
    );
    println!("owner allocations / 32 [spawn, timer, socket]: present {present:?}, new {new:?}");
    for (old, new) in present.into_iter().zip(new) {
        assert!(new <= old);
    }
}

/// As large as the header of the scheduler: a pointer and two small fields.
struct Header(#[allow(dead_code)] [usize; 2]);
impl Schedule for Header {
    fn schedule(task: Runnable<Self>) {
        TURN.set(Some(task));
    }
}

#[test]
fn spawn_and_join_costs() {
    let before = COUNT.get();
    let (task, mut handle) = task::new(async { 7usize }, Header([0; 2]));
    let mut context = Context::from_waker(Waker::noop());
    assert!(Pin::new(&mut handle).poll(&mut context).is_pending());
    assert!(task.run().is_none());
    let Poll::Ready(Ok(7)) = Pin::new(&mut handle).poll(&mut context) else {
        panic!("not finished")
    };
    drop(handle);
    let (calls, bytes) = (COUNT.get().0 - before.0, COUNT.get().1 - before.1);
    println!("{calls} allocations, {bytes} bytes");
    assert_eq!(calls, 1);
    assert!(bytes <= 128, "{bytes} bytes");
}

/// A future that keeps `N` bytes across its await, hands its waker out and returns `R` bytes.
async fn holds<const N: usize, const R: usize>(
    waker: std::sync::Arc<std::sync::Mutex<Option<Waker>>>,
) -> [u8; R] {
    let bytes = std::hint::black_box([1u8; N]);
    std::future::poll_fn(|context| {
        let mut slot = waker.lock().unwrap();
        match slot.is_some() {
            true => Poll::Ready(()),
            false => {
                *slot = Some(context.waker().clone());
                Poll::Pending
            }
        }
    })
    .await;
    std::hint::black_box(&bytes);
    [2; R]
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum End {
    Detached,
    Joined,
    Aborted,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Keeper {
    Waker,
    AbortHandle,
    /// The handle itself, after it has the output.
    Handle,
}

// Bytes that one of them keeps after the end of its task.
fn retained<const N: usize, const R: usize>(end: End, keeper: Keeper) -> isize {
    let slot = std::sync::Arc::new(std::sync::Mutex::new(None));
    drop(slot.lock());
    let before = LIVE.get();
    let future = holds::<N, R>(slot.clone());
    let (task, mut handle) = task::new(future, Header([0; 2]));
    let abort = handle.abort_handle();
    // The first turn waits, and the second one ends the task.
    assert!(task.run().is_none());
    if end == End::Aborted {
        handle.abort();
    } else {
        slot.lock().unwrap().as_ref().unwrap().wake_by_ref();
    }
    let handle = if end == End::Detached {
        handle.detach();
        TURN.take().unwrap().run();
        None
    } else {
        TURN.take().unwrap().run();
        let mut context = Context::from_waker(Waker::noop());
        let result = Pin::new(&mut handle).poll(&mut context);
        assert_eq!(
            matches!(result, Poll::Ready(Ok(bytes)) if bytes == [2; R]),
            end == End::Joined
        );
        Some(handle)
    };
    let handle = handle.filter(|_| keeper == Keeper::Handle);
    let abort = (keeper == Keeper::AbortHandle).then_some(abort);
    if keeper != Keeper::Waker {
        drop(slot.lock().unwrap().take());
    }
    let kept = LIVE.get() - before;
    drop(slot.lock().unwrap().take());
    drop((abort, handle));
    assert_eq!(LIVE.get(), before, "the last one frees the task");
    kept
}

thread_local! {
    static TURN: Cell<Option<Runnable<Header>>> = const { Cell::new(None) };
}

// The sizes of the future and of its output do not depend on each other.
#[test]
fn whoever_outlives_a_task_keeps_little() {
    fn row<const N: usize>(end: End, keeper: Keeper) -> [isize; 5] {
        [
            retained::<N, 16>(end, keeper),
            retained::<N, 1024>(end, keeper),
            retained::<N, 1900>(end, keeper),
            retained::<N, 16_384>(end, keeper),
            retained::<N, 65_536>(end, keeper),
        ]
    }
    let mut failed = false;
    for end in [End::Detached, End::Joined, End::Aborted] {
        for keeper in [Keeper::Waker, Keeper::AbortHandle, Keeper::Handle] {
            let rows = [
                row::<16>(end, keeper),
                row::<1024>(end, keeper),
                row::<1900>(end, keeper),
                row::<16_384>(end, keeper),
                row::<65_536>(end, keeper),
            ];
            println!("{end:?}, kept by {keeper:?}: {rows:?}");
            // The limit in the documentation of `AbortHandle`.
            failed |= rows.iter().flatten().any(|&kept| kept > 2_150);
            // A handle that has its output keeps nothing.
            let least = isize::from(keeper != Keeper::Handle);
            assert!(rows.iter().flatten().all(|&kept| kept >= least));
        }
    }
    assert!(!failed);
}

/// A handle that nobody asks keeps the output, but not the future.
#[test]
fn a_handle_that_waits_keeps_the_output_only() {
    let slot = std::sync::Arc::new(std::sync::Mutex::new(None));
    drop(slot.lock());
    let before = LIVE.get();
    let (task, handle) = task::new(holds::<65_536, 16>(slot.clone()), Header([0; 2]));
    assert!(task.run().is_none());
    slot.lock().unwrap().as_ref().unwrap().wake_by_ref();
    assert!(TURN.take().unwrap().run().is_none());
    drop(slot.lock().unwrap().take());
    assert!(handle.is_finished());
    let kept = LIVE.get() - before;
    drop(handle);
    assert!(kept > 0 && kept <= 2_150, "{kept}");
    assert_eq!(LIVE.get(), before);
}

// Count on the submitter, not the worker. Same future and 16 KiB reservation in both arms.
#[test]
fn connection_request_allocations() {
    fn count<T>(f: impl FnOnce() -> T) -> (T, (usize, usize)) {
        let before = COUNT.get();
        let value = f();
        (value, (COUNT.get().0 - before.0, COUNT.get().1 - before.1))
    }

    let tasks = Limits {
        tasks: Some(128),
        ..Limits::default()
    };
    let all = Limits {
        bytes: Some(16 << 20),
        jobs: Some(1),
        time: Some(Duration::from_secs(900)),
        ..tasks
    };
    for limits in [tasks, all] {
        let runtime = Builder::new(1).build().unwrap();
        let open = || Scope::new(runtime.spawner(), limits);
        drop(open());
        let (scope, setup) = count(open);
        let submit = |hold: bool| {
            let bytes = scope.try_charge(16 << 10)?;
            scope
                .try_spawn(async move {
                    if hold {
                        std::future::pending::<()>().await;
                    }
                    drop(bytes);
                })
                .ok()
        };
        let join = |task: task::Handle<()>| ritsu_core_proto::runtime::block_on(task).unwrap();
        let (first, cold) = count(|| submit(false));
        join(first.unwrap());
        let mut total = (0, 0);
        for _ in 0..128 {
            let (task, (calls, bytes)) = count(|| submit(false));
            join(task.unwrap());
            total.0 += calls;
            total.1 += bytes;
        }
        let mut pending = Vec::with_capacity(128);
        let (_, burst) = count(|| {
            for _ in 0..128 {
                pending.push(submit(true).unwrap());
            }
        });
        let (refused, cost) = count(|| submit(false));
        assert!(refused.is_none());
        assert_eq!(cost, (0, 0));
        assert_eq!(scope.used().bytes, limits.bytes.map(|_| 128 * (16 << 10)));
        println!("{limits:?}: (calls, bytes) setup {setup:?}, first {cold:?}, 128 serial {total:?}, 128 held {burst:?}, full {cost:?}");
        for task in pending {
            task.abort();
            assert_eq!(
                ritsu_core_proto::runtime::block_on(task),
                Err(task::JoinError::Cancelled)
            );
        }
        assert_eq!(scope.used().bytes, limits.bytes.map(|_| 0));
    }
}

// One timer for each, and it goes with the scope. The clock could not show that, because a
// worker that sleeps already keeps the time at which it wants to wake up.
#[test]
fn a_scope_that_is_gone_takes_its_timer_along() {
    let runtime = Builder::new(1).build().unwrap();
    let limits = Limits {
        time: Some(Duration::from_secs(3_600)),
        ..Limits::default()
    };
    let kept = |count: usize| {
        let before = LIVE.get();
        for _ in 0..count {
            drop(Scope::new(runtime.spawner(), limits));
        }
        LIVE.get() - before
    };
    // The first one can leave an empty store behind.
    kept(1);
    assert_eq!(kept(1_000), 0);
    let before = COUNT.get().0;
    drop(Scope::new(runtime.spawner(), Limits::default()));
    let free = COUNT.get().0 - before;
    let before = COUNT.get().0;
    drop(Scope::new(runtime.spawner(), limits));
    println!(
        "allocations of a scope: {free}, with a time limit {}",
        COUNT.get().0 - before
    );
}
