//! A handler must not see a complete body or its trailers after discarding bytes.
use facade::{
    proto::Status,
    requests::{serve_requests, Protocol},
    Error, Response, ServeConfig,
};
use ritsu::{io::TcpListener, sync::CancellationToken, Runtime};
#[cfg(feature = "unstable-h2")]
use ritsu_http as facade;
#[cfg(not(feature = "unstable-h2"))]
use ritsu_http_replay as facade;
use std::{io::Write, net::TcpStream, sync::mpsc, time::Duration};

#[test]
fn failed_collection_cannot_return_eof_or_trailers() {
    let rt = Runtime::new(1, 64).unwrap();
    let h2 = &b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n\
                \0\0\0\x04\0\0\0\0\0\
                \0\0\x06\x01\x04\0\0\0\x01\x82\x86\x84\x01\x01x\
                \0\0\x02\0\0\0\0\0\x01ab\
                \0\0\x05\x01\x05\0\0\0\x01\0\x01x\x01y"[..];
    let h1 = &b"POST / HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\n\r\n\
                2\r\nab\r\n0\r\nx: y\r\n\r\n"[..];
    for (protocol, input, early) in [
        (Protocol::H2, h2, false),
        (Protocol::H2, h2, true),
        (Protocol::Http11, h1, false),
    ] {
        let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
        let addr = listener.local_addr().unwrap();
        let stop = CancellationToken::new();
        let (tx, rx) = mpsc::channel();
        let mut servers = rt.join_set();
        servers
            .spawn(serve_requests(
                listener,
                rt.spawner(),
                ServeConfig::default(),
                stop.clone(),
                move |tcp| async move { Ok((tcp, protocol)) },
                move |mut x| {
                    let tx = tx.clone();
                    async move {
                        let initial = if early {
                            x.respond(Response::new(Status::OK)).await?;
                            // The reply discarded unread DATA, even though trailers arrived.
                            x.trailers().is_none()
                        } else {
                            matches!(x.read_to_end(1).await, Err(Error::BodyTooLarge))
                        };
                        let read = x.read(&mut [0; 1]).await.is_err();
                        let chunk = x.read_chunk().await.is_err();
                        let rest = x.read_to_end(16).await.is_err();
                        let empty = x.read(&mut []).await.is_err();
                        tx.send([initial, read, chunk, rest, empty, x.trailers().is_none()])
                            .unwrap();
                        Ok(())
                    }
                },
            ))
            .ok()
            .unwrap();
        let mut peer = TcpStream::connect(addr).unwrap();
        peer.write_all(input).unwrap();
        let got = rx.recv_timeout(Duration::from_secs(5));
        drop(peer);
        stop.cancel();
        rt.block_on(servers.join_next())
            .unwrap()
            .1
            .unwrap()
            .unwrap();
        assert_eq!(got.unwrap(), [true; 6], "{protocol:?}, early={early}");
    }
}
