//! Both directions of one connection at the same time.
mod common;
use common::*;
use ritsu::{
    coop::yield_now,
    future::{join, try_join},
    io::{timeout, AsyncWrite, Listener, Stream, Transfer},
    Runtime,
};
use ritsu_tls::{Acceptor, Connector, TlsReadHalf, TlsStream, TlsWriteHalf, Transport, Unsplit};
use std::{io, sync::Arc, time::Duration};

async fn secure<S: Transport>(a: S, b: S) -> (TlsStream<S>, TlsStream<S>) {
    let ca = Authority::new();
    let connector = Connector::new(Arc::new(ca.client()));
    let acceptor = Acceptor::new(Arc::new(ca.server("localhost")));
    try_join(connector.connect(name("localhost"), a), acceptor.accept(b))
        .await
        .unwrap()
}

/// One task that gives each direction 20 ms in turn.
async fn alternate<S: Transport>(stream: &mut TlsStream<S>, data: &[u8]) -> io::Result<()> {
    let slice = Duration::from_millis(20);
    let mut sent = Transfer::new(data);
    let mut received = vec![0; data.len()];
    let mut arrived = Transfer::new(&mut received[..]);
    while sent.position() < data.len() || arrived.position() < data.len() {
        if let Ok(result) = timeout(slice, sent.write_all(stream)).await {
            result?;
        }
        if let Ok(result) = timeout(slice, arrived.read_exact(stream)).await {
            result?;
        }
    }
    assert!(received == data);
    stream.shutdown().await
}

/// Return every piece before reading the next one.
async fn echo<S: Transport>(stream: &mut TlsStream<S>) -> io::Result<()> {
    let mut piece = vec![0; 16 * 1024];
    loop {
        let count = stream.read(&mut piece).await?;
        if count == 0 {
            return Ok(());
        }
        stream.write_all(&piece[..count]).await?;
    }
}

async fn alternate_with_echo<S: Transport>(a: S, b: S) {
    let (mut client, mut server) = secure(a, b).await;
    let data = pattern(8 << 20);
    try_join(alternate(&mut client, &data), echo(&mut server))
        .await
        .unwrap();
}

#[test]
fn alternating_with_an_echo_server_finishes() {
    run(async {
        let (a, b) = sockets().await;
        alternate_with_echo(a, b).await;
    });
}

#[test]
fn alternating_with_an_echo_server_finishes_unsplit() {
    run(async {
        let (a, b) = sockets().await;
        alternate_with_echo(Unsplit(a), Unsplit(b)).await;
    });
}

/// A server refuses a large body early and stops reading it.
async fn refuse_early<S: Transport>(a: S, b: S) {
    let (mut client, mut server) = secure(a, b).await;
    let mut start = [0; 4];
    let ask = async {
        let body = pattern(32 << 20);
        let sending = timeout(Duration::from_millis(50), client.write_all(&body)).await;
        assert!(sending.is_err(), "the body fits into the socket buffers");
        let mut answer = [0; 3];
        client.read_exact(&mut answer).await?;
        assert_eq!(&answer, b"413");
        Ok(())
    };
    let refuse = async {
        server.read_exact(&mut start).await?;
        server.write_all(b"413").await?;
        server.flush().await
    };
    try_join(ask, refuse).await.unwrap();
}

#[test]
fn an_early_answer_is_readable_while_the_body_is_blocked() {
    run(async {
        let (a, b) = sockets().await;
        refuse_early(a, b).await;
        let (a, b) = sockets().await;
        refuse_early(Unsplit(a), Unsplit(b)).await;
    });
}

async fn sockets() -> (Stream, Stream) {
    let listener = Listener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let address = listener.local_addr().unwrap();
    let (a, b) = try_join(Stream::connect(address), listener.accept())
        .await
        .unwrap();
    (a, b.0)
}

async fn send<S: Transport>(writer: &mut TlsWriteHalf<S>, data: &[u8]) -> io::Result<()> {
    writer.write_all(data).await?;
    writer.close_write().await
}

async fn receive<S: Transport>(reader: &mut TlsReadHalf<S>, expected: &[u8]) -> io::Result<()> {
    let mut received = vec![0; expected.len()];
    reader.read_exact(&mut received).await?;
    assert!(received == expected);
    assert_eq!(reader.read(&mut [0]).await?, 0);
    Ok(())
}

/// Send and receive a large body at once in one task.
async fn swap<S: Transport>(stream: &mut TlsStream<S>, data: &[u8]) -> io::Result<()> {
    let (reader, writer) = stream.split();
    try_join(send(writer, data), receive(reader, data)).await?;
    Ok(())
}

#[test]
fn large_bodies_cross_in_a_small_pipe() {
    run(async {
        for script in [SMOOTH, HOSTILE] {
            let length = if script.chunk == 1 { 20_000 } else { 2 << 20 };
            let (a, b) = pipe(4096, script, script);
            let (mut client, mut server) = secure(a, b).await;
            let data = pattern(length);
            try_join(swap(&mut client, &data), swap(&mut server, &data))
                .await
                .unwrap();
        }
    });
}

#[test]
fn large_bodies_cross_between_four_tasks_on_several_workers() {
    let runtime = Runtime::new(4, 16).unwrap();
    let spawner = runtime.spawner();
    let data = Arc::new(pattern(16 << 20));
    let test = async move {
        let (a, b) = sockets().await;
        let (client, server) = secure(a, b).await;
        let mut tasks = Vec::new();
        for stream in [client, server] {
            let (mut reader, mut writer) = stream.into_split();
            let sent = data.clone();
            let task = spawner.spawn(async move { send(&mut writer, &sent).await });
            tasks.push(task.ok().unwrap());
            let expected = data.clone();
            let task = spawner.spawn(async move { receive(&mut reader, &expected).await });
            tasks.push(task.ok().unwrap());
        }
        for task in tasks {
            task.await.unwrap().unwrap();
        }
    };
    run(runtime.spawn(test).ok().unwrap()).unwrap();
}

/// Neither peer waits for the other to finish.
#[test]
fn two_alternating_peers_finish() {
    run(async {
        let (a, b) = sockets().await;
        let (mut client, mut server) = secure(a, b).await;
        let data = pattern(4 << 20);
        try_join(alternate(&mut client, &data), alternate(&mut server, &data))
            .await
            .unwrap();
    });
}

#[test]
fn a_read_returns_data_while_records_are_blocked() {
    run(async {
        let (a, b) = pipe(4096, SMOOTH, SMOOTH);
        let (mut client, mut server) = secure(a, b).await;
        let tap = client.get_ref().outgoing();
        assert_eq!(client.write(&pattern(50_000)).await.unwrap(), 50_000);
        server.write_all(b"early answer").await.unwrap();
        let mut answer = [0; 12];
        client.read_exact(&mut answer).await.unwrap();
        assert_eq!(&answer, b"early answer");
        // Nobody has read the request.
        assert_eq!(tap.buffered(), 4096);
    });
}

#[test]
fn a_waiting_read_finishes_the_send_of_a_writer_that_stopped() {
    run(async {
        let (a, b) = pipe(4096, SMOOTH, SMOOTH);
        let (client, mut server) = secure(a, b).await;
        let (mut reader, mut writer) = client.into_split();
        let request = pattern(50_000);
        assert_eq!(writer.write(&request).await.unwrap(), request.len());
        let mut received = vec![0; request.len()];
        let reply = async {
            server.read_exact(&mut received).await?;
            server.write_all(b"ok").await
        };
        let mut answer = [0; 2];
        try_join(reader.read_exact(&mut answer), reply)
            .await
            .unwrap();
        assert!(received == request);
    });
}

#[test]
fn a_flush_completes_even_if_the_reader_drove_the_send() {
    run(async {
        for script in [SMOOTH, HOSTILE] {
            let (a, b) = pipe(4096, script, SMOOTH);
            let (mut client, mut server) = secure(a, b).await;
            let (reader, writer) = client.split();
            let data = pattern(9_000);
            let sending = async {
                writer.write_all(&data).await?;
                // Let the reader poll the operation last.
                for _ in 0..3 {
                    yield_now().await;
                }
                writer.flush().await?;
                writer.shutdown().await
            };
            let mut received = vec![0; data.len()];
            let peer = async {
                server.read_exact(&mut received).await?;
                assert_eq!(server.read(&mut [0]).await?, 0);
                server.shutdown().await
            };
            let mut end = [0];
            let (sent, (read, served)) = join(sending, join(reader.read(&mut end), peer)).await;
            sent.unwrap();
            served.unwrap();
            assert_eq!(read.unwrap(), 0);
            assert!(received == data);
        }
    });
}

#[test]
fn a_protocol_failure_releases_a_blocked_writer() {
    run(async {
        let (a, b) = pipe(4096, SMOOTH, SMOOTH);
        let (mut client, mut server) = secure(a, b).await;
        server.write_all(b"x").await.unwrap();
        server.flush().await.unwrap();
        server.get_ref().outgoing().corrupt();
        let (reader, writer) = client.split();
        let data = pattern(200_000);
        let mut byte = [0];
        let write = writer.write_all(&data);
        let (written, read) = join(write, reader.read(&mut byte)).await;
        assert_eq!(read.unwrap_err().kind(), io::ErrorKind::InvalidData);
        assert_eq!(written.unwrap_err().kind(), io::ErrorKind::InvalidData);
    });
}

#[test]
fn flush_and_close_write_reach_the_inner_stream() {
    async fn finish(writer: &mut impl AsyncWrite) -> io::Result<()> {
        writer.write(b"bye").await?;
        writer.flush().await?;
        writer.close_write().await?;
        writer.close_write().await
    }
    run(async {
        for script in [SMOOTH, HOSTILE] {
            let (a, b) = pipe(4096, script, SMOOTH);
            let (mut client, mut server) = secure(a, b).await;
            let tap = client.get_ref().outgoing();
            let before = tap.flushes();
            client.flush().await.unwrap();
            assert_eq!(tap.flushes(), before, "nothing was written");
            finish(&mut client).await.unwrap();
            // One for the data and one for close_notify.
            assert_eq!(tap.flushes(), before + 2);
            assert!(tap.is_closed());
            let mut bytes = [0; 3];
            server.read_exact(&mut bytes).await.unwrap();
            assert_eq!(server.read(&mut bytes).await.unwrap(), 0);
            // The other direction stays open.
            server.write_all(b"end").await.unwrap();
            server.flush().await.unwrap();
            client.read_exact(&mut bytes).await.unwrap();
            assert_eq!(&bytes, b"end");
        }
    });
}

#[test]
fn an_unsplit_stream_is_full_duplex() {
    // Its writes keep the contract that a dropped one has no effect.
    let slow = Script {
        unreported: false,
        ..HOSTILE
    };
    run(async {
        for (script, length) in [(SMOOTH, 300_000), (slow, 10_000)] {
            let (a, b) = pipe(4096, script, script);
            let (mut client, mut server) = secure(Unsplit(a), Unsplit(b)).await;
            let data = pattern(length);
            try_join(swap(&mut client, &data), swap(&mut server, &data))
                .await
                .unwrap();
        }
    });
}

#[test]
fn a_waiting_read_does_not_hold_an_unsplit_stream() {
    run(async {
        let (a, b) = pipe(4096, SMOOTH, SMOOTH);
        let (client, server) = secure(Unsplit(a), Unsplit(b)).await;
        let (mut reader, mut writer) = client.into_split();
        let (mut peer_reader, mut peer_writer) = server.into_split();
        for _ in 0..3 {
            let mut answer = [0; 2];
            let ask = async {
                // The read is already waiting.
                yield_now().await;
                writer.write_all(b"?").await?;
                writer.flush().await
            };
            let reply = async {
                peer_reader.read_exact(&mut [0]).await?;
                peer_writer.write_all(b"ok").await?;
                peer_writer.flush().await
            };
            try_join(reader.read_exact(&mut answer), try_join(ask, reply))
                .await
                .unwrap();
            assert_eq!(&answer, b"ok");
            // A dropped wait leaves no trace.
            assert!(timeout(Duration::from_millis(3), reader.read(&mut answer))
                .await
                .is_err());
        }
    });
}

/// The inner TLS stream keeps records back that the pipe did not take.
#[test]
fn flush_and_shutdown_reach_the_end_of_nested_buffers() {
    run(async {
        let (a, b) = pipe(4096, SMOOTH, SMOOTH);
        let (a, b) = secure(a, b).await;
        let (mut client, mut server) = secure(a, b).await;
        let data = pattern(30_000);
        let mut received = vec![0; data.len()];
        let send = async {
            client.write_all(&data).await?;
            // Nothing polls the client after this.
            client.flush().await
        };
        try_join(send, server.read_exact(&mut received))
            .await
            .unwrap();
        assert!(received == data);
        let send = async {
            client.write_all(&data).await?;
            client.shutdown().await
        };
        try_join(send, receive(server.split().0, &data))
            .await
            .unwrap();
    });
}

#[test]
fn tls_runs_inside_tls() {
    run(async {
        let (a, b) = sockets().await;
        let (outer_client, outer_server) = secure(a, b).await;
        let (mut client, mut server) = secure(outer_client, outer_server).await;
        let data = pattern(1 << 20);
        try_join(swap(&mut client, &data), swap(&mut server, &data))
            .await
            .unwrap();
    });
}
