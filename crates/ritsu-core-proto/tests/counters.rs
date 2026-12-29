//! What a runtime does, and what it does not do while nothing happens, by the counters of the
//! whole process.
//!
//! So every test here goes through [`alone`], and no test that starts a runtime may be added
//! without it. It works however many threads the caller gives to the tests.
#![cfg(all(feature = "counters", not(miri)))]
use ritsu_core_proto::{
    net::TcpListener,
    runtime::{counts, Builder, Spawner},
    source::sleep,
    unix::UnixStream,
};
use std::{
    future::{poll_fn, Future},
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    os::unix::net,
    pin::pin,
    sync::{mpsc, Mutex},
    task::Poll,
    thread,
    time::{Duration, Instant},
};

/// Run one test at a time. Its runtimes have ended when it returns, because dropping one waits for
/// its workers. Ends the process instead of waiting forever.
fn alone(test: impl FnOnce()) {
    static LOCK: Mutex<()> = Mutex::new(());
    let _alone = LOCK.lock().unwrap_or_else(|failed| failed.into_inner());
    let (ended, wait) = mpsc::channel::<()>();
    thread::spawn(move || {
        if wait.recv_timeout(Duration::from_secs(60)) == Err(mpsc::RecvTimeoutError::Timeout) {
            eprintln!("no progress");
            std::process::abort();
        }
    });
    test();
    drop(ended);
}

fn count(wanted: &str) -> u64 {
    let counts = counts();
    counts.iter().find(|(name, _)| *name == wanted).unwrap().1
}

/// Waits for a connection and keeps it.
async fn listen(address: mpsc::Sender<SocketAddr>) {
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    address.send(listener.local_addr().unwrap()).unwrap();
    let mut stream = listener.accept().await.unwrap();
    let _ = stream.read(&mut [0]).await;
}

#[test]
fn an_idle_runtime_with_a_socket_rests() {
    alone(|| {
        let runtime = Builder::new(2).build().unwrap();
        let (send, address) = mpsc::channel();
        runtime.spawn(listen(send)).detach();
        let _client = TcpStream::connect(address.recv().unwrap()).unwrap();
        let looks = || count("looks");
        thread::sleep(Duration::from_millis(300));
        let before = looks();
        thread::sleep(Duration::from_millis(300));
        assert_eq!(looks(), before, "nobody looks while all sleep");
    });
}

#[test]
fn the_first_poll_after_rest_can_block_with_a_lone_child() {
    alone(|| {
        let rests = count("lookout_rests");
        let runtime = Builder::new(2).build().unwrap();
        let limit = Duration::from_secs(5);
        let start = Instant::now();
        while count("lookout_rests") == rests {
            assert!(start.elapsed() < limit, "lookout never rested");
            thread::yield_now();
        }
        let rearms = count("lookout_rearms");
        let parent = runtime.spawn(async move {
            assert!(count("lookout_rearms") > rearms, "poll before re-arm");
            let (done, child) = mpsc::channel();
            Spawner::current()
                .unwrap()
                .spawn(async move {
                    let _ = done.send(());
                })
                .detach();
            child.recv_timeout(limit)
        });
        runtime
            .block_on(parent)
            .unwrap()
            .expect("no help after rest");
    });
}

/// After its source is gone, a duplicate that is still open wakes nobody.
#[test]
fn a_duplicate_of_a_dropped_source_wakes_nobody() {
    alone(|| {
        let runtime = Builder::new(2).build().unwrap();
        let (mut client, server) = net::UnixStream::pair().unwrap();
        let duplicate = server.try_clone().unwrap();
        // Keeps the event queue in use.
        let (send, address) = mpsc::channel();
        runtime.spawn(listen(send)).detach();
        address.recv().unwrap();
        runtime
            .block_on(runtime.spawn(async move {
                let mut stream = UnixStream::from_std(server).unwrap();
                stream.write_all(b"x").await.unwrap();
                // Only a read that waits is registered.
                let mut byte = [0];
                let mut read = pin!(stream.read(&mut byte));
                poll_fn(|context| {
                    assert!(read.as_mut().poll(context).is_pending());
                    Poll::Ready(())
                })
                .await;
            }))
            .unwrap();
        client.read_exact(&mut [0]).unwrap();
        let sleeps = || count("sleeps");
        // All asleep, and nothing changes any more.
        thread::sleep(Duration::from_millis(300));
        let before = sleeps();
        for _ in 0..20 {
            client.write_all(b"y").unwrap();
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(sleeps(), before);
        drop(duplicate);
    });
}

/// Delivery no longer redistributes batches, even when many timers end together.
#[test]
fn delivery_does_not_push_batches() {
    alone(|| {
        for _ in 0..5 {
            let runtime = Builder::new(3).build().unwrap();
            let before = count("pushed");
            let work = || async {
                for _ in 0..50 {
                    sleep(Duration::from_millis(1)).await;
                    let begin = Instant::now();
                    while begin.elapsed() < Duration::from_micros(20) {}
                }
            };
            let tasks: Vec<_> = (0..100).map(|_| runtime.spawn(work())).collect();
            runtime.block_on(async {
                for task in tasks {
                    task.await.unwrap();
                }
            });
            drop(runtime);
            assert_eq!(count("pushed"), before);
        }
    });
}
