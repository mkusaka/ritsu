//! Progress while no worker can poll. Timeouts bound failures; gates, not
//! elapsed-time comparisons, determine which operation has to come first.
#![cfg(not(miri))]
use ritsu_core_proto::{
    runtime::{Builder, Runtime},
    source::sleep,
};
use std::{
    future::{poll_fn, Future},
    pin::Pin,
    sync::{mpsc, Arc, Mutex},
    task::{Context, Poll, Wake, Waker},
    time::Duration,
};
const LIMIT: Duration = Duration::from_secs(10);
struct Signal(mpsc::Sender<()>, Option<Mutex<mpsc::Receiver<()>>>);
impl Wake for Signal {
    fn wake(self: Arc<Self>) {
        self.0.send(()).unwrap();
        if let Some(wait) = &self.1 {
            let _ = wait.lock().unwrap().recv_timeout(LIMIT);
        }
    }
}
fn block(runtime: &Runtime, workers: usize) -> Vec<mpsc::Sender<()>> {
    let (entered, wait) = mpsc::channel();
    let mut release = Vec::new();
    for _ in 0..workers {
        let (tx, rx) = mpsc::channel();
        release.push(tx);
        let entered = entered.clone();
        runtime
            .spawn(async move {
                entered.send(()).unwrap();
                assert!(rx
                    .recv_timeout(LIMIT * 2)
                    .is_err_and(|e| e == mpsc::RecvTimeoutError::Disconnected));
            })
            .detach();
    }
    for _ in 0..workers {
        wait.recv_timeout(LIMIT).unwrap();
    }
    release
}
fn register(runtime: &Runtime, mut future: Pin<&mut impl Future>, signal: Signal) {
    let waker = Waker::from(Arc::new(signal));
    runtime.block_on(poll_fn(|_| {
        assert!(future
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        Poll::Ready(())
    }));
}
#[test]
fn timers_keep_firing_with_no_worker_or_one_blocked_callback() {
    for workers in [1, 2, 8] {
        let runtime = Builder::new(workers).build().unwrap();
        let gates = block(&runtime, workers);
        let (release, wait) = mpsc::channel();
        let (entered, blocked) = mpsc::channel();
        let mut first = std::pin::pin!(sleep(Duration::from_millis(10)));
        register(
            &runtime,
            first.as_mut(),
            Signal(entered, Some(Mutex::new(wait))),
        );
        blocked.recv_timeout(LIMIT).unwrap();
        for _ in 0..3 {
            let (send, woken) = mpsc::channel();
            let mut later = std::pin::pin!(sleep(Duration::from_millis(10)));
            register(&runtime, later.as_mut(), Signal(send, None));
            woken.recv_timeout(LIMIT).unwrap();
        }
        drop((gates, release));
        runtime.shutdown(LIMIT).unwrap();
    }
}
#[cfg(unix)]
#[test]
fn every_shard_serves_sockets_while_all_workers_are_blocked() {
    use std::io::Write;
    for workers in [1, 2, 8] {
        let runtime = Builder::new(workers).build().unwrap();
        let gates = block(&runtime, workers);
        for _ in 0..workers * 2 {
            let (mut client, server) = std::os::unix::net::UnixStream::pair().unwrap();
            let mut server = ritsu_core_proto::unix::UnixStream::from_std(server).unwrap();
            let (send, woken) = mpsc::channel();
            let mut byte = [0];
            let mut read = std::pin::pin!(server.read(&mut byte));
            register(&runtime, read.as_mut(), Signal(send, None));
            client.write_all(b"x").unwrap();
            woken.recv_timeout(LIMIT).unwrap();
        }
        drop(gates);
        runtime.shutdown(LIMIT).unwrap();
    }
}
#[cfg(target_os = "linux")]
mod deadlines {
    use super::*;
    use ritsu_core_proto::runtime::Spawner;
    use std::{io::Write, time::Instant};

    struct Stamp(mpsc::Sender<Instant>);
    impl Wake for Stamp {
        fn wake(self: Arc<Self>) {
            self.0.send(Instant::now()).unwrap();
        }
    }

    fn arm(runtime: &Runtime, mut future: Pin<&mut impl Future>) -> mpsc::Receiver<Instant> {
        let (tx, rx) = mpsc::channel();
        let waker = Waker::from(Arc::new(Stamp(tx)));
        runtime.block_on(poll_fn(|_| {
            assert!(future
                .as_mut()
                .poll(&mut Context::from_waker(&waker))
                .is_pending());
            Poll::Ready(())
        }));
        rx
    }

    #[test]
    #[ignore = "timing screen: run in release on a dedicated Linux host"]
    fn lone_task_help() {
        let runtime = Builder::new(2).build().unwrap();
        let mut samples = Vec::new();
        for n in 0..500 {
            std::thread::sleep(Duration::from_micros(1000 + n * 37 % 1000));
            let elapsed = runtime
                .block_on(runtime.spawn(async {
                    let (tx, rx) = mpsc::channel();
                    let start = Instant::now();
                    Spawner::current()
                        .unwrap()
                        .spawn(async move {
                            tx.send(start.elapsed()).unwrap();
                        })
                        .detach();
                    rx.recv_timeout(LIMIT).unwrap()
                }))
                .unwrap();
            samples.push(elapsed);
        }
        runtime.shutdown(LIMIT).unwrap();
        samples.sort_unstable();
        println!(
            "help p50 {:?} p99 {:?} max {:?}",
            samples[249], samples[494], samples[499]
        );
        assert!(samples[494] <= Duration::from_millis(2));
    }

    fn blocked(name: &str, mut delay: impl FnMut(&Runtime) -> Duration) {
        for workers in [1, 2, 8] {
            let runtime = Builder::new(workers).build().unwrap();
            let gates = block(&runtime, workers);
            let mut samples: Vec<_> = (0..200).map(|_| delay(&runtime)).collect();
            drop(gates);
            runtime.shutdown(LIMIT).unwrap();
            samples.sort_unstable();
            println!(
                "{name} {workers} p99 {:?} max {:?}",
                samples[197], samples[199]
            );
            assert!(samples[199] <= Duration::from_millis(20));
        }
    }

    #[test]
    #[ignore = "timing screen: run in release on a dedicated Linux host"]
    fn socket_deadline() {
        blocked("socket", |runtime| {
            let (mut client, server) = std::os::unix::net::UnixStream::pair().unwrap();
            let mut server = ritsu_core_proto::unix::UnixStream::from_std(server).unwrap();
            let mut byte = [0];
            let mut read = std::pin::pin!(server.read(&mut byte));
            let rx = arm(runtime, read.as_mut());
            let start = Instant::now();
            client.write_all(b"x").unwrap();
            rx.recv_timeout(LIMIT).unwrap() - start
        });
    }

    #[test]
    #[ignore = "timing screen: run in release on a dedicated Linux host"]
    fn timer_deadline() {
        blocked("timer", |runtime| {
            let duration = Duration::from_millis(5);
            let start = Instant::now();
            let mut timer = std::pin::pin!(sleep(duration));
            let rx = arm(runtime, timer.as_mut());
            (rx.recv_timeout(LIMIT).unwrap() - start).saturating_sub(duration)
        });
    }
}

#[test]
fn shutdown_reports_a_blocked_callback() {
    let runtime = Builder::new(1).build().unwrap();
    let gates = block(&runtime, 1);
    let (release, wait) = mpsc::channel();
    let (entered, blocked) = mpsc::channel();
    let mut timer = std::pin::pin!(sleep(Duration::from_millis(10)));
    register(
        &runtime,
        timer.as_mut(),
        Signal(entered, Some(Mutex::new(wait))),
    );
    blocked.recv_timeout(LIMIT).unwrap();
    drop(gates);
    let stuck = runtime.shutdown(Duration::from_secs(1)).unwrap_err();
    drop(release);
    assert!(stuck.workers.iter().any(|&i| i == 2 || i == 3));
}
