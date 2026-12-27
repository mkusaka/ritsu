//! The poll forms that hyper uses through `ritsu-compat`.
mod common;
use common::*;
use ritsu::{
    future::{join, try_join},
    io::{PollRead, PollState, PollWrite},
};
use ritsu_tls::{Acceptor, Connector, TlsStream, Transport};
use std::{
    future::poll_fn,
    io,
    sync::Arc,
    task::{Context, Poll, Waker},
};

async fn secure<S: Transport>(a: S, b: S) -> (TlsStream<S>, TlsStream<S>) {
    let ca = Authority::new();
    let connector = Connector::new(Arc::new(ca.client()));
    let acceptor = Acceptor::new(Arc::new(ca.server("localhost")));
    try_join(connector.connect(name("localhost"), a), acceptor.accept(b))
        .await
        .unwrap()
}

/// Write until the peer has to read first. Returns the accepted length.
async fn fill(stream: &mut TlsStream<Pipe>, state: &mut PollState, piece: &[u8]) -> usize {
    let mut sent = 0;
    // A used up budget would be pending as well.
    ritsu::coop::unconstrained(poll_fn(|cx| {
        while let Poll::Ready(count) = stream.poll_write(state, cx, piece) {
            sent += count.unwrap();
        }
        Poll::Ready(())
    }))
    .await;
    sent
}

#[test]
fn a_full_write_blocks_no_read_and_accepts_nothing() {
    run(async {
        let (a, b) = pipe(8192, SMOOTH, SMOOTH);
        let (mut a, mut b) = secure(a, b).await;
        let mut state = PollState::new();
        let sent = fill(&mut a, &mut state, &[1; 16 * 1024]).await;
        assert!(sent > 0);

        // The peer answers although it has read nothing.
        b.write_all(b"answer").await.unwrap();
        let mut answer = [0; 16];
        let count = poll_fn(|cx| a.poll_read(&mut state, cx, &mut answer))
            .await
            .unwrap();
        assert_eq!(&answer[..count], b"answer");

        // Other bytes may follow the refused ones, because none was accepted.
        let write = async {
            let mut rest = &[2; 100][..];
            while !rest.is_empty() {
                let count = poll_fn(|cx| a.poll_write(&mut state, cx, rest)).await?;
                rest = &rest[count..];
            }
            poll_fn(|cx| a.poll_close_write(&mut state, cx)).await
        };
        let read = async {
            let mut received = Vec::<u8>::new();
            let mut piece = vec![0; 16 * 1024];
            loop {
                match b.read(&mut piece).await? {
                    0 => return Ok::<_, io::Error>(received),
                    count => received.extend(&piece[..count]),
                }
            }
        };
        let ((), received) = try_join(write, read).await.unwrap();
        assert_eq!(received.len(), sent + 100);
        assert!(received[..sent].iter().all(|byte| *byte == 1));
        assert!(received[sent..].iter().all(|byte| *byte == 2));
    });
}

/// One poll, which must not wait.
async fn read_now(
    stream: &mut TlsStream<impl Transport<Reader = impl PollRead + 'static>>,
    state: &mut PollState,
    dst: &mut [u8],
) -> Poll<io::Result<usize>> {
    ritsu::coop::unconstrained(poll_fn(|cx| Poll::Ready(stream.poll_read(state, cx, dst)))).await
}

#[test]
fn a_small_record_arrives_at_once_and_ready_ones_together() {
    run(async {
        let (a, b) = pipe(1 << 20, SMOOTH, SMOOTH);
        let (mut a, mut b) = secure(a, b).await;
        let mut state = PollState::new();
        let mut piece = vec![0; 256 * 1024];
        // Take the session tickets first.
        assert!(read_now(&mut a, &mut state, &mut piece).await.is_pending());

        b.write_all(b"x").await.unwrap();
        b.flush().await.unwrap();
        let read = read_now(&mut a, &mut state, &mut piece).await;
        assert!(matches!(read, Poll::Ready(Ok(1))), "{read:?}");
        assert!(read_now(&mut a, &mut state, &mut piece).await.is_pending());

        // Several records, more than one read of the inner stream returns.
        let data = pattern(100_000);
        b.write_all(&data).await.unwrap();
        b.flush().await.unwrap();
        let read = read_now(&mut a, &mut state, &mut piece).await;
        assert!(matches!(read, Poll::Ready(Ok(100_000))), "{read:?}");
        assert!(piece[..100_000] == data);

        // Never more than fits, and the rest stays.
        b.write_all(&data).await.unwrap();
        b.flush().await.unwrap();
        let read = read_now(&mut a, &mut state, &mut piece[..70_000]).await;
        assert!(matches!(read, Poll::Ready(Ok(70_000))), "{read:?}");
        let read = read_now(&mut a, &mut state, &mut piece[70_000..]).await;
        assert!(matches!(read, Poll::Ready(Ok(30_000))), "{read:?}");
        assert!(piece[..100_000] == data);
    });
}

/// The budget of a task ends a long read, with what it has.
#[test]
fn a_read_stays_within_the_budget() {
    run(async {
        let (a, b) = pipe(16 << 20, SMOOTH, SMOOTH);
        let (mut a, mut b) = secure(a, b).await;
        let data = pattern(8 << 20);
        b.write_all(&data).await.unwrap();
        b.flush().await.unwrap();
        let mut state = PollState::new();
        let mut piece = vec![0; data.len()];
        let count = poll_fn(|cx| a.poll_read(&mut state, cx, &mut piece))
            .await
            .unwrap();
        assert!(0 < count && count < data.len() / 2, "{count}");
        assert!(piece[..count] == data[..count]);
    });
}

/// Fails once after its input, like a socket that was reset, then ends.
struct Reset<R>(R, bool);
impl<R: PollRead> PollRead for Reset<R> {
    fn poll_read(
        &mut self,
        state: &mut PollState,
        cx: &mut Context<'_>,
        dst: &mut [u8],
    ) -> Poll<io::Result<usize>> {
        match self.0.poll_read(state, cx, dst) {
            Poll::Ready(Ok(0)) if !std::mem::replace(&mut self.1, true) => {
                Poll::Ready(Err(io::ErrorKind::ConnectionReset.into()))
            }
            result => result,
        }
    }
}
impl<R: PollRead> ritsu::io::AsyncRead for Reset<R> {
    async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
        let mut state = PollState::new();
        poll_fn(|cx| self.poll_read(&mut state, cx, dst)).await
    }
}

#[test]
fn an_inner_error_after_plaintext_is_kept_for_the_next_read() {
    run(async {
        for polled in [true, false] {
            let (a, b) = pipe(8192, SMOOTH, SMOOTH);
            let (reader, writer) = a.into_halves();
            let ca = Authority::new();
            let (client, server) = (Arc::new(ca.client()), Arc::new(ca.server("localhost")));
            let halves = (Reset(reader, false), writer);
            let (connector, acceptor) = (Connector::new(client), Acceptor::new(server));
            let connect = connector.connect(name("localhost"), halves);
            let (mut a, mut b) = try_join(connect, acceptor.accept(b)).await.unwrap();
            b.write_all(b"last").await.unwrap();
            b.flush().await.unwrap();
            drop(b);
            let mut state = PollState::new();
            let mut piece = [0; 64];
            let read = read_now(&mut a, &mut state, &mut piece).await;
            assert!(matches!(read, Poll::Ready(Ok(4))), "{read:?}");
            assert_eq!(&piece[..4], b"last");
            // Both kinds of reads have to report it, and only once.
            let error = if polled {
                poll_fn(|cx| a.poll_read(&mut state, cx, &mut piece)).await
            } else {
                a.read(&mut piece).await
            };
            assert_eq!(error.unwrap_err().kind(), io::ErrorKind::ConnectionReset);
            let end = a.read(&mut piece).await.unwrap_err();
            assert_eq!(end.kind(), io::ErrorKind::UnexpectedEof);
        }
    });
}

#[test]
fn an_end_without_close_notify_is_an_error() {
    run(async {
        for clean in [true, false] {
            let (a, b) = sockets().await;
            let (mut a, mut b) = secure(a, b).await;
            b.write_all(b"last").await.unwrap();
            if clean {
                b.shutdown().await.unwrap();
            } else {
                b.flush().await.unwrap();
            }
            drop(b);
            let mut state = PollState::new();
            let mut piece = [0; 16];
            let count = poll_fn(|cx| a.poll_read(&mut state, cx, &mut piece))
                .await
                .unwrap();
            assert_eq!(&piece[..count], b"last");
            let end = poll_fn(|cx| a.poll_read(&mut state, cx, &mut piece)).await;
            match end {
                Ok(0) => assert!(clean),
                Err(e) => {
                    assert!(!clean, "{e}");
                    assert_eq!(e.kind(), io::ErrorKind::UnexpectedEof);
                }
                other => panic!("{other:?}"),
            }
        }
    });
}

#[test]
fn large_bodies_cross_in_one_task() {
    run(async {
        let data = pattern(4 << 20);
        let (a, b) = sockets().await;
        let (a, b) = secure(a, b).await;
        exchange_both(a, b, &data).await;
    });
}

#[test]
fn single_bytes_and_hesitation_lose_nothing() {
    run(async {
        for script in [SMOOTH, HOSTILE] {
            let (a, b) = pipe(100, script, HOSTILE);
            let (a, b) = secure(a, b).await;
            exchange_both(a, b, &pattern(20_000)).await;
        }
    });
}

async fn exchange_both<S: Transport>(mut a: TlsStream<S>, mut b: TlsStream<S>, data: &[u8])
where
    S::Reader: PollRead,
{
    let (one, two) = join(exchange(&mut a, data), exchange(&mut b, data)).await;
    assert!(one.unwrap() == data && two.unwrap() == data);
}

/// Send and receive with one state in one poll function, like hyper.
async fn exchange<S: Transport>(stream: &mut TlsStream<S>, data: &[u8]) -> io::Result<Vec<u8>>
where
    S::Reader: PollRead,
{
    let mut state = PollState::new();
    let mut sent = 0;
    let mut received = Vec::new();
    let mut piece = vec![0; 16 * 1024];
    let mut closed = false;
    poll_fn(|cx| {
        while sent < data.len() {
            match stream.poll_write(&mut state, cx, &data[sent..]) {
                Poll::Ready(count) => sent += count?,
                Poll::Pending => break,
            }
        }
        if sent == data.len() && !closed {
            closed = stream.poll_close_write(&mut state, cx)?.is_ready();
        }
        loop {
            match stream.poll_read(&mut state, cx, &mut piece) {
                Poll::Ready(Ok(0)) if closed => return Poll::Ready(Ok(())),
                Poll::Ready(Ok(0)) => return Poll::Pending,
                Poll::Ready(count) => received.extend(&piece[..count?]),
                Poll::Pending => return Poll::Pending,
            }
        }
    })
    .await
    .map(|()| received)
}

#[test]
fn an_idle_read_keeps_its_wait_in_the_state() {
    run(async {
        let (a, b) = sockets().await;
        let (mut a, _b) = secure(a, b).await;
        let mut state = PollState::new();
        let mut piece = [0; 16];
        let mut cx = Context::from_waker(Waker::noop());
        // Tickets may arrive first. They are not plaintext.
        assert!(a.poll_read(&mut state, &mut cx, &mut piece).is_pending());
        assert!(format!("{state:?}").contains("read_pending: true"));
    });
}
