//! Sockets and timers with the real kernel.
use ritsu_core_proto::{
    net::{TcpListener, TcpStream},
    runtime::{Builder, Spawner, Spread},
    source::sleep,
};
use std::{
    future::{poll_fn, Future},
    io::{Read, Write},
    net::{Shutdown, SocketAddr, TcpStream as Client},
    sync::{
        atomic::{AtomicUsize, Ordering::SeqCst},
        mpsc, Arc, Mutex,
    },
    task::{Context, Poll, Wake, Waker},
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
fn adopted_tcp_registers_only_when_a_read_has_to_wait() {
    within(|| {
        let rt = Builder::new(2).build().unwrap();
        let listener = std::net::TcpListener::bind(any_port()).unwrap();
        let mut peer = connect(listener.local_addr().unwrap());
        let (socket, _) = listener.accept().unwrap();
        peer.write_all(b"a").unwrap();
        let mut buf = [0];
        assert_eq!(socket.peek(&mut buf).unwrap(), 1);
        let meter = rt.spawner();
        rt.block_on(rt.spawn(async move {
            let mut stream = TcpStream::from_std(socket).unwrap();
            stream.read_exact(&mut buf).await.unwrap();
            assert_eq!(buf, *b"a");
            assert_eq!(meter.inventory().sources, 0);
            let mut next = std::pin::pin!(stream.read_exact(&mut buf));
            poll_fn(|cx| {
                assert!(next.as_mut().poll(cx).is_pending());
                Poll::Ready(())
            })
            .await;
            assert_eq!(meter.inventory().sources, 1);
            peer.write_all(b"b").unwrap();
            next.await.unwrap();
        }))
        .unwrap();
        assert_eq!(rt.spawner().inventory().sources, 0);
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
    for spread in [
        Spread::Own,
        Spread::Stay,
        Spread::Surplus,
        Spread::Shortest,
        Spread::Home,
    ] {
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
        });
    }
}

/// A task that wakes itself is ready again, but in no queue until its worker goes on. That one may
/// call a waker that blocks before.
#[test]
fn a_waker_that_blocks_does_not_hold_a_ready_task() {
    struct Blocks(mpsc::Sender<()>);
    impl Wake for Blocks {
        fn wake(self: Arc<Self>) {
            self.0.send(()).unwrap();
            thread::sleep(Duration::from_millis(400));
        }
    }
    for spread in [Spread::Own, Spread::Shortest] {
        within(move || {
            let runtime = Builder::new(2).spread(spread).build().unwrap();
            let polls: Vec<_> = (0..2).map(|_| Arc::new(AtomicUsize::new(0))).collect();
            for one in &polls {
                let polls = one.clone();
                let work = poll_fn(move |context| {
                    polls.fetch_add(1, SeqCst);
                    context.waker().wake_by_ref();
                    Poll::<()>::Pending
                });
                runtime.spawn(work).detach();
            }
            let (began, blocked) = mpsc::channel();
            let mut timer = Box::pin(sleep(Duration::from_millis(20)));
            let waker = Waker::from(Arc::new(Blocks(began)));
            runtime.block_on(poll_fn(|_| {
                let mut context = Context::from_waker(&waker);
                assert!(timer.as_mut().poll(&mut context).is_pending());
                Poll::Ready(())
            }));
            blocked.recv().unwrap();
            // Longer than a look of the other worker takes, also on a busy machine.
            thread::sleep(Duration::from_millis(100));
            let count = || polls.iter().map(|one| one.load(SeqCst)).collect::<Vec<_>>();
            let before = count();
            thread::sleep(Duration::from_millis(200));
            let after = count();
            let went_on = after
                .iter()
                .zip(&before)
                .all(|(after, before)| after > before);
            assert!(went_on, "{spread:?}: {before:?}, then {after:?}");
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
    for spread in [
        Spread::Own,
        Spread::Stay,
        Spread::Surplus,
        Spread::Shortest,
        Spread::Home,
    ] {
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
