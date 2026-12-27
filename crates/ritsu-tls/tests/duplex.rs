//! Both directions of one connection at the same time.
mod common;
use common::*;
use ritsu::{
    coop::yield_now,
    future::{join, race, try_join},
    io::{timeout, AsyncRead, AsyncWrite, Listener, Stream, Transfer},
    Runtime,
};
use ritsu_tls::{Acceptor, Connector, TlsReadHalf, TlsStream, TlsWriteHalf, Transport, Unsplit};
use std::{cell::Cell, io, sync::Arc, time::Duration};

async fn secure<S: Transport>(a: S, b: S) -> (TlsStream<S>, TlsStream<S>) {
    let ca = Authority::new();
    let connector = Connector::new(Arc::new(ca.client()));
    let acceptor = Acceptor::new(Arc::new(ca.server("localhost")));
    try_join(connector.connect(name("localhost"), a), acceptor.accept(b))
        .await
        .unwrap()
}

/// Bytes moved so far, to tell a stall from slowness.
#[derive(Debug, Default)]
struct Progress {
    sent: Cell<usize>,
    received: Cell<usize>,
    echo_read: Cell<usize>,
    echo_written: Cell<usize>,
    /// The operation that each side is in.
    client: Cell<&'static str>,
    echo: Cell<&'static str>,
}

/// One task that gives each direction 20 ms in turn.
async fn alternate<S: AsyncRead + AsyncWrite>(
    stream: &mut S,
    data: &[u8],
    progress: &Progress,
) -> io::Result<()> {
    let slice = Duration::from_millis(20);
    let mut sent = Transfer::new(data);
    let mut received = vec![0; data.len()];
    let mut arrived = Transfer::new(&mut received[..]);
    while sent.position() < data.len() || arrived.position() < data.len() {
        progress.client.set("write");
        if let Ok(result) = timeout(slice, sent.write_all(stream)).await {
            result?;
        }
        progress.sent.set(sent.position());
        progress.client.set("read");
        if let Ok(result) = timeout(slice, arrived.read_exact(stream)).await {
            result?;
        }
        progress.received.set(arrived.position());
    }
    assert!(received == data);
    progress.client.set("close");
    stream.close_write().await
}

/// Return every piece before reading the next one.
async fn echo<S: AsyncRead + AsyncWrite>(stream: &mut S, progress: &Progress) -> io::Result<()> {
    let mut piece = vec![0; 16 * 1024];
    loop {
        progress.echo.set("read");
        let count = stream.read(&mut piece).await?;
        if count == 0 {
            progress.echo.set("done");
            return Ok(());
        }
        progress.echo_read.set(progress.echo_read.get() + count);
        progress.echo.set("write");
        Transfer::new(&piece[..count]).write_all(stream).await?;
        progress
            .echo_written
            .set(progress.echo_written.get() + count);
    }
}

/// Fail with a report if nothing moves for a long time.
async fn alternate_with_echo<S: AsyncRead + AsyncWrite>(
    mut client: S,
    mut server: S,
    ports: [u16; 2],
    describe: impl Fn(&S) -> String,
) {
    let data = pattern(8 << 20);
    let progress = Progress::default();
    let work = async {
        let both = try_join(
            alternate(&mut client, &data, &progress),
            echo(&mut server, &progress),
        );
        both.await.unwrap();
        true
    };
    let watch = async {
        let mut last = String::new();
        loop {
            ritsu::io::sleep(Duration::from_secs(30)).await;
            let now = format!("{progress:?}");
            if now == last {
                return false;
            }
            last = now;
        }
    };
    if race(work, watch).await {
        return;
    }
    eprintln!("client {}\nserver {}", describe(&client), describe(&server));
    // Queues, windows and timers of both sockets, as the kernel sees them.
    for port in ports {
        let filter = format!("sport = :{port}");
        let sockets = std::process::Command::new("ss")
            .args(["-tinmo", &filter])
            .output();
        if let Ok(output) = sockets {
            eprintln!("{}", String::from_utf8_lossy(&output.stdout));
        }
    }
    panic!("stalled at {progress:?}");
}

async fn alternate_over_tls<S: Transport>(a: S, b: S, ports: [u16; 2]) {
    let (client, server) = secure(a, b).await;
    alternate_with_echo(client, server, ports, |stream| format!("{stream:?}")).await;
}

fn ports(a: &Stream, b: &Stream) -> [u16; 2] {
    [a, b].map(|stream| stream.local_addr().unwrap().port())
}

#[test]
fn alternating_with_an_echo_server_finishes() {
    run(async {
        let (a, b) = sockets().await;
        let ports = ports(&a, &b);
        alternate_over_tls(a, b, ports).await;
    });
}

#[test]
fn alternating_with_an_echo_server_finishes_unsplit() {
    run(async {
        let (a, b) = sockets().await;
        let ports = ports(&a, &b);
        alternate_over_tls(Unsplit(a), Unsplit(b), ports).await;
    });
}

/// The same without TLS, to tell the layers apart.
#[test]
fn alternating_with_an_echo_server_finishes_without_tls() {
    run(async {
        let (a, b) = sockets().await;
        let ports = ports(&a, &b);
        alternate_with_echo(a, b, ports, |_| "plain".to_owned()).await;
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
        let (left, right) = (Progress::default(), Progress::default());
        try_join(
            alternate(&mut client, &data, &left),
            alternate(&mut server, &data, &right),
        )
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

/// The halves pass several buffers on in one call, and say so.
#[test]
fn an_unsplit_stream_keeps_vectored_writes() {
    struct Counting(Vec<usize>);
    impl AsyncRead for Counting {
        async fn read<'a>(&'a mut self, dst: &'a mut [u8]) -> io::Result<usize> {
            // Report the number of buffers of the last write.
            dst[0] = self.0.pop().unwrap_or(0) as u8;
            Ok(1)
        }
    }
    impl AsyncWrite for Counting {
        async fn write<'a>(&'a mut self, src: &'a [u8]) -> io::Result<usize> {
            self.0.push(1);
            Ok(src.len())
        }
        async fn write_vectored<'a>(
            &'a mut self,
            parts: &'a [io::IoSlice<'a>],
        ) -> io::Result<usize> {
            self.0.push(parts.len());
            Ok(parts.iter().map(|part| part.len()).sum())
        }
        fn is_write_vectored(&self) -> bool {
            true
        }
    }
    run(async {
        let (mut read, mut write) = Unsplit(Counting(Vec::new())).into_halves();
        let parts = [io::IoSlice::new(b"ab"), io::IoSlice::new(b"cde")];
        assert_eq!(write.write_vectored(&parts).await.unwrap(), 5);
        let mut buffers = [0];
        read.read(&mut buffers).await.unwrap();
        assert_eq!(buffers, [2]);
        assert!(write.is_write_vectored());
    });
}

/// The write stays blocked throughout. Reads that give up and come back must
/// still get the stream, whatever their rhythm. A handover after 64 ms used to
/// fall between reads of 20 ms in every cycle of 40 ms.
#[test]
fn a_blocked_write_cannot_starve_repeated_reads_of_an_unsplit_stream() {
    run(async {
        for (reading, writing) in [(20, 20), (5, 35), (30, 10)] {
            let (a, b) = pipe(4096, SMOOTH, SMOOTH);
            let (mut client, mut server) = secure(Unsplit(a), Unsplit(b)).await;
            assert_eq!(client.write(&pattern(50_000)).await.unwrap(), 50_000);
            let mut answer = [0; 1];
            let mut cycle = 0;
            loop {
                let write = client.write(b"blocked");
                let blocked = timeout(Duration::from_millis(writing), write).await;
                assert!(blocked.is_err());
                let read = client.read(&mut answer);
                if let Ok(count) = timeout(Duration::from_millis(reading), read).await {
                    assert_eq!(count.unwrap(), 1);
                    break;
                }
                cycle += 1;
                if cycle == 10 {
                    server.write_all(b"!").await.unwrap();
                    server.flush().await.unwrap();
                }
            }
        }
    });
}

/// As above with reads that are polled once and dropped, like a probe.
#[test]
fn a_blocked_write_cannot_starve_probes_of_an_unsplit_stream() {
    run(async {
        let (a, b) = pipe(4096, SMOOTH, SMOOTH);
        let (mut client, mut server) = secure(Unsplit(a), Unsplit(b)).await;
        assert_eq!(client.write(&pattern(50_000)).await.unwrap(), 50_000);
        server.write_all(b"!").await.unwrap();
        server.flush().await.unwrap();
        let mut answer = [0; 1];
        loop {
            let read = client.read(&mut answer);
            if let Ok(count) = timeout(Duration::ZERO, read).await {
                assert_eq!(count.unwrap(), 1);
                break;
            }
            let write = client.write(b"blocked");
            let blocked = timeout(Duration::from_millis(3), write).await;
            assert!(blocked.is_err());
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
