use super::{serve, ClockScope, Db, TcpListener, TcpStream};
use bytes::Bytes;
use ritsu::{runtime::Spawner, time, LocalExecutor, Runtime};
use std::{future, time::Duration};

#[test]
fn expired_key_is_invisible_before_purge() {
    let clock = time::TestClock::new();
    clock.run_until(&LocalExecutor::new(), async {
        let db = Db::new(); // No background purge task.
        let value = Bytes::from_static(b"world");
        db.set("hello".into(), value.clone(), Some(Duration::from_secs(1)));
        db.set("permanent".into(), value.clone(), None);
        assert_eq!(db.get("hello"), Some(value.clone()));
        clock.advance(Duration::from_secs(1));
        assert_eq!(db.get("hello"), None);
        assert_eq!(db.get("permanent"), Some(value));
    });
}

#[test]
fn key_value_timeout() {
    // The purger and handlers see the same scoped clock.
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
