//! Unix sockets, UDP and operations of a user, with the real kernel.
#![cfg(unix)]
use ritsu_core_proto::{
    runtime::{Builder, Runtime},
    source::{sleep, Io},
    udp::UdpSocket,
    unix::{UnixDatagram, UnixListener, UnixStream},
};
use rustix::net::{sendmsg, SendAncillaryBuffer, SendAncillaryMessage, SendFlags};
use std::{
    future::{poll_fn, Future},
    io::{self, IoSlice, Read, Write},
    mem::MaybeUninit,
    net::{self, SocketAddr},
    os::{fd::AsFd, unix::net as std_unix},
    path::PathBuf,
    pin::Pin,
    sync::{
        atomic::{AtomicUsize, Ordering::SeqCst},
        mpsc, Arc, OnceLock,
    },
    task::{Context, Poll, Wake},
    thread,
    time::Duration,
};

const LIMIT: Duration = Duration::from_secs(10);

/// Run a task and the test on a runtime with two workers.
fn run<F>(test: impl FnOnce() -> F + Send + 'static) -> F::Output
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    let (done, result) = mpsc::channel();
    let thread = thread::spawn(move || {
        let builder = Builder::new(2);
        #[cfg(feature = "own-event-queues")]
        let builder = builder.own_event_queues();
        let runtime: Runtime = builder.build().unwrap();
        let task = runtime.spawn(async move { test().await });
        done.send(runtime.block_on(task).unwrap()).unwrap();
    });
    let result = result.recv_timeout(LIMIT);
    if result.is_err() && thread.is_finished() {
        thread.join().unwrap();
    }
    result.expect("the test did not end")
}

#[test]
fn an_accepted_seat_outlives_the_stream_halves_or_the_keep() {
    use ritsu_core_proto::net::{Release, TcpListener};

    run(|| async {
        let listener = TcpListener::bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let address = listener.local_addr().unwrap();
        let releases = Arc::new(AtomicUsize::new(0));
        let rejected = net::TcpStream::connect(address).unwrap();
        let (socket, peer) = listener.accept_held(|_| None).await.unwrap();
        assert!(socket.is_none());
        assert_eq!(peer, rejected.local_addr().unwrap());
        for keep_last in [true, false] {
            let before = releases.load(SeqCst);
            let client = net::TcpStream::connect(address).unwrap();
            let counted = releases.clone();
            let (socket, peer) = listener
                .accept_held(|peer| {
                    assert_eq!(peer, client.local_addr().unwrap());
                    Some(Release::new(move || {
                        counted.fetch_add(1, SeqCst);
                    }))
                })
                .await
                .unwrap();
            assert_eq!(peer, client.local_addr().unwrap());
            let (stream, keep) = socket.unwrap();
            let (read, write) = stream.into_split();
            if keep_last {
                drop((read, write));
                assert_eq!(releases.load(SeqCst), before);
                drop(keep);
            } else {
                drop((keep, read));
                assert_eq!(releases.load(SeqCst), before);
                drop(write);
            }
            assert_eq!(releases.load(SeqCst), before + 1);
        }
    });
}

#[cfg(feature = "own-event-queues")]
#[test]
fn a_removed_descriptor_can_register_in_a_different_shard() {
    run(|| async {
        let (socket, mut peer) = std_unix::UnixStream::pair().unwrap();
        socket.set_nonblocking(true).unwrap();
        let first = Io::new(socket);
        let mut byte = [0];
        drop(waits(first.read_with(|mut socket| socket.read(&mut byte))).await);
        let next = Io::new(first.into_inner().unwrap());
        let pending = waits(next.read_with(|mut socket| socket.read(&mut byte))).await;
        peer.write_all(b"x").unwrap();
        assert_eq!(pending.await.unwrap(), 1);
        assert_eq!(byte, *b"x");
    });
}

/// A path that is removed at the end.
struct Place(PathBuf);
impl Place {
    fn new(name: &str) -> Self {
        // Short, because the system allows about 100 bytes.
        let path = std::env::temp_dir().join(format!("rcp-{}-{name}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        Self(path)
    }
}
impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Poll it once, which has to wait. Only then its source is registered.
async fn waits<F: Future>(future: F) -> Pin<Box<F>> {
    let mut future = Box::pin(future);
    poll_fn(|context| {
        assert!(future.as_mut().poll(context).is_pending());
        Poll::Ready(())
    })
    .await;
    future
}

fn any_port() -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], 0))
}

#[test]
fn unix_streams_echo_all_bytes_and_see_the_end() {
    run(|| async {
        let place = Place::new("echo");
        let listener = UnixListener::bind(&place.0).unwrap();
        let path = place.0.clone();
        let client = thread::spawn(move || {
            for size in [1, 999, 1000, 1001, 400_000] {
                let mut client = std_unix::UnixStream::connect(&path).unwrap();
                let sent: Vec<_> = (0..size).map(|at| (at * 7) as u8).collect();
                let (mut writer, copy) = (client.try_clone().unwrap(), sent.clone());
                let writing = thread::spawn(move || {
                    writer.write_all(&copy).unwrap();
                    writer.shutdown(net::Shutdown::Write).unwrap();
                });
                let mut back = Vec::new();
                client.read_to_end(&mut back).unwrap();
                assert!(back == sent);
                writing.join().unwrap();
            }
        });
        for _ in 0..5 {
            let mut stream = listener.accept().await.unwrap();
            let mut buffer = [0; 1000];
            loop {
                let count = stream.read(&mut buffer).await.unwrap();
                if count == 0 {
                    break;
                }
                stream.write_all(&buffer[..count]).await.unwrap();
            }
        }
        client.join().unwrap();
    });
}

#[test]
fn a_connection_to_a_path_works_and_a_missing_one_is_an_error() {
    run(|| async {
        let place = Place::new("connect");
        assert!(UnixStream::connect(&place.0).await.is_err());
        let listener = UnixListener::bind(&place.0).unwrap();
        let mut client = UnixStream::connect(&place.0).await.unwrap();
        let mut server = listener.accept().await.unwrap();
        client.write_all(b"hello").await.unwrap();
        let mut buffer = [0; 9];
        assert_eq!(server.read(&mut buffer).await.unwrap(), 5);
        drop(client);
        assert_eq!(server.read(&mut buffer).await.unwrap(), 0);
    });
}

/// A write after the peer has gone is an error and not a signal, which would end the process of a
/// host that does not ignore it. Test programs do, so this looks at the option.
#[cfg(target_os = "macos")]
#[test]
fn no_unix_stream_raises_a_signal() {
    run(|| async {
        let place = Place::new("signal");
        let listener = UnixListener::bind(&place.0).unwrap();
        let connected = UnixStream::connect(&place.0).await.unwrap();
        let accepted = listener.accept().await.unwrap();
        // macOS refuses to set the option once the peer has gone.
        drop(UnixStream::connect(&place.0).await.unwrap());
        let left = listener.accept().await.unwrap();
        let (one, other) = UnixStream::pair().unwrap();
        let loud: Vec<_> = [
            ("connected", connected),
            ("accepted", accepted),
            ("left", left),
            ("one", one),
            ("other", other),
        ]
        .into_iter()
        .filter_map(|(name, mut stream)| {
            let quiet = rustix::net::sockopt::socket_nosigpipe(stream.io().get_ref());
            (!quiet.unwrap()).then_some(name)
        })
        .collect();
        assert!(loud.is_empty(), "{loud:?}");
    });
}

/// Three parts, of which the second carries a descriptor. All of them arrive before the first
/// read, so there is one event.
fn send_parts(sender: &std_unix::UnixStream) {
    (&*sender).write_all(b"one").unwrap();
    let passed = [sender.as_fd()];
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
    let mut message = SendAncillaryBuffer::new(&mut space);
    assert!(message.push(SendAncillaryMessage::ScmRights(&passed)));
    let part = [IoSlice::new(b"two")];
    sendmsg(sender, &part, &mut message, SendFlags::empty()).unwrap();
    (&*sender).write_all(b"three").unwrap();
}

/// A read stops at the descriptor, with more behind it and without another event.
#[test]
fn a_read_that_a_passed_descriptor_cuts_short_hides_nothing() {
    run(|| async {
        let (sender, receiver) = std_unix::UnixStream::pair().unwrap();
        let mut receiver = UnixStream::from_std(receiver).unwrap();
        drop(waits(receiver.read(&mut [0; 9])).await);
        send_parts(&sender);
        let (mut all, mut reads) = (Vec::new(), 0);
        while all.len() < 11 {
            let mut buffer = [0; 100];
            let count = receiver.read(&mut buffer).await.unwrap();
            all.extend_from_slice(&buffer[..count]);
            reads += 1;
        }
        assert_eq!(all, b"onetwothree");
        assert!(reads > 1, "nothing was cut short, so this shows nothing");
    });
}

#[test]
fn datagrams_that_came_with_one_event_are_all_received() {
    run(|| async {
        let socket = UdpSocket::bind(any_port()).unwrap();
        let address = socket.local_addr().unwrap();
        let client = net::UdpSocket::bind(any_port()).unwrap();
        drop(waits(socket.recv(&mut [0; 9])).await);
        for size in [3, 0, 9, 1] {
            client.send_to(&[7; 9][..size], address).unwrap();
        }
        let mut buffer = [0; 100];
        for size in [3, 0, 9, 1] {
            let (count, from) = socket.recv_from(&mut buffer).await.unwrap();
            assert_eq!((count, from), (size, client.local_addr().unwrap()));
        }
        assert_eq!(
            socket
                .send_to(b"back", client.local_addr().unwrap())
                .await
                .unwrap(),
            4
        );
        assert_eq!(client.recv(&mut buffer).unwrap(), 4);
        // Now it has to wait.
        let later = thread::spawn(move || {
            thread::sleep(Duration::from_millis(20));
            client.send_to(b"late", address).unwrap();
        });
        assert_eq!(socket.recv_from(&mut buffer).await.unwrap().0, 4);
        later.join().unwrap();
    });
}

/// A datagram is one unit, so an empty buffer takes it and loses its bytes.
#[test]
fn an_empty_buffer_still_takes_a_datagram() {
    run(|| async {
        let socket = UdpSocket::bind(any_port()).unwrap();
        let client = net::UdpSocket::bind(any_port()).unwrap();
        client.connect(socket.local_addr().unwrap()).unwrap();
        let (one, other) = UnixDatagram::pair().unwrap();
        let later = thread::spawn(move || {
            thread::sleep(Duration::from_millis(20));
            client.send(b"lost").unwrap();
            client.send(b"next").unwrap();
        });
        // It waits until one is there.
        assert_eq!(socket.recv_from(&mut []).await.unwrap().0, 0);
        assert_eq!(socket.recv(&mut [0; 9]).await.unwrap(), 4);
        later.join().unwrap();
        for text in [&b"lost"[..], b"next!"] {
            one.send(text).await.unwrap();
        }
        assert_eq!(other.recv(&mut []).await.unwrap(), 0);
        assert_eq!(other.recv(&mut [0; 9]).await.unwrap(), 5);
    });
}

/// Several tasks receive from one socket, and some of them give up. Each datagram arrives once.
/// Prints how often they ask the kernel, because each attempt is a system call.
#[test]
fn several_receivers_share_a_socket() {
    for receivers in [1, 4] {
        let attempts = run(move || async move {
            const COUNT: usize = 2000;
            let socket = net::UdpSocket::bind(any_port()).unwrap();
            socket.set_nonblocking(true).unwrap();
            let address = socket.local_addr().unwrap();
            let socket = Arc::new(Io::new(socket));
            let (attempts, received) = (Arc::new(AtomicUsize::new(0)), mpsc::channel());
            let spawner = ritsu_core_proto::runtime::Spawner::current().unwrap();
            let tasks: Vec<_> = (0..receivers)
                .map(|id| {
                    let (socket, attempts) = (socket.clone(), attempts.clone());
                    let received = received.0.clone();
                    spawner.spawn(async move {
                        for turn in 0usize.. {
                            let mut packet = [0; 4];
                            let mut receiving = socket.read_with(|socket| {
                                attempts.fetch_add(1, SeqCst);
                                socket.recv(&mut packet)
                            });
                            if id % 2 == 1 && turn % 3 == 0 {
                                // Wait a little, then drop it, perhaps after it was woken.
                                let mut once = false;
                                let given_up = poll_fn(|context| {
                                    let result = Pin::new(&mut receiving).poll(context);
                                    if result.is_ready() || std::mem::replace(&mut once, true) {
                                        return Poll::Ready(result);
                                    }
                                    context.waker().wake_by_ref();
                                    Poll::Pending
                                })
                                .await;
                                drop(receiving);
                                if given_up.is_pending() {
                                    continue;
                                }
                            } else {
                                receiving.await.unwrap();
                            }
                            let number = u32::from_le_bytes(packet);
                            if number == u32::MAX {
                                return;
                            }
                            received.send(number).unwrap();
                        }
                    })
                })
                .collect();
            let (client, received) = (net::UdpSocket::bind(any_port()).unwrap(), received.1);
            let mut seen = vec![0; COUNT];
            for burst in 0..COUNT / 4 {
                for n in burst * 4..burst * 4 + 4 {
                    client.send_to(&(n as u32).to_le_bytes(), address).unwrap();
                }
                for _ in 0..4 {
                    // Loopback loses nothing while so little is on its way.
                    seen[received.recv().unwrap() as usize] += 1;
                }
            }
            assert!(seen.iter().all(|&times| times == 1));
            for task in tasks {
                client.send_to(&u32::MAX.to_le_bytes(), address).unwrap();
                task.detach();
            }
            attempts.load(SeqCst) as f64 / COUNT as f64
        });
        println!("{receivers} receivers: {attempts:.2} attempts for each datagram");
    }
}

/// Two receives of one socket. The first one waits longer and is kept without being polled, as a
/// `select!` with a long branch does. That must not keep a datagram from the second one.
mod a_receive_that_is_only_kept {
    use super::*;
    use std::{sync::Mutex, task::Waker};

    fn once<T>(future: &mut (impl Future<Output = T> + Unpin), waker: &Waker) -> Poll<T> {
        Pin::new(future).poll(&mut Context::from_waker(waker))
    }

    /// The socket and one that sends to it.
    fn pair() -> (Arc<UdpSocket>, net::UdpSocket) {
        let socket = Arc::new(UdpSocket::bind(any_port()).unwrap());
        let client = net::UdpSocket::bind(any_port()).unwrap();
        client.connect(socket.local_addr().unwrap()).unwrap();
        (socket, client)
    }

    #[test]
    fn in_the_same_task() {
        run(|| async {
            let (socket, client) = pair();
            let (mut one, mut two) = ([0; 1], [0; 1]);
            let mut kept = Box::pin(socket.recv(&mut one));
            poll_fn(|context| {
                assert!(once(&mut kept, context.waker()).is_pending());
                Poll::Ready(())
            })
            .await;
            let later = thread::spawn(move || {
                thread::sleep(Duration::from_millis(20));
                client.send(&[1]).unwrap();
            });
            assert_eq!(socket.recv(&mut two).await.unwrap(), 1);
            drop(kept);
            later.join().unwrap();
        });
    }

    /// As in a set of futures, which polls only those whose own waker was called.
    #[test]
    fn in_the_same_task_with_a_waker_of_its_own() {
        struct Flag(Mutex<(bool, Option<Waker>)>);
        impl Wake for Flag {
            fn wake(self: Arc<Self>) {
                let mut state = self.0.lock().unwrap();
                state.0 = true;
                if let Some(waker) = state.1.take() {
                    waker.wake();
                }
            }
        }
        run(|| async {
            let (socket, client) = pair();
            let (mut one, mut two) = ([0; 1], [0; 1]);
            let mut kept = Box::pin(socket.recv(&mut one));
            let mut member = Box::pin(socket.recv(&mut two));
            let flag = Arc::new(Flag(Mutex::new((true, None))));
            let waker = Waker::from(flag.clone());
            let mut client = Some(client);
            let count = poll_fn(|context| {
                if client.is_some() {
                    assert!(once(&mut kept, context.waker()).is_pending());
                }
                let called = {
                    let mut state = flag.0.lock().unwrap();
                    state.1 = Some(context.waker().clone());
                    std::mem::take(&mut state.0)
                };
                if called {
                    if let Poll::Ready(result) = once(&mut member, &waker) {
                        return Poll::Ready(result.unwrap());
                    }
                }
                if let Some(client) = client.take() {
                    client.send(&[1]).unwrap();
                }
                Poll::Pending
            })
            .await;
            assert_eq!(count, 1);
        });
    }

    #[test]
    fn in_another_task_that_is_busy() {
        run(|| async {
            let (socket, client) = pair();
            let spawner = ritsu_core_proto::runtime::Spawner::current().unwrap();
            let (waits, waiting) = mpsc::channel();
            let (release, released) = mpsc::channel::<()>();
            let own = socket.clone();
            let busy = spawner.spawn(async move {
                let mut one = [0; 1];
                let mut kept = Box::pin(own.recv(&mut one));
                poll_fn(|context| {
                    assert!(once(&mut kept, context.waker()).is_pending());
                    Poll::Ready(())
                })
                .await;
                waits.send(()).unwrap();
                // Until the other one has the datagram.
                released.recv().unwrap();
            });
            waiting.recv().unwrap();
            let later = thread::spawn(move || {
                thread::sleep(Duration::from_millis(20));
                client.send(&[1]).unwrap();
            });
            assert_eq!(socket.recv(&mut [0; 1]).await.unwrap(), 1);
            release.send(()).unwrap();
            busy.await.unwrap();
            later.join().unwrap();
        });
    }
}

/// Only one of them tells the kernel.
#[test]
fn many_first_uses_at_once_find_one_place() {
    run(|| async {
        for _ in 0..200 {
            let socket = Arc::new(UdpSocket::bind(any_port()).unwrap());
            let address = socket.local_addr().unwrap();
            let spawner = ritsu_core_proto::runtime::Spawner::current().unwrap();
            let tasks: Vec<_> = (0..4)
                .map(|_| {
                    let socket = socket.clone();
                    spawner.spawn(async move { socket.recv(&mut [0; 1]).await.unwrap() })
                })
                .collect();
            let client = net::UdpSocket::bind(any_port()).unwrap();
            for _ in 0..4 {
                client.send_to(&[1], address).unwrap();
            }
            for task in tasks {
                assert_eq!(task.await.unwrap(), 1);
            }
        }
    });
}

/// A source that the kernel does not watch is an error for everybody, and nothing stays behind.
#[test]
fn a_source_that_cannot_be_watched_is_an_error() {
    run(|| async {
        let socket = UdpSocket::bind(any_port()).unwrap();
        socket.connect(socket.local_addr().unwrap()).unwrap();
        // The slot of the refused one is used again.
        for _ in 0..2 {
            let file = Io::new(NotWatched);
            for _ in 0..2 {
                let read = file.read_with(|_| Err::<(), _>(io::ErrorKind::WouldBlock.into()));
                assert_ne!(read.await.unwrap_err().kind(), io::ErrorKind::WouldBlock);
            }
            socket.send(b"x").await.unwrap();
            drop(file);
            assert_eq!(socket.recv(&mut [0; 9]).await.unwrap(), 1);
        }
    });
}

#[test]
fn registering_the_same_descriptor_cannot_redirect_a_waiter() {
    run(|| async {
        let (socket, mut peer) = std_unix::UnixStream::pair().unwrap();
        socket.set_nonblocking(true).unwrap();
        let first = Io::new(&socket);
        let reading = waits(first.read_with(|_| (&socket).read(&mut [0]))).await;
        let second = ritsu_core_proto::io::Async::new(&socket);
        assert!(matches!(second, Err(e) if e.kind() == io::ErrorKind::AlreadyExists));
        peer.write_all(b"x").unwrap();
        assert_eq!(reading.await.unwrap(), 1);
    });
}

/// The kernel watches the open file, so a duplicate would keep the entry of a source that is
/// gone. Linux then refuses to add the same descriptor again.
#[test]
fn a_descriptor_that_lives_on_can_be_watched_again() {
    run(|| async {
        let client = net::UdpSocket::bind(any_port()).unwrap();
        let socket = net::UdpSocket::bind(any_port()).unwrap();
        socket.set_nonblocking(true).unwrap();
        let address = socket.local_addr().unwrap();
        // The same descriptor each time.
        for _ in 0..3 {
            let io = Io::new(socket.as_fd());
            let receive = |fd: &std::os::fd::BorrowedFd<'_>| {
                Ok(rustix::net::recv(fd, &mut [0; 1][..], rustix::net::RecvFlags::empty())?.0)
            };
            let receiving = waits(io.read_with(receive)).await;
            client.send_to(b"x", address).unwrap();
            assert_eq!(receiving.await.unwrap(), 1);
        }
        // A stream of a user, of which a duplicate stays open.
        let (one, other) = std_unix::UnixStream::pair().unwrap();
        let duplicate = one.try_clone().unwrap();
        for stream in [one, duplicate] {
            let mut stream = UnixStream::from_std(stream).unwrap();
            let mut byte = [0];
            let reading = waits(stream.read(&mut byte)).await;
            (&other).write_all(b"y").unwrap();
            assert_eq!(reading.await.unwrap(), 1);
        }
    });
}

/// Others can already wait at a source when the kernel refuses it. The panic of a waker ends there:
/// neither the poll that added the source nor the next waiter notices it.
#[test]
fn a_waker_that_panics_at_a_refused_source_harms_nobody_else() {
    static SOURCE: OnceLock<Io<Refused>> = OnceLock::new();
    static ASKED: AtomicUsize = AtomicUsize::new(0);
    static WOKEN: AtomicUsize = AtomicUsize::new(0);

    struct Hostile;
    impl Wake for Hostile {
        fn wake(self: Arc<Self>) {
            panic!("the waker of a user");
        }
    }
    struct Counts;
    impl Wake for Counts {
        fn wake(self: Arc<Self>) {
            WOKEN.fetch_add(1, SeqCst);
        }
    }
    fn blocks(_: &Refused) -> io::Result<()> {
        Err(io::ErrorKind::WouldBlock.into())
    }
    struct Refused;
    impl AsFd for Refused {
        // Called after the source has a place and before the kernel refuses it.
        fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
            if ASKED.fetch_add(1, SeqCst) == 0 {
                let source = SOURCE.get().unwrap();
                let mut read = Box::pin(source.read_with(blocks));
                let mut write = Box::pin(source.write_with(blocks));
                let (hostile, counts) = (Arc::new(Hostile).into(), Arc::new(Counts).into());
                assert!(read
                    .as_mut()
                    .poll(&mut Context::from_waker(&hostile))
                    .is_pending());
                assert!(write
                    .as_mut()
                    .poll(&mut Context::from_waker(&counts))
                    .is_pending());
                // They go on waiting.
                std::mem::forget((read, write));
            }
            NOT_WATCHED
        }
    }
    run(|| async {
        let source = SOURCE.get_or_init(|| Io::new(Refused));
        let error = source.read_with(blocks).await.unwrap_err();
        assert_ne!(error.kind(), io::ErrorKind::WouldBlock);
    });
    assert_eq!(WOKEN.load(SeqCst), 1);
}

/// Neither system watches a descriptor of this number.
// SAFETY: nobody uses it as if it were open.
const NOT_WATCHED: std::os::fd::BorrowedFd<'static> =
    unsafe { std::os::fd::BorrowedFd::borrow_raw(1_000_000) };

struct NotWatched;
impl std::os::fd::AsFd for NotWatched {
    fn as_fd(&self) -> std::os::fd::BorrowedFd<'_> {
        NOT_WATCHED
    }
}

#[test]
fn an_unreachable_peer_is_an_error_and_the_socket_goes_on() {
    run(|| async {
        let gone = net::UdpSocket::bind(any_port()).unwrap();
        let peer = gone.local_addr().unwrap();
        drop(gone);
        let socket = UdpSocket::bind(any_port()).unwrap();
        socket.connect(peer).unwrap();
        socket.send(b"x").await.unwrap();
        let error = socket.recv(&mut [0; 9]).await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::ConnectionRefused);
        let back = net::UdpSocket::bind(peer).unwrap();
        back.send_to(b"now", socket.local_addr().unwrap()).unwrap();
        assert_eq!(socket.recv(&mut [0; 9]).await.unwrap(), 3);
    });
}

#[test]
fn packets_wait_for_room_and_keep_their_order() {
    run(|| async {
        let place = Place::new("packets");
        let receiver = UnixDatagram::bind(&place.0).unwrap();
        // More than any queue holds.
        const COUNT: u32 = 3000;
        let path = place.0.clone();
        let spawner = ritsu_core_proto::runtime::Spawner::current().unwrap();
        let sending = spawner.spawn(async move {
            let sender = UnixDatagram::unbound().unwrap();
            for n in 0..COUNT {
                let sent = sender.send_to(&n.to_le_bytes(), &path).await.unwrap();
                assert_eq!(sent, 4);
            }
        });
        // Time to fill the queue.
        sleep(Duration::from_millis(50)).await;
        for n in 0..COUNT {
            let mut packet = [0; 9];
            assert_eq!(receiver.recv_from(&mut packet).await.unwrap().0, 4);
            assert_eq!(packet[..4], n.to_le_bytes());
        }
        sending.await.unwrap();
        let (one, other) = UnixDatagram::pair().unwrap();
        one.send(b"packet").await.unwrap();
        assert_eq!(other.recv(&mut [0; 9]).await.unwrap(), 6);
    });
}

/// The operation decides what a result is. A peek leaves everything there.
#[test]
fn an_operation_of_a_user_can_leave_data_behind() {
    run(|| async {
        let listener = net::TcpListener::bind(any_port()).unwrap();
        let mut client = net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let stream = listener.accept().unwrap().0;
        stream.set_nonblocking(true).unwrap();
        let stream = Io::new(stream);
        let later = thread::spawn(move || {
            thread::sleep(Duration::from_millis(20));
            client.write_all(b"abc").unwrap();
            client
        });
        let mut attempts = 0;
        for _ in 0..3 {
            let first = stream
                .read_with(|stream| {
                    attempts += 1;
                    let mut byte = [0];
                    stream.peek(&mut byte)?;
                    Ok(char::from(byte[0]))
                })
                .await;
            assert_eq!(first.unwrap(), 'a');
        }
        assert!(attempts <= 5, "{attempts} attempts, so it did not wait");
        let mut client = later.join().unwrap();
        // One byte at a time out of one event, and an interrupted call runs again.
        let mut interrupted = false;
        for expected in *b"abc" {
            let byte = stream.read_with(|mut stream| {
                if !std::mem::replace(&mut interrupted, true) {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                let mut byte = [0];
                stream.read_exact(&mut byte)?;
                Ok(byte[0])
            });
            assert_eq!(byte.await.unwrap(), expected);
        }
        let sent = stream.write_with(|mut stream| stream.write(b"xy")).await;
        assert_eq!(sent.unwrap(), 2);
        client.read_exact(&mut [0; 2]).unwrap();
    });
}

#[test]
fn successor_watch_reports_data_already_present() {
    let (near, mut far) = std_unix::UnixStream::pair().unwrap();
    near.set_nonblocking(true).unwrap();
    let io = Io::new(near);
    Builder::new(2).build().unwrap().block_on(poll_fn(|cx| {
        let mut read = io.read_with(|mut fd| fd.read(&mut [0]));
        assert!(Pin::new(&mut read).poll(cx).is_pending());
        Poll::Ready(())
    }));
    run(move || async move {
        let mut sent = false;
        let mut byte = [0];
        let n = io
            .read_with(|mut fd| {
                let result = fd.read(&mut byte);
                if !sent {
                    assert_eq!(
                        result.as_ref().unwrap_err().kind(),
                        io::ErrorKind::WouldBlock
                    );
                    // After observing empty on the closed worker, before place_after.
                    far.write_all(b"x").unwrap();
                    sent = true;
                }
                result
            })
            .await
            .unwrap();
        assert_eq!((n, byte), (1, *b"x"));
    });
}

#[test]
fn sockets_outlive_their_runtimes() {
    let runtime = || Builder::new(2).build().unwrap();
    let (near, mut far) = std_unix::UnixStream::pair().unwrap();
    near.set_nonblocking(true).unwrap();
    let io = Io::new(near);
    let read = || {
        io.read_with(|mut near| {
            let mut byte = [0];
            near.read(&mut byte).map(|count| (count, byte[0]))
        })
    };
    // Both began on the first runtime and still wait when it ends, and again when the next one does.
    let (mut first, mut second, mut given_up) = (read(), read(), read());
    for _ in 0..3 {
        runtime().block_on(poll_fn(|cx| {
            for one in [&mut first, &mut second, &mut given_up] {
                assert!(Pin::new(one).poll(cx).is_pending());
            }
            Poll::Ready(())
        }));
    }
    drop(given_up);
    runtime().block_on(async {
        let write = async {
            sleep(Duration::from_millis(5)).await;
            far.write_all(&[7, 8]).unwrap();
        };
        let both = ritsu::future::try_join(&mut first, &mut second);
        let (Ok((one, two)), ()) = ritsu::future::join(both, write).await else {
            panic!("a read failed");
        };
        let mut both = [one, two];
        both.sort();
        assert_eq!(both, [(1, 7), (1, 8)]);
    });
    // A runtime that has ended takes nothing, and nothing hangs.
    let ended = runtime();
    let spawner = ended.spawner();
    ended.block_on(poll_fn(|cx| {
        assert!(Pin::new(&mut read()).poll(cx).is_pending());
        Poll::Ready(())
    }));
    drop((ended, spawner));
    runtime().block_on(async {
        drop(far);
        assert_eq!(read().await.unwrap(), (0, 0));
    });
}
