mod common;

use common::start_server;
use mini_redis::clients::{BufferedClient, Client};

/// A basic "hello world" style test. A server instance is started in a
/// background task. A client instance is then established and used to initialize
/// the buffer. Set and get commands are sent to the server. The response is
/// then evaluated.
#[test]
fn pool_key_value_get_set() {
    common::run(async {
        let addr = start_server();

        let client = Client::connect(addr).await.unwrap();
        let mut client = BufferedClient::buffer(client).unwrap();

        client.set("hello", "world".into()).await.unwrap();

        let value = client.get("hello").await.unwrap().unwrap();
        assert_eq!(b"world", &value[..])
    });
}
