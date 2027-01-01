mod common;

use common::start_server;
use ritsu::{
    channel::oneshot,
    io::{TcpListener, TcpStream},
    runtime::Spawner,
    time,
};
use std::{net::Shutdown, time::Duration};

#[test]
fn shutdown_drains_subscribed_and_idle_clients() {
    common::run(async {
        let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
        let addr = listener.local_addr().unwrap();
        let (stop, stopping) = oneshot::channel();
        let task = Spawner::current()
            .unwrap()
            .spawn(mini_redis::server::run(listener, stopping))
            .unwrap();

        let mut subscriber = TcpStream::connect(addr).await.unwrap();
        subscriber
            .write_all(b"*2\r\n$9\r\nSUBSCRIBE\r\n$5\r\nhello\r\n")
            .await
            .unwrap();
        let expected = b"*3\r\n$9\r\nsubscribe\r\n$5\r\nhello\r\n:1\r\n";
        let mut reply = vec![0; expected.len()];
        subscriber.read_exact(&mut reply).await.unwrap();
        assert_eq!(reply, expected);

        let mut idle = TcpStream::connect(addr).await.unwrap();
        idle.write_all(b"*1\r\n$4\r\nPING\r\n").await.unwrap();
        let mut pong = [0; 7];
        idle.read_exact(&mut pong).await.unwrap();
        assert_eq!(&pong, b"+PONG\r\n");

        stop.send(()).unwrap();
        task.await.unwrap();
        assert_eq!(0, idle.read(&mut pong).await.unwrap());
        assert_eq!(0, subscriber.read(&mut reply).await.unwrap());
        assert!(TcpStream::connect(addr).await.is_err());
    });
}

#[test]
fn large_frame_followed_by_pipelined_command() {
    common::run(async {
        let mut stream = TcpStream::connect(start_server()).await.unwrap();
        let value = vec![b'x'; 16 * 1024];
        let mut request =
            format!("*3\r\n$3\r\nSET\r\n$1\r\nk\r\n${}\r\n", value.len()).into_bytes();
        request.extend_from_slice(&value);
        request.extend_from_slice(b"\r\n*2\r\n$3\r\nGET\r\n$1\r\nk\r\n*1\r\n$4\r\nPING\r\n");
        stream.write_all(&request).await.unwrap();
        let mut expected = format!("+OK\r\n${}\r\n", value.len()).into_bytes();
        expected.extend_from_slice(&value);
        expected.extend_from_slice(b"\r\n+PONG\r\n");
        let mut reply = vec![0; expected.len()];
        stream.read_exact(&mut reply).await.unwrap();
        assert_eq!(reply, expected);
    });
}

/// A basic "hello world" style test. A server instance is started in a
/// background task. A client TCP connection is then established and raw redis
/// commands are sent to the server. The response is evaluated at the byte
/// level.
#[test]
fn key_value_get_set() {
    common::run(async {
        let addr = start_server();

        // Establish a connection to the server
        let mut stream = TcpStream::connect(addr).await.unwrap();

        // Get a key, data is missing
        stream
            .write_all(b"*2\r\n$3\r\nGET\r\n$5\r\nhello\r\n")
            .await
            .unwrap();

        // Read nil response
        let mut response = [0; 5];
        stream.read_exact(&mut response).await.unwrap();
        assert_eq!(b"$-1\r\n", &response);

        // Set a key
        stream
            .write_all(b"*3\r\n$3\r\nSET\r\n$5\r\nhello\r\n$5\r\nworld\r\n")
            .await
            .unwrap();

        // Read OK
        let mut response = [0; 5];
        stream.read_exact(&mut response).await.unwrap();
        assert_eq!(b"+OK\r\n", &response);

        // Get the key, data is present
        stream
            .write_all(b"*2\r\n$3\r\nGET\r\n$5\r\nhello\r\n")
            .await
            .unwrap();

        // Shutdown the write half
        stream.shutdown(Shutdown::Write).unwrap();

        // Read "world" response
        let mut response = [0; 11];
        stream.read_exact(&mut response).await.unwrap();
        assert_eq!(b"$5\r\nworld\r\n", &response);

        // Receive `None`
        assert_eq!(0, stream.read(&mut response).await.unwrap());
    });
}

#[test]
fn pub_sub() {
    common::run(async {
        let addr = start_server();

        let mut publisher = TcpStream::connect(addr).await.unwrap();

        // Publish a message, there are no subscribers yet so the server will
        // return `0`.
        publisher
            .write_all(b"*3\r\n$7\r\nPUBLISH\r\n$5\r\nhello\r\n$5\r\nworld\r\n")
            .await
            .unwrap();

        let mut response = [0; 4];
        publisher.read_exact(&mut response).await.unwrap();
        assert_eq!(b":0\r\n", &response);

        // Create a subscriber. This subscriber will only subscribe to the `hello`
        // channel.
        let mut sub1 = TcpStream::connect(addr).await.unwrap();
        sub1.write_all(b"*2\r\n$9\r\nSUBSCRIBE\r\n$5\r\nhello\r\n")
            .await
            .unwrap();

        // Read the subscribe response
        let mut response = [0; 34];
        sub1.read_exact(&mut response).await.unwrap();
        assert_eq!(
            &b"*3\r\n$9\r\nsubscribe\r\n$5\r\nhello\r\n:1\r\n"[..],
            &response[..]
        );

        // Publish a message, there now is a subscriber
        publisher
            .write_all(b"*3\r\n$7\r\nPUBLISH\r\n$5\r\nhello\r\n$5\r\nworld\r\n")
            .await
            .unwrap();

        let mut response = [0; 4];
        publisher.read_exact(&mut response).await.unwrap();
        assert_eq!(b":1\r\n", &response);

        // The first subscriber received the message
        let mut response = [0; 39];
        sub1.read_exact(&mut response).await.unwrap();
        assert_eq!(
            &b"*3\r\n$7\r\nmessage\r\n$5\r\nhello\r\n$5\r\nworld\r\n"[..],
            &response[..]
        );

        // Create a second subscriber
        //
        // This subscriber will be subscribed to both `hello` and `foo`
        let mut sub2 = TcpStream::connect(addr).await.unwrap();
        sub2.write_all(b"*3\r\n$9\r\nSUBSCRIBE\r\n$5\r\nhello\r\n$3\r\nfoo\r\n")
            .await
            .unwrap();

        // Read the subscribe response
        let mut response = [0; 34];
        sub2.read_exact(&mut response).await.unwrap();
        assert_eq!(
            &b"*3\r\n$9\r\nsubscribe\r\n$5\r\nhello\r\n:1\r\n"[..],
            &response[..]
        );
        let mut response = [0; 32];
        sub2.read_exact(&mut response).await.unwrap();
        assert_eq!(
            &b"*3\r\n$9\r\nsubscribe\r\n$3\r\nfoo\r\n:2\r\n"[..],
            &response[..]
        );

        // Publish another message on `hello`, there are two subscribers
        publisher
            .write_all(b"*3\r\n$7\r\nPUBLISH\r\n$5\r\nhello\r\n$5\r\njazzy\r\n")
            .await
            .unwrap();

        let mut response = [0; 4];
        publisher.read_exact(&mut response).await.unwrap();
        assert_eq!(b":2\r\n", &response);

        // The first subscriber received the message
        let mut response = [0; 39];
        sub1.read_exact(&mut response).await.unwrap();
        assert_eq!(
            &b"*3\r\n$7\r\nmessage\r\n$5\r\nhello\r\n$5\r\njazzy\r\n"[..],
            &response[..]
        );

        // The second subscriber received the message
        let mut response = [0; 39];
        sub2.read_exact(&mut response).await.unwrap();
        assert_eq!(
            &b"*3\r\n$7\r\nmessage\r\n$5\r\nhello\r\n$5\r\njazzy\r\n"[..],
            &response[..]
        );

        // Publish to `foo` after both `hello` deliveries. A StreamMap does
        // not promise a delivery order between two ready channels.
        publisher
            .write_all(b"*3\r\n$7\r\nPUBLISH\r\n$3\r\nfoo\r\n$3\r\nbar\r\n")
            .await
            .unwrap();

        let mut response = [0; 4];
        publisher.read_exact(&mut response).await.unwrap();
        assert_eq!(b":1\r\n", &response);

        // The first subscriber **did not** receive the second message
        let mut response = [0; 1];
        time::timeout(Duration::from_millis(100), sub1.read(&mut response))
            .await
            .unwrap_err();

        // The second subscriber **did** receive the message
        let mut response = [0; 35];
        sub2.read_exact(&mut response).await.unwrap();
        assert_eq!(
            &b"*3\r\n$7\r\nmessage\r\n$3\r\nfoo\r\n$3\r\nbar\r\n"[..],
            &response[..]
        );
    });
}

#[test]
fn manage_subscription() {
    common::run(async {
        let addr = start_server();

        let mut publisher = TcpStream::connect(addr).await.unwrap();

        // Create a subscriber
        let mut sub = TcpStream::connect(addr).await.unwrap();
        sub.write_all(b"*2\r\n$9\r\nSUBSCRIBE\r\n$5\r\nhello\r\n")
            .await
            .unwrap();

        // Read the subscribe response
        let mut response = [0; 34];
        sub.read_exact(&mut response).await.unwrap();
        assert_eq!(
            &b"*3\r\n$9\r\nsubscribe\r\n$5\r\nhello\r\n:1\r\n"[..],
            &response[..]
        );

        // Update subscription to add `foo`
        sub.write_all(b"*2\r\n$9\r\nSUBSCRIBE\r\n$3\r\nfoo\r\n")
            .await
            .unwrap();

        let mut response = [0; 32];
        sub.read_exact(&mut response).await.unwrap();
        assert_eq!(
            &b"*3\r\n$9\r\nsubscribe\r\n$3\r\nfoo\r\n:2\r\n"[..],
            &response[..]
        );

        // Update subscription to remove `hello`
        sub.write_all(b"*2\r\n$11\r\nUNSUBSCRIBE\r\n$5\r\nhello\r\n")
            .await
            .unwrap();

        let mut response = [0; 37];
        sub.read_exact(&mut response).await.unwrap();
        assert_eq!(
            &b"*3\r\n$11\r\nunsubscribe\r\n$5\r\nhello\r\n:1\r\n"[..],
            &response[..]
        );

        // Publish a message to `hello` and then a message to `foo`
        publisher
            .write_all(b"*3\r\n$7\r\nPUBLISH\r\n$5\r\nhello\r\n$5\r\nworld\r\n")
            .await
            .unwrap();
        let mut response = [0; 4];
        publisher.read_exact(&mut response).await.unwrap();
        assert_eq!(b":0\r\n", &response);

        publisher
            .write_all(b"*3\r\n$7\r\nPUBLISH\r\n$3\r\nfoo\r\n$3\r\nbar\r\n")
            .await
            .unwrap();
        let mut response = [0; 4];
        publisher.read_exact(&mut response).await.unwrap();
        assert_eq!(b":1\r\n", &response);

        // Receive the message
        // The second subscriber **did** receive the message
        let mut response = [0; 35];
        sub.read_exact(&mut response).await.unwrap();
        assert_eq!(
            &b"*3\r\n$7\r\nmessage\r\n$3\r\nfoo\r\n$3\r\nbar\r\n"[..],
            &response[..]
        );

        // No more messages
        let mut response = [0; 1];
        time::timeout(Duration::from_millis(100), sub.read(&mut response))
            .await
            .unwrap_err();

        // Unsubscribe from all channels
        sub.write_all(b"*1\r\n$11\r\nunsubscribe\r\n")
            .await
            .unwrap();

        let mut response = [0; 35];
        sub.read_exact(&mut response).await.unwrap();
        assert_eq!(
            &b"*3\r\n$11\r\nunsubscribe\r\n$3\r\nfoo\r\n:0\r\n"[..],
            &response[..]
        );
    });
}

// In this case we test that server Responds with an Error message if a client
// sends an unknown command
#[test]
fn send_error_unknown_command() {
    common::run(async {
        let addr = start_server();

        // Establish a connection to the server
        let mut stream = TcpStream::connect(addr).await.unwrap();

        // Get a key, data is missing
        stream
            .write_all(b"*2\r\n$3\r\nFOO\r\n$5\r\nhello\r\n")
            .await
            .unwrap();

        let mut response = [0; 28];

        stream.read_exact(&mut response).await.unwrap();

        assert_eq!(b"-ERR unknown command \'foo\'\r\n", &response);
    });
}

// In this case we test that server Responds with an Error message if a client
// sends an GET or SET command after a SUBSCRIBE
#[test]
fn send_error_get_set_after_subscribe() {
    common::run(async {
        let addr = start_server();

        let mut stream = TcpStream::connect(addr).await.unwrap();

        // send SUBSCRIBE command
        stream
            .write_all(b"*2\r\n$9\r\nsubscribe\r\n$5\r\nhello\r\n")
            .await
            .unwrap();

        let mut response = [0; 34];

        stream.read_exact(&mut response).await.unwrap();

        assert_eq!(
            &b"*3\r\n$9\r\nsubscribe\r\n$5\r\nhello\r\n:1\r\n"[..],
            &response[..]
        );

        stream
            .write_all(b"*3\r\n$3\r\nSET\r\n$5\r\nhello\r\n$5\r\nworld\r\n")
            .await
            .unwrap();

        let mut response = [0; 28];

        stream.read_exact(&mut response).await.unwrap();
        assert_eq!(b"-ERR unknown command \'set\'\r\n", &response);

        stream
            .write_all(b"*2\r\n$3\r\nGET\r\n$5\r\nhello\r\n")
            .await
            .unwrap();

        let mut response = [0; 28];

        stream.read_exact(&mut response).await.unwrap();
        assert_eq!(b"-ERR unknown command \'get\'\r\n", &response);
    });
}

// In this case we test that server responds with an Error message mentioning
// PUBLISH if a client sends PUBLISH after SUBSCRIBE.
#[test]
fn send_error_publish_after_subscribe() {
    common::run(async {
        let addr = start_server();

        let mut stream = TcpStream::connect(addr).await.unwrap();

        stream
            .write_all(b"*2\r\n$9\r\nsubscribe\r\n$5\r\nhello\r\n")
            .await
            .unwrap();

        let mut response = [0; 34];

        stream.read_exact(&mut response).await.unwrap();

        assert_eq!(
            &b"*3\r\n$9\r\nsubscribe\r\n$5\r\nhello\r\n:1\r\n"[..],
            &response[..]
        );

        stream
            .write_all(b"*3\r\n$7\r\nPUBLISH\r\n$5\r\nhello\r\n$5\r\nworld\r\n")
            .await
            .unwrap();

        let mut response = [0; 32];
        let bytes_read = time::timeout(Duration::from_secs(1), stream.read(&mut response))
            .await
            .unwrap()
            .unwrap();

        assert_eq!(
            b"-ERR unknown command \'publish\'\r\n",
            &response[..bytes_read]
        );
    });
}
