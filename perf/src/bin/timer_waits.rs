//! How late single waits end. Arguments are the number of rounds and
//! optionally the lengths in milliseconds.
//!
//! Every round visits all kinds of waits one after the other, so that no two
//! timers are pending in this process at once. macOS lets a timer fire late by
//! a leeway that depends on the latency tier of the process and the length of
//! the wait. Compare the default with `taskpolicy -l 3` or `taskpolicy -b`.
use ritsu::io::IoDriver;
use std::{
    sync::{Condvar, Mutex},
    thread,
    time::{Duration, Instant},
};

fn local(driver: IoDriver) -> impl Fn(Duration) {
    let executor = ritsu::LocalExecutor::with_io_driver(driver);
    move |wait| executor.run_until(ritsu::time::sleep(wait))
}

fn park(wait: Duration) {
    let end = Instant::now() + wait;
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        thread::park_timeout(left);
    }
}

fn condvar(wait: Duration) {
    let end = Instant::now() + wait;
    let (lock, changed) = (Mutex::new(()), Condvar::new());
    let mut held = lock.lock().unwrap();
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        held = changed.wait_timeout(held, left).unwrap().0;
    }
}

/// A kqueue timer with an absolute deadline and these additional flags.
#[cfg(target_os = "macos")]
fn kqueue_timer(flags: u32) -> impl Fn(Duration) {
    // SAFETY: no arguments. The descriptor stays open until the process ends.
    let queue = unsafe { libc::kqueue() };
    assert!(queue >= 0);
    move |wait| {
        // SAFETY: a zeroed kevent is valid, and all pointers refer to it for
        // the length of the call.
        unsafe {
            let mut event: libc::kevent = std::mem::zeroed();
            event.filter = libc::EVFILT_TIMER;
            event.flags = libc::EV_ADD | libc::EV_ONESHOT;
            event.fflags = libc::NOTE_NSECONDS | flags;
            event.data = wait.as_nanos() as isize;
            let (change, mut out) = (event, event);
            let count = libc::kevent(queue, &change, 1, &mut out, 1, std::ptr::null());
            assert_eq!(count, 1);
        }
    }
}

type Wait = Box<dyn Fn(Duration)>;

fn kinds() -> Vec<(&'static str, Wait)> {
    let tokio = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))]
    let mut kinds: Vec<(&str, Wait)> = vec![
        ("ritsu worker driver", Box::new(local(IoDriver::Worker))),
        (
            "ritsu timer thread",
            Box::new(local(IoDriver::ReactorThread)),
        ),
        ("thread::park_timeout", Box::new(park)),
        ("Condvar::wait_timeout", Box::new(condvar)),
        ("thread::sleep", Box::new(thread::sleep)),
        (
            "tokio",
            Box::new(move |wait| tokio.block_on(async { tokio::time::sleep(wait).await })),
        ),
    ];
    #[cfg(target_os = "macos")]
    kinds.extend([
        ("kqueue timer", Box::new(kqueue_timer(0)) as Wait),
        (
            "kqueue timer, critical",
            Box::new(kqueue_timer(libc::NOTE_CRITICAL)),
        ),
    ]);
    kinds
}

fn main() {
    let mut args = std::env::args().skip(1).map(|a| a.parse().unwrap());
    let rounds: usize = args.next().unwrap_or(10) as usize;
    let mut lengths: Vec<u64> = args.collect();
    if lengths.is_empty() {
        lengths = vec![10, 100, 500, 1000];
    }
    let kinds = kinds();
    let mut late = vec![Vec::new(); kinds.len() * lengths.len()];
    for round in 0..rounds {
        for (l, &length) in lengths.iter().enumerate() {
            for k in 0..kinds.len() {
                let k = (k + round) % kinds.len();
                let wait = Duration::from_millis(length);
                let start = Instant::now();
                kinds[k].1(wait);
                let over = start.elapsed().checked_sub(wait).expect("ended early");
                late[l * kinds.len() + k].push(over);
            }
        }
    }
    println!("| Wait | Length ms | Late ms, minimum | Median | p90 | Maximum |");
    println!("| --- | ---: | ---: | ---: | ---: | ---: |");
    for (i, late) in late.iter_mut().enumerate() {
        late.sort();
        let at = |percent: usize| late[(late.len() - 1) * percent / 100].as_secs_f64() * 1e3;
        println!(
            "| {} | {} | {:.2} | {:.2} | {:.2} | {:.2} |",
            kinds[i % kinds.len()].0,
            lengths[i / kinds.len()],
            at(0),
            at(50),
            at(90),
            at(100)
        );
    }
}
