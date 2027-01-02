#![cfg(all(feature = "runtime-debug", not(miri)))]

use ritsu_core_proto::{debug, runtime::Builder, time::sleep};
use std::{
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

#[test]
fn shows_join_and_timer_then_retires_both() {
    debug::start();
    let runtime = Builder::new(1).build().unwrap();
    let (advance, armed) = mpsc::channel();
    let (wake, stop) = ritsu::channel::oneshot::channel::<()>();
    let spawner = runtime.spawner();
    let parent = runtime.spawn(async move {
        let child = spawner.spawn(async move {
            advance.send(()).unwrap();
            ritsu::future::race(sleep(Duration::from_secs(60)), async {
                stop.await.unwrap()
            })
            .await;
        });
        child.await.unwrap();
    });
    armed.recv_timeout(Duration::from_secs(5)).unwrap();
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        let dump = debug::dump().to_string();
        if dump.contains("wait=timer(remaining_us=") {
            assert!(dump.contains("wait=join(task=2)"), "{dump}");
            assert!(dump.contains("runtime_debug.rs:"), "{dump}");
            break;
        }
        assert!(Instant::now() < end, "{dump}");
        thread::yield_now();
    }
    wake.send(()).unwrap();
    runtime.block_on(parent).unwrap();
    assert!(debug::dump().to_string().starts_with("Ritsu: 0 live tasks"));
    let mut trace = Vec::new();
    debug::write_trace(&mut trace).unwrap();
    let trace = String::from_utf8(trace).unwrap();
    assert!(trace.contains("\"detail\":\"channel\""), "{trace}");
    assert!(trace.contains("\"detail\":\"join\""), "{trace}");
}
