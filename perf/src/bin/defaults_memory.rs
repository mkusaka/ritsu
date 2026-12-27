//! Heap bytes of a runtime and of its tasks, for every backend and embedding
//! limit. `pending` counts live bytes per suspended task, `escaped` what one
//! leaked waker per task retains after its join, `after` what is left once the
//! wakers are gone. All are per task. `runtime` is the whole idle runtime.
#![forbid(unsafe_code)]
#[path = "../defaults_support.rs"]
mod support;
use stats_alloc::{Region, StatsAlloc, INSTRUMENTED_SYSTEM};
use std::{
    alloc::System,
    future::{poll_fn, Future},
    hint::black_box,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    task::{Poll, Waker},
    thread,
    time::{Duration, Instant},
};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;
const N: usize = 1000;

struct Gate {
    open: AtomicBool,
    wakers: Mutex<Vec<Waker>>,
}

fn live(region: &Region<System>) -> isize {
    let stats = region.change();
    stats.bytes_allocated as isize - stats.bytes_deallocated as isize
}

/// A worker may still be releasing the last task after its result.
fn settled(region: &Region<System>) -> isize {
    thread::sleep(Duration::from_millis(20));
    live(region)
}

fn job<const SIZE: usize>(gate: Arc<Gate>) -> impl Future<Output = ()> + Send {
    let payload = [1u8; SIZE];
    let mut stored = false;
    poll_fn(move |cx| {
        black_box(&payload);
        if !stored {
            stored = true;
            gate.wakers.lock().unwrap().push(cx.waker().clone());
        }
        if gate.open.load(Ordering::Acquire) {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    })
}

fn measure<const SIZE: usize, T>(
    name: &str,
    idle: isize,
    spawn: impl Fn(Arc<Gate>) -> T,
    join: impl Fn(T),
) {
    let gate = Arc::new(Gate {
        open: AtomicBool::new(false),
        wakers: Mutex::new(Vec::with_capacity(N)),
    });
    let mut tasks = Vec::with_capacity(N);
    let region = Region::new(GLOBAL);
    tasks.extend((0..N).map(|_| spawn(gate.clone())));
    let deadline = Instant::now() + Duration::from_secs(30);
    while gate.wakers.lock().unwrap().len() < N {
        assert!(Instant::now() < deadline, "tasks did not start");
        thread::sleep(Duration::from_millis(1));
    }
    let pending = live(&region);
    gate.open.store(true, Ordering::Release);
    // Clone in place of waking under the lock.
    for index in 0..N {
        let waker = gate.wakers.lock().unwrap()[index].clone();
        waker.wake();
    }
    tasks.drain(..).for_each(join);
    let escaped = settled(&region);
    let wakers = std::mem::take(&mut *gate.wakers.lock().unwrap());
    let own = (N * std::mem::size_of::<Waker>()) as isize;
    drop(wakers);
    // The vector itself was allocated before the region started.
    let after = live(&region) + own;
    let each = |bytes: isize| bytes as f64 / N as f64;
    println!(
        "{name},{SIZE},{idle},{:.1},{:.1},{:.1}",
        each(pending),
        each(escaped),
        each(after)
    );
}

fn sample<const SIZE: usize>(label: &str, limit: Option<usize>) {
    let name = support::layout_name(label, limit);
    let region = Region::new(GLOBAL);
    if label == "tokio" {
        let runtime = support::tokio_runtime(2);
        runtime.block_on(runtime.spawn(async {})).unwrap();
        let idle = settled(&region);
        measure::<SIZE, _>(
            &name,
            idle,
            |gate| runtime.spawn(job::<SIZE>(gate)),
            |task| runtime.block_on(task).unwrap(),
        );
    } else {
        let runtime = support::ritsu_runtime(label, 2, 1024, false, limit);
        // Workers allocate part of their state after build has returned.
        for worker in 0..2 {
            let task = runtime.spawner().spawn_on(worker, async {});
            runtime
                .block_on(task.map_err(|e| e.kind()).unwrap())
                .unwrap();
        }
        let idle = settled(&region);
        measure::<SIZE, _>(
            &name,
            idle,
            |gate| {
                runtime
                    .spawn(job::<SIZE>(gate))
                    .map_err(|e| e.kind())
                    .unwrap()
            },
            |task| runtime.block_on(task).unwrap(),
        );
        runtime.shutdown();
    }
}

fn main() {
    println!("variant,capture,runtime,pending,escaped,after");
    for (label, limit) in support::LAYOUTS {
        sample::<0>(label, limit);
        sample::<256>(label, limit);
        sample::<1024>(label, limit);
        sample::<4096>(label, limit);
    }
}
