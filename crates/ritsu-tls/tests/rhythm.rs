//! Exact timings of an unsplit stream. The write stays blocked throughout.
//! Reads that give up and come back must still get the stream, whatever their
//! rhythm.
mod common;
use common::*;
use ritsu::{
    future::try_join,
    time::{now, timeout, TestClock},
    LocalExecutor,
};
use ritsu_tls::{Acceptor, Connector, Unsplit};
use std::{sync::Arc, time::Duration};

/// Virtual time until a read of this length succeeds, with writes in between.
/// A length of zero polls once.
/// The answer arrives after ten cycles.
fn wait_for_answer(reading: u64, writing: u64) -> Option<Duration> {
    let ca = Authority::new();
    let connector = Connector::new(Arc::new(ca.client()));
    let acceptor = Acceptor::new(Arc::new(ca.server("localhost")));
    TestClock::new().run_until(&LocalExecutor::new(), async {
        let (a, b) = pipe(4096, SMOOTH, SMOOTH);
        let (mut client, mut server) = try_join(
            connector.connect(name("localhost"), Unsplit(a)),
            acceptor.accept(Unsplit(b)),
        )
        .await
        .unwrap();
        assert_eq!(client.write(&pattern(50_000)).await.unwrap(), 50_000);
        let mut answered = now();
        for cycle in 0..1_000 {
            if cycle == 10 {
                server.write_all(b"!").await.unwrap();
                server.flush().await.unwrap();
                answered = now();
            }
            let write = client.write(b"blocked");
            let blocked = timeout(Duration::from_millis(writing), write).await;
            assert!(blocked.is_err());
            let mut answer = [0; 1];
            let read = client.read(&mut answer);
            if let Ok(count) = timeout(Duration::from_millis(reading), read).await {
                assert_eq!(count.unwrap(), 1);
                return Some(now() - answered);
            }
        }
        None
    })
}

#[test]
fn a_blocked_write_leaves_the_stream_to_reads_of_any_rhythm() {
    let mut starved = Vec::new();
    for reading in [0, 1, 2, 3, 5, 10, 20, 40, 63] {
        for writing in [1, 5, 10, 20, 35, 63, 64, 100] {
            // One attempt of 16 ms at most, then the next read.
            let limit = Duration::from_millis(16 + 2 * (reading + writing));
            match wait_for_answer(reading, writing) {
                Some(time) if time <= limit => (),
                other => starved.push((reading, writing, other)),
            }
        }
    }
    assert!(starved.is_empty(), "{starved:?}");
}
