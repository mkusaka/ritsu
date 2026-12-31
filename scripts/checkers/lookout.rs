//! Compile beside the adaptive experiment's arming.rs, not the fixed clock.
#[allow(dead_code)]
mod arming;
use arming::{waiting_work, Cadence, Work, SLOW_MS};
use loom::{
    sync::{
        atomic::{AtomicU32, Ordering::Relaxed},
        Arc,
    },
    thread,
};

#[test]
fn two_retries_do_not_keep_the_lookout_fast() {
    let hits = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = hits.clone();
    loom::model(move || {
        let turn = Arc::new(AtomicU32::new(0));
        let worker = turn.clone();
        let busy = thread::spawn(move || {
            worker.store(1, Relaxed);
            worker.store(2, Relaxed);
        });
        // One other worker sleeps. There is movable work at both samples.
        let mut cadence = Cadence::slow();
        let mut before = 0;
        let mut retries = 0;
        for _ in 0..2 {
            let now = turn.load(Relaxed);
            let work = waiting_work(before, now, true);
            let retry = work == Work::Retry;
            retries += usize::from(retry);
            #[cfg(parent)]
            cadence.sampled(work == Work::Help, retry);
            #[cfg(not(parent))]
            cadence.sampled(work == Work::Help, retry, 8);
            before = now;
        }
        busy.join().unwrap();
        if retries == 2 {
            seen.fetch_add(1, Relaxed);
            assert_eq!(cadence.millis(false), SLOW_MS, "retry renewed fast mode");
        }
    });
    assert!(hits.load(Relaxed) > 0, "never saw two retries");
    println!("two-retry executions: {}", hits.load(Relaxed));
}
