#![cfg(all(feature = "runtime-debug", not(miri)))]

use ritsu::{
    channel::oneshot,
    sync::{Mutex, RwLock, Semaphore},
};
use ritsu_core_proto::{debug, runtime::Builder, time::sleep};
use std::{
    future::{poll_fn, Future},
    pin::pin,
    process::Command,
    sync::Arc,
    time::Duration,
};

#[test]
fn planted_and_clean() {
    for mode in ["planted", "clean"] {
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "fixture", "--nocapture"])
            .env("RITSU_LOCK_FIXTURE", mode)
            .env("RITSU_DEBUG_LOCKS", "1")
            .env("RITSU_DEBUG_EVERY", "1")
            .output()
            .unwrap();
        let report = String::from_utf8(output.stdout).unwrap();
        assert!(
            output.status.success(),
            "{report}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        print!("{mode}: {report}");
    }
}

#[test]
fn fixture() {
    let Ok(mode) = std::env::var("RITSU_LOCK_FIXTURE") else {
        return;
    };
    debug::start();
    let runtime = Builder::new(2).build().unwrap();
    let mutex = Arc::new(Mutex::new(()));
    let busy = Mutex::new(());
    let rw = Arc::new(RwLock::new(()));
    let semaphore = Semaphore::new(1);
    let left = Mutex::new(());
    let right = Mutex::new(());
    let (held, confirmed) = oneshot::channel();
    let (queued, registered) = oneshot::channel();
    let holder = if mode == "planted" {
        let (mutex, rw, semaphore) = (mutex.clone(), rw.clone(), semaphore.clone());
        Some(runtime.spawn(async move {
            let _mutex = mutex.lock_owned().await;
            let _rw = rw.write_owned().await;
            let _permit = semaphore.acquire().await;
            held.send(()).unwrap();
            debug::at(registered).await.unwrap();
            sleep(Duration::from_millis(60)).await;
        }))
    } else {
        None
    };
    let task = runtime.spawn(async move {
        for _ in 0..1200 {
            drop(busy.try_lock().unwrap());
        }
        if mode == "planted" {
            confirmed.await.unwrap();
            let mut a = pin!(mutex.lock());
            let mut b = pin!(rw.read());
            let mut c = pin!(semaphore.acquire());
            let mut queued = Some(queued);
            poll_fn(|cx| {
                assert!(a.as_mut().poll(cx).is_pending());
                assert!(b.as_mut().poll(cx).is_pending());
                assert!(c.as_mut().poll(cx).is_pending());
                queued.take().unwrap().send(()).unwrap();
                std::task::Poll::Ready(())
            })
            .await;
            // Continue waiting for each queued acquisition without recording a
            // spurious order involving their guards.
            drop(a.await);
            drop(b.await);
            drop(c.await);
            {
                let _a = left.try_lock().unwrap();
                let _b = right.try_lock().unwrap();
            }
            {
                let _b = right.try_lock().unwrap();
                let _a = left.try_lock().unwrap();
            }
        } else {
            drop(mutex.try_lock_owned().unwrap());
            drop(rw.clone().try_read_owned().unwrap());
            drop(rw.try_write().unwrap());
            drop(semaphore.try_acquire().unwrap());
        }
    });
    runtime.block_on(task).unwrap();
    if let Some(holder) = holder {
        runtime.block_on(holder).unwrap();
    }
    drop(runtime);
    let history = debug::history(debug::Filter::All);
    let report = history.report();
    let text = report.to_string();
    println!("{text}");
    let mut json = Vec::new();
    report.write_json(&mut json).unwrap();
    let json = String::from_utf8(json).unwrap();
    assert!(json.contains("\"per_1000_polls\":"), "{json}");
    assert!(
        json.contains("\"open_holds\":0,") && json.contains("\"omitted\":0,"),
        "{json}"
    );
    let rows: Vec<Vec<&str>> = text
        .lines()
        .filter(|row| {
            ["Mutex |", "RwLock |", "Semaphore |"]
                .iter()
                .any(|kind| row.starts_with(kind))
        })
        .map(|row| row.split(" | ").collect())
        .collect();
    assert!(rows.iter().any(|row| row[2] == "1200/0"));
    if std::env::var("RITSU_LOCK_FIXTURE").unwrap() == "planted" {
        assert_ne!(rows[0][2], "1200/0");
        for kind in ["Mutex", "RwLock", "Semaphore"] {
            let row = rows
                .iter()
                .find(|row| row[0] == kind && row[2] == "1/1")
                .unwrap();
            assert!(row[3].split('/').next().unwrap().parse::<u64>().unwrap() >= 40_000);
            assert!(row[5].starts_with('#') && row[5].contains("debug_locks.rs:"));
        }
        assert!(rows
            .iter()
            .any(|row| row[4].split('/').next().unwrap().parse::<u64>().unwrap() >= 40_000));
        assert!(rows
            .iter()
            .any(|row| row[6].starts_with("1 at debug_locks.rs:")));
        assert!(text.contains("lock order inversion:") && text.contains("(not a deadlock)"));
        assert!(
            text.contains("TimerStore")
                && text.contains("RunQueue")
                && text.contains("LookoutGate")
        );
    } else {
        assert!(rows.iter().all(|row| row[3] == "0/0" && row[6] == "0"));
        assert!(!text.contains("lock order inversion:"));
    }
}
