//! Futures are dropped after a chosen number of polls. The pipe moves one
//! byte per call, and its writes suspend after moving it, so a dropped inner
//! write would lose the length of a prefix that the peer already has.
mod common;
use common::*;
use ritsu::{
    coop::yield_now,
    future::{join, try_join},
    io::{PollRead, PollState, Transfer},
};
use ritsu_tls::{rustls, Accepting, Acceptor, Connector, TlsStream, Transport};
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
fn every_flush_and_close_write_cut_resumes_the_same_transfer() {
    run(async {
        let setup = Setup::new();
        let script = Script {
            chunk: 16,
            ..HOSTILE
        };
        for close in [false, true] {
            let mut finished = false;
            let mut expected_wire = None;
            for polls in 1..80 {
                let (mut client, mut server) = setup.pair(script, SMOOTH).await;
                let wire = client.get_ref().outgoing();
                let flushes = wire.flushes();
                let data = pattern(83);
                assert_eq!(client.write(&data).await.unwrap(), data.len());
                let result = if close {
                    let result = cut(polls, client.close_write()).await.transpose().unwrap();
                    let error = client.write(b"too late").await.unwrap_err();
                    assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
                    client.close_write().await.unwrap();
                    assert!(wire.is_closed());
                    result
                } else {
                    let result = cut(polls, client.flush()).await.transpose().unwrap();
                    client.flush().await.unwrap();
                    assert!(!wire.is_closed());
                    result
                };
                assert_eq!(wire.flushes(), flushes + 1, "close={close}, cut={polls}");
                let bytes = wire.buffered();
                assert_eq!(*expected_wire.get_or_insert(bytes), bytes);
                let mut received = vec![0; data.len()];
                server.read_exact(&mut received).await.unwrap();
                assert_eq!(received, data);
                if !close {
                    assert_eq!(wire.buffered(), 0);
                    client.shutdown().await.unwrap();
                }
                assert_eq!(server.read(&mut [0]).await.unwrap(), 0);
                assert_eq!(wire.buffered(), 0);
                if result.is_some() {
                    assert!(polls > 4);
                    finished = true;
                    break;
                }
            }
            assert!(finished, "the cuts must reach completion, close={close}");
        }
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
fn dropped_refills_preserve_fragments_coalesced_records_and_eof() {
    run(async {
        let ca = Authority::new();
        let acceptor = Acceptor::new(Arc::new(ca.server("localhost")));
        for version in [
            &rustls::version::TLS13,
            #[cfg(feature = "tls12")]
            &rustls::version::TLS12,
        ] {
            let config = rustls::ClientConfig::builder_with_provider(ritsu_tls::crypto_provider())
                .with_protocol_versions(&[version])
                .unwrap()
                .with_root_certificates(ca.roots())
                .with_no_client_auth();
            let connector = Connector::new(Arc::new(config));
            for chunk in [37, 257, usize::MAX] {
                for clean in [false, true] {
                    let script = Script {
                        chunk,
                        hesitate: true,
                        ..SMOOTH
                    };
                    let (a, b) = pipe(128 * 1024, SMOOTH, script);
                    let wire = a.outgoing();
                    let (mut client, mut server) =
                        try_join(connector.connect(name("localhost"), a), acceptor.accept(b))
                            .await
                            .unwrap();
                    let mut expected = Vec::new();
                    let mut received = Vec::new();
                    let mut drops = 0;
                    for round in 0..3 {
                        // Poll reads can hide a later wait behind a ready prefix.
                        // Force a visible cancellation with no input each round.
                        assert!(cut(1, server.read(&mut [0])).await.is_none());
                        drops += 1;
                        // Queue separate records before reading any of them.
                        for size in [125 + round, 16384, 17] {
                            let data = pattern(size);
                            client.write_all(&data).await.unwrap();
                            expected.extend_from_slice(&data);
                        }
                        client.flush().await.unwrap();
                        let before = wire.reads();
                        let bytes = wire.buffered();
                        let mut buf = [0; 811];
                        while received.len() < expected.len() {
                            // Drop every Pending read and alternate interfaces on retry.
                            let result = if drops % 2 == 0 {
                                cut(1, server.read(&mut buf)).await
                            } else {
                                let mut state = PollState::new();
                                cut(1, poll_fn(|cx| server.poll_read(&mut state, cx, &mut buf)))
                                    .await
                            };
                            match result {
                                None => drops += 1,
                                Some(Ok(0)) => panic!("early EOF"),
                                Some(n) => received.extend_from_slice(&buf[..n.unwrap()]),
                            }
                        }
                        assert_eq!(received, expected);
                        assert_eq!(wire.buffered(), 0);
                        if round > 0 {
                            assert_eq!(wire.reads() - before, bytes.div_ceil(chunk));
                        }
                    }
                    assert!(drops >= 3);
                    if chunk != usize::MAX {
                        assert!(drops > 100, "only {drops} drops");
                    }
                    if clean {
                        client.shutdown().await.unwrap();
                    }
                    drop(client);
                    loop {
                        if let Some(end) = cut(1, server.read(&mut [0])).await {
                            if clean {
                                assert_eq!(end.unwrap(), 0);
                            } else {
                                assert_eq!(end.unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
                            }
                            break;
                        }
                    }
                }
            }
        }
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

#[test]
fn dropping_each_handshake_poll_releases_both_directions() {
    run(async {
        let ca = Authority::new();
        let connector = Connector::new(Arc::new(ca.client()));
        let config = Arc::new(ca.server("localhost"));
        let script = Script {
            chunk: 256,
            ..HOSTILE
        };
        for server_cut in [false, true] {
            let mut finished = false;
            for polls in 1..128 {
                let (a, b) = pipe(4096, script, script);
                let cut_wire = if server_cut {
                    b.outgoing()
                } else {
                    a.outgoing()
                };
                let connect = connector.connect(name("localhost"), a);
                let accept = async { Accepting::read(b).await?.accept(config.clone()).await };
                // Observe disposal as soon as the selected future is dropped.
                // Keep any completed peer alive until both sides are accounted for.
                let completed = if server_cut {
                    let cancelled = async {
                        let out = cut(polls, accept).await;
                        assert_eq!(cut_wire.is_closed(), out.is_none());
                        out
                    };
                    let (server, client) = join(cancelled, connect).await;
                    server.is_some_and(|result| {
                        result.unwrap();
                        client.unwrap();
                        true
                    })
                } else {
                    let cancelled = async {
                        let out = cut(polls, connect).await;
                        assert_eq!(cut_wire.is_closed(), out.is_none());
                        out
                    };
                    let (client, server) = join(cancelled, accept).await;
                    client.is_some_and(|result| {
                        result.unwrap();
                        server.unwrap();
                        true
                    })
                };
                if completed {
                    assert!(polls > 2);
                    finished = true;
                    break;
                }
            }
            assert!(
                finished,
                "the cuts must reach both outcomes, server={server_cut}"
            );
        }
    });
}

fn assert_send<T: Send>(value: T) -> T {
    value
}

#[test]
fn futures_can_move_between_workers() {
    fn generic<S: Transport>(mut stream: TlsStream<S>) {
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
