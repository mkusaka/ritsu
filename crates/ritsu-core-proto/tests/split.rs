//! Halves of a stream and the traits for reading and writing, with the tests of `ritsu` in
//! tests/split.rs and tests/read_append.rs.
#![cfg(all(unix, not(miri)))]
use ritsu::io::{
    AsyncBufRead, AsyncRead, AsyncWrite, BufReader, BufferPool, CopyState, PollRead, PollState,
    PollWrite,
};
use ritsu_core_proto::{
    net::TcpStream,
    runtime::{Builder, Runtime, Spawner},
    source::sleep,
    unix::UnixStream,
};
use std::{
    future::{poll_fn, Future},
    io::{ErrorKind, IoSlice, IoSliceMut, Write},
    net::TcpListener,
    pin::{pin, Pin},
    sync::mpsc,
    task::Poll,
    thread,
    time::Duration,
};

const LIMIT: Duration = Duration::from_secs(30);

fn run<F>(test: F)
where
    F: Future<Output = ()> + Send + 'static,
{
    let (done, result) = mpsc::channel();
    let thread = thread::spawn(move || {
        let runtime: Runtime = Builder::new(2).build().unwrap();
        runtime.block_on(runtime.spawn(test)).unwrap();
        done.send(()).unwrap();
    });
    if result.recv_timeout(LIMIT).is_err() {
        assert!(thread.is_finished(), "the test did not end");
        thread.join().unwrap();
    }
}

fn tcp_pair() -> (TcpStream, TcpStream) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let server = listener.accept().unwrap().0;
    (
        TcpStream::from_std(client).unwrap(),
        TcpStream::from_std(server).unwrap(),
    )
}

/// None if it still waits after a while.
async fn soon<T>(future: impl Future<Output = T>) -> Option<T> {
    let (mut future, mut limit) = (pin!(future), pin!(sleep(Duration::from_millis(10))));
    poll_fn(|context| {
        if let Poll::Ready(output) = future.as_mut().poll(context) {
            return Poll::Ready(Some(output));
        }
        limit.as_mut().poll(context).map(|()| None)
    })
    .await
}

#[test]
fn owned_halves_run_on_separate_tasks_and_drop_sends_the_end() {
    const TOTAL: usize = 1 << 20;
    run(async {
        let spawner = Spawner::current().unwrap();
        for unix in [false, true] {
            // The echo and both client directions all make progress at once.
            macro_rules! exchange {
                ($pair:expr) => {{
                    let (client, server) = $pair;
                    let (mut read, mut write) = client.into_split();
                    let (mut peer_read, mut peer_write) = server.into_split();
                    let echo = spawner.spawn(async move {
                        let (mut buffer, mut total) = (vec![0; 4096], 0);
                        loop {
                            let count = peer_read.read(&mut buffer).await.unwrap();
                            if count == 0 {
                                return total;
                            }
                            peer_write.write_all(&buffer[..count]).await.unwrap();
                            total += count;
                        }
                    });
                    let sender = spawner
                        .spawn(async move { write.write_all(&vec![3; TOTAL]).await.unwrap() });
                    let mut bytes = vec![0; TOTAL];
                    read.read_exact(&mut bytes).await.unwrap();
                    assert!(bytes.iter().all(|&byte| byte == 3));
                    sender.await.unwrap();
                    // Both writers are gone, so each direction ended.
                    assert_eq!(echo.await.unwrap(), TOTAL);
                    assert_eq!(read.read(&mut bytes).await.unwrap(), 0);
                }};
            }
            if unix {
                exchange!(UnixStream::pair().unwrap());
            } else {
                exchange!(tcp_pair());
            }
        }
    });
}

#[test]
fn reunite_and_forget_keep_writes_open() {
    run(async {
        let (a, mut b) = UnixStream::pair().unwrap();
        let (other, _peer) = UnixStream::pair().unwrap();
        let (read, write) = a.into_split();
        let (other_read, other_write) = other.into_split();
        let error = read.reunite(other_write).unwrap_err();
        assert_eq!(error.to_string(), "halves belong to different streams");
        let read = error.0;
        let mut other = other_read.reunite(error.1).unwrap();
        other.write_all(b"still open").await.unwrap();
        let a = write.reunite(read).unwrap();
        let (mut read, write) = a.into_split();
        write.forget();
        // No end was sent. A pending read does not finish.
        let mut byte = [0];
        assert!(soon(b.read(&mut byte)).await.is_none());
        b.write_all(b"r").await.unwrap();
        read.read_exact(&mut byte).await.unwrap();
        assert_eq!(&byte, b"r");
        drop(read);
        assert_eq!(b.read(&mut byte).await.unwrap(), 0);
    });
}

#[test]
fn a_cancelled_writer_sends_the_end_and_a_closed_peer_is_harmless() {
    run(async {
        let (a, mut b) = UnixStream::pair().unwrap();
        let (mut read, mut write) = a.into_split();
        let writer = Spawner::current().unwrap().spawn(async move {
            write.write_all(b"w").await.unwrap();
            std::future::pending::<()>().await;
        });
        let mut byte = [0];
        b.read_exact(&mut byte).await.unwrap();
        drop(writer);
        assert_eq!(b.read(&mut byte).await.unwrap(), 0);
        drop(b);
        assert_eq!(read.read(&mut byte).await.unwrap(), 0);
        // Shutdown after a full disconnect is not an error.
        let (a, b) = UnixStream::pair().unwrap();
        let (read, write) = a.into_split();
        drop(b);
        write.shutdown().unwrap();
        drop((read, write));
    });
}

#[test]
fn borrowed_halves_transfer_at_once_and_return_the_stream() {
    run(async {
        let (mut a, mut b) = tcp_pair();
        // A read that waits does not stand in the way of a write.
        {
            let (mut read, mut write) = a.split();
            let mut four = [0; 4];
            let reading = async {
                read.read_exact(&mut four).await.unwrap();
                four
            };
            let mut reading = pin!(reading);
            poll_fn(|context| {
                assert!(reading.as_mut().poll(context).is_pending());
                Poll::Ready(())
            })
            .await;
            write.write_all(b"ping").await.unwrap();
            let mut back = [0; 4];
            b.read_exact(&mut back).await.unwrap();
            b.write_all(&back).await.unwrap();
            assert_eq!(&reading.await, b"ping");
        }
        b.write_all(b"ping").await.unwrap();
        let (mut read, mut write) = a.split();
        let (mut head, mut tail) = ([0; 1], [0; 3]);
        let mut parts = [IoSliceMut::new(&mut head), IoSliceMut::new(&mut tail)];
        assert_eq!(read.read_vectored(&mut parts).await.unwrap(), 4);
        assert_eq!((&head, &tail), (b"p", b"ing"));
        let parts = [IoSlice::new(b"o"), IoSlice::new(b"k")];
        assert_eq!(write.write_vectored(&parts).await.unwrap(), 2);
        assert!(read.as_ref().peer_addr().unwrap().ip().is_loopback());
        drop((read, write));
        // Borrowed halves never shut the stream down.
        a.write_all(b"!").await.unwrap();
        let mut bytes = [0; 3];
        b.read_exact(&mut bytes).await.unwrap();
        assert_eq!(&bytes, b"ok!");
    });
}

#[test]
fn the_end_comes_after_the_data_and_later_writes_fail() {
    run(async {
        let (mut a, mut b) = tcp_pair();
        a.write_all(b"end").await.unwrap();
        a.shutdown().unwrap();
        a.shutdown().unwrap();
        let mut bytes = [0; 8];
        assert_eq!(b.read(&mut bytes).await.unwrap(), 3);
        assert_eq!(b.read(&mut bytes).await.unwrap(), 0);
        assert_eq!(
            a.write(b"late").await.unwrap_err().kind(),
            ErrorKind::BrokenPipe
        );
        // The other direction stays open.
        b.write_all(b"reply").await.unwrap();
        a.read_exact(&mut bytes[..5]).await.unwrap();
        assert_eq!(&bytes[..5], b"reply");
        drop(b);
        a.shutdown().unwrap();
    });
}

/// Also while nothing is there. Linux says EAGAIN to such a call.
#[test]
fn nothing_asked_for_is_nothing_read_at_once() {
    run(async {
        let (mut a, mut b) = tcp_pair();
        let (mut c, _d) = UnixStream::pair().unwrap();
        for _ in 0..2 {
            assert_eq!(a.read(&mut []).await.unwrap(), 0);
            assert_eq!(a.split().0.read_vectored(&mut []).await.unwrap(), 0);
            assert_eq!(c.read(&mut []).await.unwrap(), 0);
            // Not ready any more, on either system.
            assert!(soon(a.read(&mut [0; 1])).await.is_none());
            assert!(soon(c.read(&mut [0; 1])).await.is_none());
        }
        b.write_all(b"x").await.unwrap();
        a.read_exact(&mut [0; 1]).await.unwrap();
    });
}

/// The system takes a limited number of buffers in one call. Such a read fills all that it was
/// given, so more can be there.
#[test]
fn a_read_into_more_buffers_than_one_call_takes_leaves_the_rest_readable() {
    run(async {
        let (mut a, mut b) = tcp_pair();
        // Only a stream that has waited trusts a short read.
        assert!(soon(a.read(&mut [0; 1])).await.is_none());
        b.write_all(&[7; 2000]).await.unwrap();
        sleep(Duration::from_millis(20)).await;
        let mut bytes = [0; 2000];
        let mut parts: Vec<_> = bytes.chunks_mut(1).map(IoSliceMut::new).collect();
        let count = a.split().0.read_vectored(&mut parts).await.unwrap();
        assert!(count < 2000, "one call took all buffers");
        let mut rest = vec![0; 2000 - count];
        let read = soon(a.read_exact(&mut rest)).await;
        read.expect("the rest has arrived already").unwrap();
    });
}

/// The rest of a bulk body arrives while its reader works. The reader goes on in the same poll and does
/// not queue again behind all others.
#[test]
fn a_long_short_read_does_not_end_the_turn() {
    let runtime = Builder::new(1).build().unwrap();
    let test = runtime.spawn(async {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut peer = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let socket = listener.accept().unwrap().0;
        let arrived = socket.try_clone().unwrap();
        let mut stream = TcpStream::from_std(socket).unwrap();
        let mut bytes = [0; 4096];
        // Only a stream that has waited trusts a short read.
        assert!(soon(stream.read(&mut bytes)).await.is_none());
        peer.write_all(&[7; 2000]).unwrap();
        sleep(Duration::from_millis(20)).await;
        poll_fn(|context| {
            for _ in 0..2 {
                let read = pin!(stream.read(&mut bytes)).poll(context);
                assert!(matches!(read, Poll::Ready(Ok(2000))), "{read:?}");
                peer.write_all(&[7; 2000]).unwrap();
                // The only worker is here and does not fetch the event. No sleep, because
                // after a millisecond another thread would.
                while !matches!(arrived.peek(&mut [0; 2000]), Ok(2000)) {}
            }
            Poll::Ready(())
        })
        .await;
    });
    runtime.block_on(test).unwrap();
}

/// A dropped read has taken nothing, on either half.
#[test]
fn a_dropped_read_loses_nothing() {
    run(async {
        let (a, mut b) = tcp_pair();
        let (mut read, _write) = a.into_split();
        for turn in 0..50u8 {
            let mut byte = [0];
            let mut reading = Box::pin(read.read(&mut byte));
            poll_fn(|context| {
                assert!(Pin::new(&mut reading).poll(context).is_pending());
                Poll::Ready(())
            })
            .await;
            b.write_all(&[turn]).await.unwrap();
            drop(reading);
            read.read_exact(&mut byte).await.unwrap();
            assert_eq!(byte, [turn]);
        }
    });
}

#[test]
fn poll_traits_drive_streams_and_halves() {
    async fn exchange(read: &mut impl PollRead, write: &mut impl PollWrite) {
        let (mut input, mut output) = (PollState::new(), PollState::new());
        let mut bytes = [0; 8];
        let early =
            poll_fn(|cx| Poll::Ready(read.poll_read(&mut input, cx, &mut bytes).is_pending()));
        assert!(early.await);
        let slices = [IoSlice::new(b"a"), IoSlice::new(b"b")];
        let n = poll_fn(|cx| write.poll_write_vectored(&mut output, cx, &slices)).await;
        assert_eq!(n.unwrap(), 2);
        let n = poll_fn(|cx| read.poll_read(&mut input, cx, &mut bytes)).await;
        assert_eq!(&bytes[..n.unwrap()], b"ab");
        poll_fn(|cx| write.poll_flush(&mut output, cx))
            .await
            .unwrap();
        poll_fn(|cx| write.poll_close_write(&mut output, cx))
            .await
            .unwrap();
        let n = poll_fn(|cx| read.poll_read(&mut input, cx, &mut bytes)).await;
        assert_eq!(n.unwrap(), 0);
        let error = poll_fn(|cx| write.poll_write(&mut output, cx, b"late")).await;
        assert_eq!(error.unwrap_err().kind(), ErrorKind::BrokenPipe);
    }
    run(async {
        let (mut a, mut b) = UnixStream::pair().unwrap();
        exchange(&mut a, &mut b).await;
        let (a, b) = UnixStream::pair().unwrap();
        let (mut read, _keep) = a.into_split();
        let (_open, mut write) = b.into_split();
        exchange(&mut read, &mut write).await;
        let (mut a, mut b) = tcp_pair();
        exchange(&mut a, &mut b).await;
    });
}

#[test]
fn close_write_reaches_every_stream_and_wrapper() {
    // The reader drains earlier data before the end. Repeating the call is safe.
    async fn finish(mut write: impl AsyncWrite, mut read: impl AsyncRead) {
        assert_eq!(write.write(b"end").await.unwrap(), 3);
        write.flush().await.unwrap();
        write.close_write().await.unwrap();
        write.close_write().await.unwrap();
        let mut bytes = [0; 8];
        assert_eq!(read.read(&mut bytes).await.unwrap(), 3);
        assert_eq!(read.read(&mut bytes).await.unwrap(), 0);
        let error = write.write(b"late").await.unwrap_err();
        assert_eq!(error.kind(), ErrorKind::BrokenPipe);
        drop(read);
        write.close_write().await.unwrap();
    }
    run(async {
        let (a, b) = tcp_pair();
        finish(a, b).await;
        let (a, b) = UnixStream::pair().unwrap();
        finish(a, b).await;
        let (a, b) = tcp_pair();
        let (_read, write) = a.into_split();
        finish(write, b).await;
        let (mut a, b) = tcp_pair();
        finish(a.split().1, b).await;
        let (a, b) = UnixStream::pair().unwrap();
        finish(BufReader::with_capacity(8, a).unwrap(), b).await;
    });
}

#[test]
fn buffered_reads_find_lines_and_keep_the_rest() {
    run(async {
        let (a, mut b) = tcp_pair();
        b.write_all(b"first\nsec").await.unwrap();
        let mut lines = BufReader::with_capacity(16, a).unwrap();
        let mut line = Vec::new();
        lines.read_until(b'\n', &mut line, 80).await.unwrap();
        assert_eq!(line, b"first\n");
        // The rest is there, and the next part comes later.
        let later = Spawner::current().unwrap().spawn(async move {
            sleep(Duration::from_millis(10)).await;
            b.write_all(b"ond\nend").await.unwrap();
        });
        line.clear();
        lines.read_until(b'\n', &mut line, 80).await.unwrap();
        assert_eq!(line, b"second\n");
        later.await.unwrap();
        while lines.buffered() != b"end" {
            assert!(!lines.fill_buf().await.unwrap().is_empty());
        }
        let (mut a, rest) = lines.into_parts();
        assert_eq!(rest, b"end");
        assert_eq!(a.read(&mut [0; 4]).await.unwrap(), 0);
    });
}

/// More than one read of the largest size is there with a single event, so a read that fills
/// its space must not count as the last one.
#[test]
fn appending_reads_take_everything_and_allocate_nothing_before() {
    const TOTAL: usize = 100_000;
    run(async {
        let (mut a, mut b) = tcp_pair();
        let mut bytes = Vec::new();
        assert_eq!(a.read_append(&mut bytes, 0).await.unwrap(), 0);
        assert!(soon(a.read_append(&mut bytes, TOTAL)).await.is_none());
        assert_eq!(bytes.capacity(), 0);
        b.write_all(&vec![7; TOTAL]).await.unwrap();
        // All of it has arrived before the first read, and nothing follows, not even the end.
        sleep(Duration::from_millis(20)).await;
        while bytes.len() < TOTAL {
            a.read_append(&mut bytes, usize::MAX).await.unwrap();
        }
        assert!(bytes.len() == TOTAL && bytes.iter().all(|&byte| byte == 7));
        // The limit is kept, and what is behind it stays there.
        let (mut a, mut b) = UnixStream::pair().unwrap();
        b.write_all(b"abcdef").await.unwrap();
        let mut bytes = Vec::new();
        assert_eq!(a.read_append(&mut bytes, 4).await.unwrap(), 4);
        assert_eq!(a.read_append(&mut bytes, 4).await.unwrap(), 2);
        assert_eq!(bytes, b"abcdef");
    });
}

#[test]
fn a_copy_runs_between_the_halves_of_two_streams() {
    const TOTAL: usize = 300_000;
    run(async {
        let spawner = Spawner::current().unwrap();
        let (client, server) = tcp_pair();
        let (mut read, mut write) = client.into_split();
        let (mut peer_read, mut peer_write) = server.into_split();
        let echo = spawner.spawn(async move {
            let pool = BufferPool::new(1, 4096).unwrap();
            let mut copy = CopyState::new(pool.acquire().await).unwrap();
            copy.run(&mut peer_read, &mut peer_write).await.unwrap()
        });
        let sender = spawner.spawn(async move {
            write.write_all(&vec![3; TOTAL]).await.unwrap();
        });
        let mut bytes = Vec::new();
        while read.read_append(&mut bytes, 1000).await.unwrap() > 0 {}
        assert!(bytes.len() == TOTAL && bytes.iter().all(|&byte| byte == 3));
        sender.await.unwrap();
        assert_eq!(echo.await.unwrap(), TOTAL as u64);
    });
}
