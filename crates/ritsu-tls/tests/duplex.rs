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

/// The way ritsu-http uploads a body while it receives the response.
#[test]
fn one_unsplit_user_can_alternate_between_dropped_operations() {
    async fn alternate(stream: &mut TlsStream<Stream>, data: &[u8]) -> io::Result<()> {
        let mut sent = Transfer::new(data);
        let mut received = vec![0; data.len()];
        let mut arrived = Transfer::new(&mut received[..]);
        while sent.position() < data.len() || arrived.position() < data.len() {
            let slice = Duration::from_micros(200);
            if let Ok(result) = timeout(slice, sent.write_all(stream)).await {
                result?;
            }
            if let Ok(result) = timeout(slice, arrived.read_exact(stream)).await {
                result?;
            }
        }
        stream.flush().await?;
        assert!(received == data);
        Ok(())
    }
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
fn an_unsplit_stream_takes_turns() {
    run(async {
        for script in [SMOOTH, HOSTILE] {
            let (a, b) = pipe(4096, script, script);
            let (mut client, mut server) = secure(Unsplit(a), Unsplit(b)).await;
            let data = pattern(20_000);
            let ask = async {
                client.write_all(&data).await?;
                let mut answer = vec![0; data.len()];
                client.read_exact(&mut answer).await?;
                assert!(answer == data);
                // A dropped read must release the stream for the write.
                let mut byte = [0];
                let idle = timeout(Duration::from_millis(1), client.read(&mut byte));
                assert!(idle.await.is_err());
                client.write_all(b"last").await?;
                client.close_write().await
            };
            let reply = async {
                let mut received = vec![0; data.len()];
                server.read_exact(&mut received).await?;
                server.write_all(&received).await?;
                server.flush().await?;
                server.read_exact(&mut received[..4]).await?;
                assert_eq!(&received[..4], b"last");
                assert_eq!(server.read(&mut received).await?, 0);
                Ok(())
            };
            try_join(ask, reply).await.unwrap();
        }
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
