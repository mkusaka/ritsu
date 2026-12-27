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
