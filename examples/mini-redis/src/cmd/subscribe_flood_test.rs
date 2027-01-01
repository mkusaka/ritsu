use super::{broadcast, subscribe_to_channel, StreamMap, Subscribe};
use crate::{Connection, Db, Frame, Shutdown};
use bytes::Bytes;
use ritsu::{
    io::{TcpListener, TcpStream},
    time::timeout,
    LocalExecutor,
};
use std::{pin::pin, time::Duration};

#[test]
fn publications_get_a_turn_under_a_command_flood() {
    LocalExecutor::new()
        .run_until(timeout(Duration::from_secs(10), async {
            let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
            let mut peer = TcpStream::connect(listener.local_addr().unwrap())
                .await
                .unwrap();
            let mut server = Connection::new(listener.accept().await.unwrap().0);
            let db = Db::new();
            let mut subscriptions = StreamMap::new();
            subscribe_to_channel("chat".into(), &mut subscriptions, &db, &mut server)
                .await
                .unwrap();
            let ack = b"*3\r\n$9\r\nsubscribe\r\n$4\r\nchat\r\n:1\r\n";
            let mut buf = vec![0; ack.len()];
            peer.read_exact(&mut buf).await.unwrap();
            assert_eq!(&buf, ack);

            // Fill the actual parser buffer so TCP readiness cannot hide the
            // command backlog. Publish before polling the handler, too.
            let command = b"*2\r\n$11\r\nUNSUBSCRIBE\r\n$7\r\nmissing\r\n";
            server.buffer_input(&command.repeat(64));
            for _ in 0..64 {
                assert_eq!(db.publish("chat", Bytes::from_static(b"notice")), 1);
            }

            let (_stop, rx) = broadcast::channel(1);
            let mut shutdown = Shutdown::new(rx);
            let mut serve =
                pin!(Subscribe::new(vec![]).serve(&db, &mut server, &mut shutdown, subscriptions));
            let mut peer = Connection::new(peer);
            let read_turns = async {
                let mut names = Vec::new();
                for _ in 0..2 {
                    let Frame::Array(parts) = peer.read_frame().await.unwrap().unwrap() else {
                        panic!("expected a subscription response");
                    };
                    let Frame::Bulk(name) = &parts[0] else {
                        panic!("missing response name")
                    };
                    names.push(name.clone());
                }
                names
            };
            let mut first = ritsu::select! {
                frames = read_turns => frames,
                end = &mut serve => panic!("subscription ended: {end:?}"),
            };
            first.sort_unstable();
            assert_eq!(
                first,
                [
                    Bytes::from_static(b"message"),
                    Bytes::from_static(b"unsubscribe")
                ]
            );
        }))
        .unwrap();
}
