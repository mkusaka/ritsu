mod common;

use common::start_server;
use mini_redis::clients::{BlockingClient, Client};
use ritsu::runtime::Spawner;

#[test]
fn blocking_client_resolves_hostname() {
    common::run(async {
        let addr = start_server();
        ritsu::blocking::spawn(move || {
            let mut client = BlockingClient::connect(format!("localhost:{}", addr.port())).unwrap();
            client.set("hello", "world".into()).unwrap();
            assert_eq!(b"world", &client.get("hello").unwrap().unwrap()[..]);
        })
        .await
        .unwrap();
    });
}

/// A PING PONG test without message provided.
/// It should return "PONG".
#[test]
fn ping_pong_without_message() {
    common::run(async {
        let addr = start_server();
        let mut client = Client::connect(addr).await.unwrap();

        let pong = client.ping(None).await.unwrap();
        assert_eq!(b"PONG", &pong[..]);
    });
}

/// A PING PONG test with message provided.
/// It should return the message.
#[test]
fn ping_pong_with_message() {
    common::run(async {
        let addr = start_server();
        let mut client = Client::connect(addr).await.unwrap();

        let pong = client.ping(Some("你好世界".into())).await.unwrap();
        assert_eq!("你好世界".as_bytes(), &pong[..]);
    });
}

/// A basic "hello world" style test. A server instance is started in a
/// background task. A client instance is then established and set and get
/// commands are sent to the server. The response is then evaluated
#[test]
fn key_value_get_set() {
    common::run(async {
        let addr = start_server();

        let mut client = Client::connect(addr).await.unwrap();
        client.set("hello", "world".into()).await.unwrap();

        let value = client.get("hello").await.unwrap().unwrap();
        assert_eq!(b"world", &value[..])
    });
}

/// similar to the "hello world" style test, But this time
/// a single channel subscription will be tested instead
#[test]
fn receive_message_subscribed_channel() {
    common::run(async {
        let addr = start_server();

        let client = Client::connect(addr).await.unwrap();
        let mut subscriber = client.subscribe(vec!["hello".into()]).await.unwrap();

        Spawner::current()
            .unwrap()
            .spawn(async move {
                let mut client = Client::connect(addr).await.unwrap();
                client.publish("hello", "world".into()).await.unwrap()
            })
            .unwrap()
            .detach();

        let message = subscriber.next_message().await.unwrap().unwrap();
        assert_eq!("hello", &message.channel);
        assert_eq!(b"world", &message.content[..])
    });
}

/// test that a client gets messages from multiple subscribed channels
#[test]
fn receive_message_multiple_subscribed_channels() {
    common::run(async {
        let addr = start_server();

        let client = Client::connect(addr).await.unwrap();
        let mut subscriber = client
            .subscribe(vec!["hello".into(), "world".into()])
            .await
            .unwrap();

        Spawner::current()
            .unwrap()
            .spawn(async move {
                let mut client = Client::connect(addr).await.unwrap();
                client.publish("hello", "world".into()).await.unwrap()
            })
            .unwrap()
            .detach();

        let message1 = subscriber.next_message().await.unwrap().unwrap();
        assert_eq!("hello", &message1.channel);
        assert_eq!(b"world", &message1.content[..]);

        Spawner::current()
            .unwrap()
            .spawn(async move {
                let mut client = Client::connect(addr).await.unwrap();
                client.publish("world", "howdy?".into()).await.unwrap()
            })
            .unwrap()
            .detach();

        let message2 = subscriber.next_message().await.unwrap().unwrap();
        assert_eq!("world", &message2.channel);
        assert_eq!(b"howdy?", &message2.content[..])
    });
}

/// test that a client accurately removes its own subscribed channel list
/// when unsubscribing to all subscribed channels by submitting an empty vec
#[test]
fn unsubscribes_from_channels() {
    common::run(async {
        let addr = start_server();

        let client = Client::connect(addr).await.unwrap();
        let mut subscriber = client
            .subscribe(vec!["hello".into(), "world".into()])
            .await
            .unwrap();

        subscriber.unsubscribe(&[]).await.unwrap();
        assert_eq!(subscriber.get_subscribed().len(), 0);
    });
}
