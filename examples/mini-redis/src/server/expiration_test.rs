use super::{serve, ClockScope, TcpListener, TcpStream};
use ritsu::{runtime::Spawner, time, Runtime};
use std::{future, time::Duration};

#[test]
fn key_value_timeout() {
    // The purger and handlers share one FIFO worker. Advancing time wakes the
    // purger before sending the final GET, and both tasks see the scoped clock.
    Runtime::new(1, 256).unwrap().block_on(async {
        time::timeout(Duration::from_secs(10), check())
            .await
            .unwrap();
    });
}

async fn check() {
    let clock = time::TestClock::new();
    let scope = ClockScope {
        clock: Some(clock.clone()),
    };
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
    let addr = listener.local_addr().unwrap();
    Spawner::current()
        .unwrap()
        .spawn(serve(listener, future::pending::<()>(), scope))
        .unwrap()
        .detach();

    // Establish a connection to the server
    let mut stream = TcpStream::connect(addr).await.unwrap();

    // Set a key
    stream
        .write_all(
            b"*5\r\n$3\r\nSET\r\n$5\r\nhello\r\n$5\r\nworld\r\n\
                     +EX\r\n:1\r\n",
        )
        .await
        .unwrap();

    let mut response = [0; 5];

    // Read OK
    stream.read_exact(&mut response).await.unwrap();

    assert_eq!(b"+OK\r\n", &response);

    // Get the key, data is present
    stream
        .write_all(b"*2\r\n$3\r\nGET\r\n$5\r\nhello\r\n")
        .await
        .unwrap();

    // Read "world" response
    let mut response = [0; 11];

    stream.read_exact(&mut response).await.unwrap();

    assert_eq!(b"$5\r\nworld\r\n", &response);

    // Wait for the key to expire
    clock.advance(Duration::from_secs(1));

    // Get a key, data is missing
    stream
        .write_all(b"*2\r\n$3\r\nGET\r\n$5\r\nhello\r\n")
        .await
        .unwrap();

    // Read nil response
    let mut response = [0; 5];

    stream.read_exact(&mut response).await.unwrap();

    assert_eq!(b"$-1\r\n", &response);
}
