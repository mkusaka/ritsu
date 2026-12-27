//! Unix sockets, UDP and operations of a user, with the real kernel.
#![cfg(not(miri))]
use ritsu_core_proto::{
    runtime::{Builder, Runtime},
    source::{sleep, Io},
    udp::UdpSocket,
    unix::{UnixDatagram, UnixListener, UnixStream},
};
use rustix::net::{sendmsg, SendAncillaryBuffer, SendAncillaryMessage, SendFlags};
use std::{
    future::Future,
    io::{self, IoSlice, Read, Write},
    mem::MaybeUninit,
    net::{self, SocketAddr},
    os::{fd::AsFd, unix::net as std_unix},
    path::PathBuf,
    sync::mpsc,
    thread,
    time::Duration,
};

const LIMIT: Duration = Duration::from_secs(30);

/// Run a task and the test on a runtime with two workers.
fn run<F>(test: impl FnOnce() -> F + Send + 'static) -> F::Output
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    let (done, result) = mpsc::channel();
    let thread = thread::spawn(move || {
        let runtime: Runtime = Builder::new(2).build().unwrap();
        let task = runtime.spawn(async move { test().await });
        done.send(runtime.block_on(task).unwrap()).unwrap();
    });
    let result = result.recv_timeout(LIMIT);
    if result.is_err() && thread.is_finished() {
        thread.join().unwrap();
    }
    result.expect("the test did not end")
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

fn any_port() -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], 0))
}

#[test]
fn unix_streams_echo_all_bytes_and_see_the_end() {
    run(|| async {
        let place = Place::new("echo");
        let mut listener = UnixListener::bind(&place.0).unwrap();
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
        let mut listener = UnixListener::bind(&place.0).unwrap();
        let mut client = UnixStream::connect(&place.0).await.unwrap();
        let mut server = listener.accept().await.unwrap();
        client.write_all(b"hello").await.unwrap();
        let mut buffer = [0; 9];
        assert_eq!(server.read(&mut buffer).await.unwrap(), 5);
        drop(client);
        assert_eq!(server.read(&mut buffer).await.unwrap(), 0);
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
        let mut socket = UdpSocket::bind(any_port()).unwrap();
        let address = socket.local_addr().unwrap();
        let client = net::UdpSocket::bind(any_port()).unwrap();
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

#[test]
fn an_unreachable_peer_is_an_error_and_the_socket_goes_on() {
    run(|| async {
        let gone = net::UdpSocket::bind(any_port()).unwrap();
        let peer = gone.local_addr().unwrap();
        drop(gone);
        let mut socket = UdpSocket::bind(any_port()).unwrap();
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
        let mut receiver = UnixDatagram::bind(&place.0).unwrap();
        // More than any queue holds.
        const COUNT: u32 = 3000;
        let path = place.0.clone();
        let spawner = ritsu_core_proto::runtime::Spawner::current().unwrap();
        let sending = spawner.spawn(async move {
            let mut sender = UnixDatagram::unbound().unwrap();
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
        let (mut one, mut other) = UnixDatagram::pair().unwrap();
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
        let mut stream = Io::new(stream);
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
