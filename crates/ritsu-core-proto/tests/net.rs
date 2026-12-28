//! Sockets and timers with the real kernel.
#![cfg(not(miri))]
use ritsu_core_proto::{
    net::{TcpListener, TcpStream},
    runtime::{Builder, Spawner, Spread},
    source::sleep,
};
use std::{
    future::{poll_fn, Future},
    io::{Read, Write},
    net::{Shutdown, SocketAddr, TcpStream as Client},
    sync::{mpsc, Arc, Mutex},
    task::{Context, Wake, Waker},
    thread,
    time::{Duration, Instant},
};

const LIMIT: Duration = Duration::from_secs(30);

fn within<T: Send + 'static>(test: impl FnOnce() -> T + Send + 'static) -> T {
    let (done, result) = mpsc::channel();
    let thread = thread::spawn(move || done.send(test()));
    let result = result.recv_timeout(LIMIT);
    if result.is_err() && thread.is_finished() {
        thread.join().unwrap().unwrap();
    }
    result.expect("the test did not end")
}

fn any_port() -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], 0))
}

async fn serve(address: mpsc::Sender<SocketAddr>) {
    let listener = TcpListener::bind(any_port()).unwrap();
    address.send(listener.local_addr().unwrap()).unwrap();
    loop {
        let mut stream = listener.accept().await.unwrap();
        let echo = async move {
            let mut buffer = [0; 1000];
            while let Ok(count @ 1..) = stream.read(&mut buffer).await {
                if stream.write_all(&buffer[..count]).await.is_err() {
                    return;
                }
            }
        };
        Spawner::current().unwrap().spawn(echo).detach();
    }
}

fn connect(address: SocketAddr) -> Client {
    let client = Client::connect(address).unwrap();
    client.set_read_timeout(Some(LIMIT)).unwrap();
    client.set_nodelay(true).unwrap();
    client
}

#[test]
fn many_connections_echo_all_bytes() {
    within(|| {
        for workers in [1, 2, 4] {
            let runtime = Builder::new(workers).build().unwrap();
            let (send, address) = mpsc::channel();
            let server = runtime.spawn(serve(send));
            let address = address.recv().unwrap();
            let clients: Vec<_> = (0..8usize)
                .map(|id| {
                    thread::spawn(move || {
                        let mut client = connect(address);
                        // Shorter than, as long as, and longer than the buffer.
                        for size in [1, 999, 1000, 1001, 40_000, 400_000] {
                            let sent: Vec<_> = (0..size).map(|at| (at * 7 + id) as u8).collect();
                            let mut writer = client.try_clone().unwrap();
                            let copy = sent.clone();
                            let writing = thread::spawn(move || writer.write_all(&copy).unwrap());
                            let mut back = vec![0; size];
                            client.read_exact(&mut back).unwrap();
                            assert!(back == sent);
                            writing.join().unwrap();
                        }
                        // Data and the end in one event.
                        client.write_all(b"last").unwrap();
                        client.shutdown(Shutdown::Write).unwrap();
                        let mut rest = Vec::new();
                        client.read_to_end(&mut rest).unwrap();
                        assert_eq!(rest, b"last");
                    })
                })
                .collect();
            for client in clients {
                client.join().unwrap();
            }
            drop(server);
            runtime.shutdown(LIMIT).unwrap();
        }
    });
}

#[test]
fn a_blocked_worker_does_not_hold_up_the_sockets() {
    within(|| {
        let runtime = Builder::new(2).build().unwrap();
        let (send, address) = mpsc::channel();
        runtime.spawn(serve(send)).detach();
        let address = address.recv().unwrap();
        let mut clients: Vec<_> = (0..8).map(|_| connect(address)).collect();
        let round = |clients: &mut Vec<Client>| {
            for client in clients {
                client.write_all(&[1]).unwrap();
                client.read_exact(&mut [0]).unwrap();
            }
        };
        round(&mut clients);
        let (release, wait) = mpsc::channel::<()>();
        let (started, running) = mpsc::channel();
        let blocked = runtime.spawn(async move {
            started.send(()).unwrap();
            wait.recv().unwrap();
        });
        running.recv().unwrap();
        round(&mut clients);
        round(&mut clients);
        release.send(()).unwrap();
        runtime.block_on(blocked).unwrap();
    });
}

#[test]
fn a_thread_outside_uses_sockets_and_timers() {
    within(|| {
        let runtime = Builder::new(2).build().unwrap();
        let (send, address) = mpsc::channel();
        runtime.spawn(serve(send)).detach();
        let client = connect(address.recv().unwrap());
        let begin = Instant::now();
        runtime.block_on(async {
            sleep(Duration::from_millis(20)).await;
            let mut stream = TcpStream::from_std(client).unwrap();
            stream.write_all(&[5; 3000]).await.unwrap();
            let mut back = [0; 3000];
            stream.read_exact(&mut back).await.unwrap();
            assert_eq!(back, [5; 3000]);
        });
        assert!(begin.elapsed() >= Duration::from_millis(20));
    });
}

#[test]
fn an_operation_outside_ends_with_the_runtime() {
    within(|| {
        let runtime = Builder::new(2).build().unwrap();
        let (send, address) = mpsc::channel();
        runtime.spawn(serve(send)).detach();
        let client = connect(address.recv().unwrap());
        let (send, receive) = mpsc::channel();
        let waiting = thread::spawn(move || {
            let runtime: ritsu_core_proto::runtime::Runtime = receive.recv().unwrap();
            let end = runtime.spawner();
            thread::scope(|scope| {
                let mut stream = TcpStream::from_std(client).unwrap();
                let (ready, go) = mpsc::channel();
                let runtime = &runtime;
                let reading = scope.spawn(move || {
                    runtime.block_on(async {
                        stream.write_all(&[1]).await.unwrap();
                        stream.read_exact(&mut [0]).await.unwrap();
                        ready.send(()).unwrap();
                        stream.read(&mut [0]).await
                    })
                });
                go.recv().unwrap();
                end.close();
                assert!(matches!(reading.join().unwrap(), Ok(0) | Err(_)));
            });
        });
        send.send(runtime).unwrap();
        waiting.join().unwrap();
    });
}

#[test]
fn many_timers_fire_in_time() {
    within(|| {
        let runtime = Builder::new(2).build().unwrap();
        let tasks: Vec<_> = (0..200u64)
            .map(|id| {
                runtime.spawn(async move {
                    let begin = Instant::now();
                    let wait = Duration::from_micros(id * 300);
                    sleep(wait).await;
                    assert!(begin.elapsed() >= wait);
                })
            })
            .collect();
        runtime.block_on(async {
            for task in tasks {
                task.await.unwrap();
            }
        });
    });
}

/// Many events at once, while one worker is blocked again and again.
#[test]
fn a_batch_of_events_reaches_every_task() {
    for spread in [Spread::Own, Spread::Stay, Spread::Shortest, Spread::Home] {
        within(move || {
            let runtime = Builder::new(3).spread(spread).build().unwrap();
            let (send, address) = mpsc::channel();
            runtime.spawn(serve(send)).detach();
            let address = address.recv().unwrap();
            let blocks = runtime.spawn(async {
                for _ in 0..20 {
                    thread::sleep(Duration::from_millis(5));
                    sleep(Duration::from_millis(1)).await;
                }
            });
            let mut clients: Vec<_> = (0..100).map(|_| connect(address)).collect();
            for round in 0..100u8 {
                for client in &mut clients {
                    client.write_all(&[round; 10]).unwrap();
                }
                for client in &mut clients {
                    let mut back = [0; 10];
                    client.read_exact(&mut back).unwrap();
                    assert_eq!(back, [round; 10]);
                }
            }
            runtime.block_on(blocks).unwrap();
            #[cfg(feature = "counters")]
            if matches!(spread, Spread::Shortest | Spread::Home) {
                let counts = ritsu_core_proto::runtime::counts();
                let pushed = counts.iter().find(|(name, _)| *name == "pushed").unwrap();
                assert!(pushed.1 > 0, "no task went to another worker");
            }
        });
    }
}

/// A waker is code of the program and can block. What the same look had woken before it must not
/// wait for that.
#[test]
fn a_waker_that_blocks_does_not_hide_other_tasks() {
    struct Blocks(mpsc::Sender<Instant>);
    impl Wake for Blocks {
        fn wake(self: Arc<Self>) {
            self.0.send(Instant::now()).unwrap();
            // Far longer than a busy machine keeps a thread waiting.
            thread::sleep(Duration::from_millis(300));
        }
    }
    /// Notes when a task was woken.
    struct Notes(Mutex<Option<Instant>>, Waker);
    impl Wake for Notes {
        fn wake(self: Arc<Self>) {
            self.0.lock().unwrap().get_or_insert_with(Instant::now);
            self.1.wake_by_ref();
        }
    }
    for spread in [Spread::Own, Spread::Stay, Spread::Shortest, Spread::Home] {
        // Which worker keeps which timer varies, and with it the order. Try until one was before.
        let judged = (0..20).any(|_| {
            within(move || {
                let runtime = Builder::new(2).spread(spread).build().unwrap();
                let (began, blocked) = mpsc::channel();
                let (ran, times) = mpsc::channel();
                runtime.block_on(async {
                    let late = |after| {
                        let ran = ran.clone();
                        async move {
                            let mut timer = std::pin::pin!(sleep(Duration::from_millis(after)));
                            let mut notes = None;
                            poll_fn(|context| {
                                let own = context.waker().clone();
                                let notes = notes
                                    .get_or_insert_with(|| Arc::new(Notes(Mutex::new(None), own)));
                                let waker = Waker::from(notes.clone());
                                timer.as_mut().poll(&mut Context::from_waker(&waker))
                            })
                            .await;
                            let woken = notes.unwrap().0.lock().unwrap().unwrap();
                            ran.send((woken, Instant::now())).unwrap();
                        }
                    };
                    let tasks: Vec<_> = (0..6).map(|_| runtime.spawn(late(10))).collect();
                    let blocks = runtime.spawn(async move {
                        let mut timer = std::pin::pin!(sleep(Duration::from_millis(15)));
                        {
                            let waker = Waker::from(Arc::new(Blocks(began)));
                            let mut context = Context::from_waker(&waker);
                            assert!(timer.as_mut().poll(&mut context).is_pending());
                        }
                        // Until the waker has run.
                        sleep(Duration::from_millis(500)).await;
                    });
                    sleep(Duration::from_millis(3)).await;
                    // Both workers are in a turn until all are due, so one look finds them together.
                    let turns: Vec<_> = (0..2)
                        .map(|_| runtime.spawn(async { thread::sleep(Duration::from_millis(25)) }))
                        .collect();
                    for task in tasks.into_iter().chain(turns).chain([blocks]) {
                        task.await.unwrap();
                    }
                });
                let began = blocked.recv().unwrap();
                // Timers lie with the worker that set them, so some may be served after the waker.
                let before = times.try_iter().filter(|(woken, _)| *woken <= began);
                let waits: Vec<_> = before.map(|(woken, ran)| ran - woken).collect();
                let Some(most) = waits.iter().max() else {
                    return false;
                };
                assert!(*most < Duration::from_millis(200), "{spread:?}: {waits:?}");
                true
            })
        });
        assert!(judged, "{spread:?}: nobody was woken before the waker");
    }
}

#[test]
#[cfg(feature = "counters")]
fn an_idle_runtime_with_a_socket_rests() {
    within(|| {
        let runtime = Builder::new(2).build().unwrap();
        let (send, address) = mpsc::channel();
        runtime.spawn(serve(send)).detach();
        let _client = connect(address.recv().unwrap());
        let looks = || ritsu_core_proto::runtime::counts()[4].1;
        thread::sleep(Duration::from_millis(300));
        let before = looks();
        thread::sleep(Duration::from_millis(300));
        // Other tests of this process are excluded by --test-threads 1.
        assert_eq!(looks(), before, "nobody looks while all sleep");
    });
}

/// After its source is gone, a duplicate that is still open wakes nobody.
#[test]
#[cfg(feature = "counters")]
fn a_duplicate_of_a_dropped_source_wakes_nobody() {
    within(|| {
        let runtime = Builder::new(2).build().unwrap();
        let (mut client, server) = std::os::unix::net::UnixStream::pair().unwrap();
        let duplicate = server.try_clone().unwrap();
        // Keeps the event queue in use.
        let (send, address) = mpsc::channel();
        runtime.spawn(serve(send)).detach();
        address.recv().unwrap();
        runtime
            .block_on(runtime.spawn(async move {
                let mut stream = ritsu_core_proto::unix::UnixStream::from_std(server).unwrap();
                stream.write_all(b"x").await.unwrap();
                // Only a read that waits is registered.
                let mut byte = [0];
                let mut read = std::pin::pin!(stream.read(&mut byte));
                std::future::poll_fn(|context| {
                    assert!(std::future::Future::poll(read.as_mut(), context).is_pending());
                    std::task::Poll::Ready(())
                })
                .await;
            }))
            .unwrap();
        client.read_exact(&mut [0]).unwrap();
        let sleeps = || {
            let counts = ritsu_core_proto::runtime::counts();
            counts.iter().find(|(name, _)| *name == "sleeps").unwrap().1
        };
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
