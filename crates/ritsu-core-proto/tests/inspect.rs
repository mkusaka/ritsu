//! What a runtime says about itself, for the search of leaks and hangs.
#![cfg(all(unix, not(miri)))]
use ritsu_core_proto::{
    net::{TcpListener, TcpStream},
    runtime::{Builder, Inventory, Runtime},
    source::sleep,
};
use std::{
    future::pending,
    time::{Duration, Instant},
};

const LONG: Duration = Duration::from_secs(60);

fn until(runtime: &Runtime, wanted: Inventory) {
    let end = Instant::now() + LONG;
    while runtime.spawner().inventory() != wanted {
        assert!(Instant::now() < end, "{:?}", runtime.spawner().inventory());
        std::thread::yield_now();
    }
}

#[test]
fn everything_that_is_taken_is_counted_and_returns() {
    let runtime = Builder::new(2).limit(100).build().unwrap();
    until(&runtime, Inventory::default());
    let sleeps = runtime.spawn(sleep(LONG));
    let waits = runtime.spawn(pending::<()>());
    let listens = runtime.spawn(async {
        let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
        let _: std::io::Result<TcpStream> = listener.accept().await;
    });
    let all = Inventory {
        tasks: 3,
        places: 3,
        sources: 1,
        timers: 1,
    };
    until(&runtime, all);
    drop((sleeps, waits, listens));
    until(&runtime, Inventory::default());
    runtime.shutdown(LONG).unwrap();
}

#[test]
fn a_report_names_the_stuck_worker_and_what_waits() {
    use std::sync::mpsc;

    async fn waits_for_nothing() {
        pending().await
    }

    let runtime = Builder::new(2).build().unwrap();
    let (started, running) = mpsc::channel();
    let (release, gate) = mpsc::channel::<()>();
    let long = async move {
        started.send(()).unwrap();
        gate.recv_timeout(LONG).unwrap();
    };
    #[cfg(feature = "diagnostics")]
    let long = ritsu::diagnostics::instrument("long turn", long, |_, _| {});
    let stuck = runtime.spawn(long);
    running.recv_timeout(LONG).unwrap();
    let waits = runtime.spawn(waits_for_nothing());
    let timer = runtime.spawn(sleep(LONG));
    let report = runtime.spawner().report();
    println!("{report}");
    #[cfg(feature = "diagnostics")]
    assert!(report.contains("in \"long turn\""), "{report}");
    for words in ["waits_for_nothing", "sources: 0, timers: 1", "same turn"] {
        assert!(report.contains(words), "{words} is not in\n{report}");
    }
    release.send(()).unwrap();
    runtime.block_on(stuck).unwrap();
    drop((waits, timer));
    runtime.shutdown(LONG).unwrap();
}
