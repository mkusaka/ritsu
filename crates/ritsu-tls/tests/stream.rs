mod common;
use common::*;
use ritsu::{future::try_join, io::Transfer};
use ritsu_tls::{Acceptor, Connector, TlsStream};
use std::{io, sync::Arc};

async fn pair(left: Script, right: Script) -> io::Result<(TlsStream<Pipe>, TlsStream<Pipe>)> {
    let ca = Authority::new();
    let (a, b) = pipe(4096, left, right);
    let connector = Connector::new(Arc::new(ca.client()));
    let acceptor = Acceptor::new(Arc::new(ca.server("localhost")));
    try_join(connector.connect(name("localhost"), a), acceptor.accept(b)).await
}

#[test]
fn application_bytes_do_not_reach_the_wire_in_clear() {
    run(async {
        let (mut client, mut server) = pair(SMOOTH, SMOOTH).await.unwrap();
        server.flush().await.unwrap();
        let (mut reader, _writer) = server.into_inner().unwrap();
        let marker = b"application bytes visible only after decryption";
        client.write_all(marker).await.unwrap();
        client.flush().await.unwrap();
        let mut wire = vec![0; client.get_ref().outgoing().buffered()];
        Transfer::new(&mut wire[..])
            .read_exact(&mut reader)
            .await
            .unwrap();
        assert!(wire.len() > marker.len());
        assert!(!wire.windows(marker.len()).any(|part| part == marker));
    });
}

#[test]
fn single_byte_progress_completes_handshake_transfer_and_shutdown() {
    run(async {
        let (mut client, mut server) = pair(HOSTILE, HOSTILE).await.unwrap();
        // Pipe::flush suspends. Both ClientHello and the final flight must finish it.
        assert!(client.get_ref().outgoing().flushes() >= 2);
        let sent = pattern(20_000);
        let mut received = vec![0; sent.len()];
        let send = async {
            client.write_all(&sent).await?;
            client.shutdown().await
        };
        let receive = async {
            server.read_exact(&mut received).await?;
            assert_eq!(server.read(&mut [0; 8]).await?, 0);
            assert_eq!(server.read(&mut [0; 8]).await?, 0);
            Ok(())
        };
        try_join(send, receive).await.unwrap();
        assert!(received == sent);
    });
}

#[test]
fn write_returns_before_a_blocked_peer_and_flush_drains() {
    run(async {
        let (mut client, mut server) = pair(SMOOTH, SMOOTH).await.unwrap();
        let tap = client.get_ref().outgoing();
        let sent = pattern(1 << 20);
        // More than the pipe holds, yet accepted without a reader. Memory
        // stays bounded because only a batch is accepted.
        let first = client.write(&sent).await.unwrap();
        assert!(first > 4096 && first <= 64 * 1024, "{first}");
        assert_eq!(tap.buffered(), 4096);
        // No second batch may start before the first is sent.
        let blocked = ritsu::time::timeout(
            std::time::Duration::from_millis(1),
            client.write(&sent[first..]),
        );
        assert!(blocked.await.is_err());

        let mut received = vec![0; first];
        try_join(client.flush(), server.read_exact(&mut received))
            .await
            .unwrap();
        assert!(received == sent[..first]);
    });
}

#[test]
fn a_read_sends_the_rest_of_an_unflushed_request() {
    run(async {
        let (mut client, mut server) = pair(SMOOTH, SMOOTH).await.unwrap();
        let request = pattern(50_000);
        let mut answer = [0; 2];
        let ask = async {
            client.write_all(&request).await?;
            client.read_exact(&mut answer).await
        };
        let mut received = vec![0; request.len()];
        let reply = async {
            server.read_exact(&mut received).await?;
            server.write_all(b"ok").await
        };
        try_join(ask, reply).await.unwrap();
        assert_eq!(&answer, b"ok");
        assert!(received == request);
    });
}

#[test]
fn a_read_served_from_the_buffer_still_advances_the_last_write() {
    run(async {
        let (mut client, mut server) = pair(SMOOTH, SMOOTH).await.unwrap();
        let tap = client.get_ref().outgoing();
        server.write_all(b"ab").await.unwrap();
        let mut byte = [0];
        client.read_exact(&mut byte).await.unwrap();
        let request = pattern(50_000);
        assert_eq!(client.write(&request).await.unwrap(), request.len());
        assert_eq!(tap.buffered(), 4096);
        tap.resize(usize::MAX);
        client.read_exact(&mut byte).await.unwrap();
        assert_eq!(&byte, b"b");
        assert!(tap.buffered() > request.len());
        let mut received = vec![0; request.len()];
        server.read_exact(&mut received).await.unwrap();
        assert!(received == request);
    });
}

#[test]
fn eof_without_close_notify_is_an_error_after_the_plaintext() {
    run(async {
        let (mut client, mut server) = pair(SMOOTH, SMOOTH).await.unwrap();
        client.write_all(b"half").await.unwrap();
        client.flush().await.unwrap();
        drop(client);
        let mut received = [0; 8];
        let mut transfer = Transfer::new(&mut received[..]);
        let error = transfer.read_exact(&mut server).await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
        assert_eq!(transfer.position(), 4);
        // It never turns into a clean end.
        let error = server.read(&mut [0; 8]).await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
    });
}

#[test]
fn a_failed_send_is_permanent_but_received_data_stays_readable() {
    run(async {
        let (mut client, mut server) = pair(SMOOTH, SMOOTH).await.unwrap();
        server.write_all(b"last words").await.unwrap();
        server.flush().await.unwrap();
        client.get_ref().outgoing().sever();
        // Not hidden behind a success, and still told in full.
        let error = client.write(b"x").await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        let mut received = [0; 10];
        client.read_exact(&mut received).await.unwrap();
        assert_eq!(&received, b"last words");
        for _ in 0..2 {
            let error = client.write(b"y").await.unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
            let error = client.flush().await.unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
            // Waiting for an answer to a lost request would never end.
            let error = client.read(&mut received).await.unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        }
    });
}

#[test]
fn a_reader_sends_the_alert_without_a_writer_poll() {
    run(async {
        let (client, mut server) = pair(SMOOTH, SMOOTH).await.unwrap();
        let outgoing = client.get_ref().outgoing();
        let (mut reader, _idle) = client.into_split();
        server.write_all(b"bad").await.unwrap();
        server.get_ref().outgoing().corrupt();
        assert_eq!(outgoing.buffered(), 0);
        let error = reader.read(&mut [0]).await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(outgoing.buffered() > 0);
        let alert = server.read(&mut [0]).await.unwrap_err();
        assert!(alert.to_string().contains("BadRecordMac"), "{alert}");
    });
}

#[test]
fn a_reader_finishes_a_cancelled_writers_close() {
    run(async {
        let (client, mut server) = pair(SMOOTH, SMOOTH).await.unwrap();
        let tap = client.get_ref().outgoing();
        let (mut reader, mut writer) = client.into_split();
        writer.write_all(b"x").await.unwrap();
        assert!(tap.buffered() > 0, "first batch needed a reader poll");
        server.read_exact(&mut [0]).await.unwrap();
        tap.resize(0);
        {
            let mut close = std::pin::pin!(writer.shutdown());
            std::future::poll_fn(|cx| {
                assert!(std::future::Future::poll(close.as_mut(), cx).is_pending());
                std::task::Poll::Ready(())
            })
            .await;
        }
        tap.resize(4096);
        server.write_all(b"y").await.unwrap();
        reader.read_exact(&mut [0]).await.unwrap();
        assert!(tap.buffered() > 0, "read skipped a suspended close");
        assert_eq!(server.read(&mut [0]).await.unwrap(), 0);
    });
}

#[test]
fn a_corrupt_record_fails_both_peers() {
    run(async {
        let (mut client, mut server) = pair(SMOOTH, SMOOTH).await.unwrap();
        client.write_all(b"good").await.unwrap();
        client.flush().await.unwrap();
        client.write_all(b"bad").await.unwrap();
        client.flush().await.unwrap();
        client.get_ref().outgoing().corrupt();
        let mut good = [0; 4];
        server.read_exact(&mut good).await.unwrap();
        assert_eq!(&good, b"good");
        for _ in 0..2 {
            let error = server.read(&mut good).await.unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidData);
            assert!(error.get_ref().unwrap().is::<rustls::Error>());
        }
        assert!(server.write(b"x").await.is_err());
        // The alert reached the other side.
        let error = client.read(&mut good).await.unwrap_err();
        assert!(error.to_string().contains("BadRecordMac"), "{error}");
    });
}

#[test]
fn shutdown_ends_only_one_direction() {
    run(async {
        let (mut client, mut server) = pair(SMOOTH, SMOOTH).await.unwrap();
        let tap = client.get_ref().outgoing();
        client.shutdown().await.unwrap();
        let once = tap.buffered();
        assert!(once > 0);
        client.shutdown().await.unwrap();
        assert_eq!(tap.buffered(), once);
        let error = client.write(b"x").await.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        assert_eq!(server.read(&mut [0; 8]).await.unwrap(), 0);
        let sent = pattern(100_000);
        let mut received = vec![0; sent.len()];
        let send = async {
            server.write_all(&sent).await?;
            server.shutdown().await
        };
        let receive = async {
            client.read_exact(&mut received).await?;
            assert_eq!(client.read(&mut [0; 8]).await?, 0);
            Ok(())
        };
        try_join(send, receive).await.unwrap();
        assert!(received == sent);
    });
}

#[test]
fn generic_writers_reach_the_tls_flush_and_shutdown() {
    async fn finish(writer: &mut impl ritsu::io::AsyncWrite) -> io::Result<()> {
        writer.flush().await?;
        writer.close_write().await
    }
    run(async {
        let (mut client, mut server) = pair(SMOOTH, SMOOTH).await.unwrap();
        let sent = pattern(1 << 16);
        // The pipe holds only a part, so records stay behind in the stream.
        let count = client.write(&sent).await.unwrap();
        let mut received = vec![0; count];
        let receive = async {
            server.read_exact(&mut received).await?;
            server.read(&mut [0; 8]).await
        };
        let ((), end) = try_join(finish(&mut client), receive).await.unwrap();
        assert_eq!(end, 0);
        assert!(received == sent[..count]);
    });
}

#[test]
fn a_used_up_budget_does_not_hold_records_back() {
    run(async {
        for spent in 0..=ritsu::coop::DEFAULT_BUDGET {
            let (mut client, _server) = pair(SMOOTH, SMOOTH).await.unwrap();
            let tap = client.get_ref().outgoing();
            let before = tap.buffered();
            // Begin a poll with a full budget and spend a part of it.
            ritsu::coop::yield_now().await;
            for _ in 0..spent {
                ritsu::coop::checkpoint().await;
            }
            client.write(b"x").await.unwrap();
            assert!(tap.buffered() > before, "after {spent} units");
        }
    });
}

#[test]
fn appended_plaintext_survives_cancelled_reads() {
    use ritsu::io::AsyncRead;
    run(async {
        for script in [SMOOTH, HOSTILE] {
            let (mut client, mut server) = pair(script, script).await.unwrap();
            let sent = pattern(40_000);
            let mut received = b"x".to_vec();
            let receive = async {
                while received.len() < 1 + sent.len() {
                    let before = received.len();
                    let read = client.read_append(&mut received, 9000);
                    let limit = std::time::Duration::from_micros(20);
                    match ritsu::time::timeout(limit, read).await {
                        Ok(count) => assert_eq!(received.len(), before + count?),
                        Err(_) => assert_eq!(received.len(), before),
                    }
                }
                Ok::<_, std::io::Error>(())
            };
            let send = async {
                server.write_all(&sent).await?;
                server.flush().await
            };
            try_join(receive, send).await.unwrap();
            assert_eq!(received[0], b'x');
            assert!(received[1..] == sent);
            // Reads of this thread share memory. No plaintext may stay in it,
            // which a reader that writes nothing and reports all would show.
            let mut left = Vec::new();
            ritsu::io::append_from(&mut left, usize::MAX, |space| Ok(space.len())).unwrap();
            assert!(left.len() >= 9000 && left.iter().all(|&byte| byte == 0));
            // The end of the plaintext.
            let end = async {
                assert_eq!(client.read_append(&mut received, 9).await?, 0);
                Ok(())
            };
            try_join(end, server.shutdown()).await.unwrap();
        }
    });
}

#[test]
fn several_buffers_share_a_record() {
    use ritsu::io::AsyncWrite;
    run(async {
        let (mut client, mut server) = pair(SMOOTH, SMOOTH).await.unwrap();
        let tap = client.get_ref().outgoing();
        let parts = [&b"head "[..], b"", b"and body"].map(std::io::IoSlice::new);
        assert_eq!(client.write_vectored(&parts).await.unwrap(), 13);
        client.flush().await.unwrap();
        // Content type and tag of one record, not of two.
        assert_eq!(tap.buffered(), 5 + 13 + 1 + 16);
        let mut received = [0; 13];
        server.read_exact(&mut received).await.unwrap();
        assert_eq!(&received, b"head and body");
        assert_eq!(client.write_vectored(&[]).await.unwrap(), 0);
    });
}
