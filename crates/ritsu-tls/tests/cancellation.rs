//! Futures are dropped after a chosen number of polls. The pipe moves one
//! byte per call, and its writes suspend after moving it, so a dropped inner
//! write would lose the length of a prefix that the peer already has.
mod common;
use common::*;
use ritsu::{
    coop::yield_now,
    future::{join, try_join},
    io::{AsyncRead, AsyncWrite, Transfer},
};
use ritsu_tls::{Acceptor, Connector, TlsStream};
use std::{
    cell::Cell,
    future::{poll_fn, Future},
    io,
    pin::pin,
    sync::Arc,
    task::Poll,
};

/// Drop the future if it is still pending after this many polls. Let the peer
/// run before returning.
async fn cut<T>(polls: usize, future: impl Future<Output = T>) -> Option<T> {
    let result = {
        let mut future = pin!(future);
        let mut left = polls;
        poll_fn(move |cx| {
            if left == 0 {
                return Poll::Ready(None);
            }
            left -= 1;
            match future.as_mut().poll(cx) {
                Poll::Ready(value) => Poll::Ready(Some(value)),
                Poll::Pending if left == 0 => Poll::Ready(None),
                Poll::Pending => Poll::Pending,
            }
        })
        .await
    };
    if result.is_none() {
        yield_now().await;
    }
    result
}

struct Setup {
    connector: Connector,
    acceptor: Acceptor,
}

impl Setup {
    fn new() -> Self {
        let ca = Authority::new();
        Self {
            connector: Connector::new(Arc::new(ca.client())),
            acceptor: Acceptor::new(Arc::new(ca.server("localhost"))),
        }
    }

    async fn pair(&self, left: Script, right: Script) -> (TlsStream<Pipe>, TlsStream<Pipe>) {
        let (a, b) = pipe(4096, left, right);
        try_join(
            self.connector.connect(name("localhost"), a),
            self.acceptor.accept(b),
        )
        .await
        .unwrap()
    }
}

#[test]
fn every_operation_can_be_dropped_after_every_poll() {
    run(async {
        let setup = Setup::new();
        for polls in 1..=6 {
            let (mut client, mut server) = setup.pair(HOSTILE, HOSTILE).await;
            let sent = pattern(3_000);
            let mut received = vec![0; sent.len()];
            let drops = Cell::new(0);
            let send = async {
                for part in sent.chunks(700) {
                    let mut transfer = Transfer::new(part);
                    while cut(polls, transfer.write_all(&mut client))
                        .await
                        .transpose()?
                        .is_none()
                    {
                        drops.set(drops.get() + 1);
                    }
                }
                while cut(polls, client.shutdown()).await.transpose()?.is_none() {
                    drops.set(drops.get() + 1);
                }
                Ok(())
            };
            let receive = async {
                let mut transfer = Transfer::new(&mut received[..]);
                while cut(polls, transfer.read_exact(&mut server))
                    .await
                    .transpose()?
                    .is_none()
                {
                    drops.set(drops.get() + 1);
                }
                let mut byte = [0];
                loop {
                    if let Some(count) = cut(polls, server.read(&mut byte)).await.transpose()? {
                        assert_eq!(count, 0);
                        return io::Result::Ok(());
                    }
                }
            };
            try_join(send, receive).await.unwrap();
            assert!(received == sent, "after {polls} polls");
            assert!(drops.get() > 100, "only {} drops", drops.get());
        }
    });
}

#[test]
fn a_dropped_write_accepts_nothing_at_any_cut() {
    run(async {
        let setup = Setup::new();
        let mut completed = false;
        for polls in 1..400 {
            let (mut client, mut server) = setup.pair(HOSTILE, SMOOTH).await;
            // Leave a pending batch so that the next write has to wait.
            assert_eq!(client.write(&[b'a'; 100]).await.unwrap(), 100);
            let mut received = Vec::<u8>::new();
            let send = async {
                let cut = cut(polls, client.write(b"dropped")).await;
                let finished = cut.transpose().unwrap().is_some();
                client.write_all(b"kept").await.unwrap();
                client.shutdown().await.unwrap();
                finished
            };
            let receive = async {
                let mut chunk = [0; 64];
                loop {
                    let count = server.read(&mut chunk).await.unwrap();
                    if count == 0 {
                        break;
                    }
                    received.extend(&chunk[..count]);
                }
            };
            let (finished, ()) = join(send, receive).await;
            let mut expected = vec![b'a'; 100];
            if finished {
                expected.extend(b"dropped");
            }
            expected.extend(b"kept");
            assert_eq!(received, expected, "after {polls} polls");
            if finished {
                completed = true;
                break;
            }
        }
        assert!(completed, "the cuts must cover the whole write");
    });
}

#[test]
fn one_dropped_read_at_any_cut_loses_nothing() {
    run(async {
        let setup = Setup::new();
        let sent = pattern(300);
        let mut completed = false;
        for polls in 1..2_000 {
            let (mut client, mut server) = setup.pair(SMOOTH, HOSTILE).await;
            client.write_all(&sent).await.unwrap();
            client.flush().await.unwrap();
            let mut received = vec![0; sent.len()];
            let mut transfer = Transfer::new(&mut received[..]);
            let result = cut(polls, transfer.read_exact(&mut server)).await;
            if result.transpose().unwrap().is_some() {
                completed = true;
            } else {
                transfer.read_exact(&mut server).await.unwrap();
            }
            assert!(received == sent, "after {polls} polls");
            if completed {
                break;
            }
        }
        assert!(completed, "the cuts must cover the whole read");
    });
}

#[test]
fn reads_and_writes_alternate_across_cuts() {
    run(async {
        let setup = Setup::new();
        let (mut client, mut server) = setup.pair(HOSTILE, HOSTILE).await;
        let echo = async {
            let mut chunk = [0; 97];
            loop {
                let count = server.read(&mut chunk).await?;
                if count == 0 {
                    return server.shutdown().await;
                }
                server.write_all(&chunk[..count]).await?;
            }
        };
        let sent = pattern(2_000);
        let drive = async {
            let (mut accepted, mut received) = (0, Vec::<u8>::new());
            let mut chunk = [0; 61];
            let mut polls = 0;
            while received.len() < sent.len() {
                polls = polls % 7 + 1;
                if accepted < sent.len() {
                    let end = sent.len().min(accepted + 53);
                    let write = client.write(&sent[accepted..end]);
                    accepted += cut(polls, write).await.transpose()?.unwrap_or(0);
                }
                let read = client.read(&mut chunk);
                let count = cut(polls, read).await.transpose()?.unwrap_or(0);
                received.extend(&chunk[..count]);
            }
            assert!(received == sent);
            client.shutdown().await?;
            assert_eq!(client.read(&mut chunk).await?, 0);
            io::Result::Ok(())
        };
        try_join(echo, drive).await.unwrap();
    });
}

#[test]
fn a_dropped_handshake_closes_the_stream() {
    run(async {
        let setup = Setup::new();
        let mut completed = false;
        // The step keeps the number of handshakes small.
        for polls in (1..100_000).step_by(499) {
            let (a, b) = pipe(4096, HOSTILE, SMOOTH);
            let connect = async {
                cut(polls, setup.connector.connect(name("localhost"), a))
                    .await
                    .transpose()
                    .unwrap()
                    .is_some()
            };
            let accept = async {
                match setup.acceptor.accept(b).await {
                    // The peer is gone, so this must not wait.
                    Ok(mut stream) => stream.read(&mut [0; 8]).await.is_err(),
                    Err(_) => true,
                }
            };
            let (connected, closed) = join(connect, accept).await;
            assert!(closed);
            if connected {
                completed = true;
                break;
            }
        }
        assert!(completed);
    });
}

fn assert_send<T: Send>(value: T) -> T {
    value
}

#[test]
fn futures_can_move_between_workers() {
    fn generic<S: AsyncRead + AsyncWrite + 'static>(mut stream: TlsStream<S>) {
        drop(assert_send(stream.read(&mut [0])));
        drop(assert_send(stream.write(&[0])));
        drop(assert_send(stream.shutdown()));
        drop(assert_send(stream));
    }
    run(async {
        let (client, _server) = Setup::new().pair(SMOOTH, SMOOTH).await;
        generic(client);
    });
}
