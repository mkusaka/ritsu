use super::*;
use ritsu::time::timeout;
use ritsu_http::{HandlerId, HandlerStream, ServeReport};
use std::{future::pending, sync::mpsc, time::Duration};

const PROTOCOLS: [Protocol; 2] = [Protocol::Http11, Protocol::H2];

// Send one ordinary request independently of the runtime's application workers.
async fn request(addr: std::net::SocketAddr, protocol: Protocol, body: bool) -> TcpStream {
    let mut tcp = TcpStream::connect(addr).await.unwrap();
    let bytes = match (protocol, body) {
        (Protocol::H2, _) => &b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n\0\0\0\x04\0\0\0\0\0\0\0\x06\x01\x05\0\0\0\x01\x82\x86\x84\x01\x01x"[..],
        (_, true) => &b"POST / HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2\r\n\r\na"[..],
        _ => &b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n"[..],
    };
    tcp.write_all(bytes).await.unwrap();
    tcp
}

fn assert_clean(report: ServeReport, panics: u64) {
    assert_eq!(report.panicked_handlers, panics);
    assert!(report.running.is_empty(), "{report:?}");
    assert!(report.running_handlers.is_empty(), "{report:?}");
}

struct End(ritsu::channel::Sender<()>);
impl Drop for End {
    fn drop(&mut self) {
        self.0.try_send(()).unwrap();
    }
}

#[test]
fn grace_cut_joins_parked_handlers_without_reporting_stragglers() {
    let rt = Runtime::new(2, 32).unwrap();
    for protocol in PROTOCOLS {
        let (listener, addr) = bind();
        let stop = CancellationToken::new();
        let (started, ready) = ritsu::channel::bounded(1);
        let (ended, done) = ritsu::channel::bounded(1);
        let mut config = ServeConfig::default();
        config.grace = Duration::ZERO;
        let serve = serve_requests(
            listener,
            rt.spawner(),
            config,
            stop.clone(),
            move |tcp| async move { Ok((tcp, protocol)) },
            move |_| {
                let (started, ended) = (started.clone(), ended.clone());
                async move {
                    let _end = End(ended);
                    started.send(()).await.unwrap();
                    pending::<Result<(), Error>>().await
                }
            },
        );
        let (report, ()) = within(join(serve, async {
            let _peer = request(addr, protocol, false).await;
            ready.recv().await.unwrap();
            stop.cancel();
            // Keep the peer open through handler destruction.
            done.recv().await.unwrap();
        }));
        assert_clean(report.unwrap(), 0);
    }
}

#[test]
fn vanished_peers_end_handlers_and_panics_are_counted() {
    let rt = Runtime::new(2, 32).unwrap();
    for protocol in PROTOCOLS {
        for panic in [false, true] {
            let (listener, addr) = bind();
            let stop = CancellationToken::new();
            let (started, ready) = ritsu::channel::bounded(1);
            let (ended, done) = ritsu::channel::bounded(1);
            let serve = serve_requests(
                listener,
                rt.spawner(),
                ServeConfig::default(),
                stop.clone(),
                move |tcp| async move { Ok((tcp, protocol)) },
                move |mut x| {
                    let (started, ended) = (started.clone(), ended.clone());
                    async move {
                        let _end = End(ended);
                        started.send(()).await.unwrap();
                        assert!(!panic, "handler panic fixture");
                        if protocol == Protocol::Http11 {
                            x.read_to_end(8).await?;
                            unreachable!("peer sent an incomplete body");
                        }
                        pending::<Result<(), Error>>().await
                    }
                },
            );
            let (report, ()) = within(join(serve, async {
                let peer = request(addr, protocol, !panic).await;
                ready.recv().await.unwrap();
                if !panic {
                    drop(peer);
                    done.recv().await.unwrap();
                }
                stop.cancel();
            }));
            assert_clean(report.unwrap(), u64::from(panic));
        }
    }
}

#[test]
fn blocked_handler_is_reported_even_if_its_driver_can_be_destroyed() {
    for protocol in PROTOCOLS {
        // Keep the supervisor outside the worker that can block. Use two
        // workers so HTTP/2's handler need not share its driver's worker.
        let rt = Runtime::new(2, 32).unwrap();
        let (listener, addr) = bind();
        let stop = CancellationToken::new();
        let (started, ready) = ritsu::channel::bounded(1);
        let (release, blocked) = mpsc::channel();
        let blocked = std::sync::Arc::new(std::sync::Mutex::new(blocked));
        let mut config = ServeConfig::default();
        config.grace = Duration::ZERO;
        config.cleanup = Duration::from_millis(50);
        let serve = serve_requests(
            listener,
            rt.spawner(),
            config,
            stop.clone(),
            move |tcp| async move { Ok((tcp, protocol)) },
            move |_| {
                let (started, blocked) = (started.clone(), blocked.clone());
                async move {
                    started.send(()).await.unwrap();
                    // Watchdog so a failed fixture cannot strand the test process.
                    let _ = blocked.lock().unwrap().recv_timeout(Duration::from_secs(5));
                    Ok(())
                }
            },
        );
        let outcome = within(timeout(
            Duration::from_secs(3),
            join(serve, async {
                let peer = request(addr, protocol, false).await;
                let from = peer.local_addr().unwrap();
                ready.recv().await.unwrap();
                stop.cancel();
                (peer, from)
            }),
        ));
        let _ = release.send(());
        let (report, (_peer, from)) = outcome.expect("bounded shutdown");
        let report = report.unwrap();
        let [id] = &report.running_handlers[..] else {
            panic!("{report:?}");
        };
        let &HandlerId {
            connection,
            peer,
            stream,
            ..
        } = id;
        assert_eq!((connection, peer), (1, from));
        assert_eq!(
            stream,
            if protocol == Protocol::H2 {
                HandlerStream::Http2(1)
            } else {
                HandlerStream::Http1(1)
            }
        );
        assert_eq!(report.panicked_handlers, 0);
    }
}

// Stands for a destructor that never yields.
struct Stuck(std::sync::Arc<std::sync::Mutex<mpsc::Receiver<()>>>);
impl Drop for Stuck {
    fn drop(&mut self) {
        let _ = self.0.lock().unwrap().recv_timeout(Duration::from_secs(5));
    }
}

#[test]
fn a_handler_is_reported_while_its_destructor_blocks() {
    for protocol in PROTOCOLS {
        let rt = Runtime::new(2, 32).unwrap();
        let (listener, addr) = bind();
        let stop = CancellationToken::new();
        let (started, ready) = ritsu::channel::bounded(1);
        let (release, blocked) = mpsc::channel();
        let blocked = std::sync::Arc::new(std::sync::Mutex::new(blocked));
        let mut config = ServeConfig::default();
        config.grace = Duration::ZERO;
        config.cleanup = Duration::from_millis(50);
        let serve = serve_requests(
            listener,
            rt.spawner(),
            config,
            stop.clone(),
            move |tcp| async move { Ok((tcp, protocol)) },
            move |_| {
                let (started, blocked) = (started.clone(), blocked.clone());
                async move {
                    let _stuck = Stuck(blocked);
                    started.send(()).await.unwrap();
                    pending::<Result<(), Error>>().await
                }
            },
        );
        let outcome = within(timeout(
            Duration::from_secs(3),
            join(serve, async {
                let peer = request(addr, protocol, false).await;
                ready.recv().await.unwrap();
                stop.cancel();
                peer
            }),
        ));
        let _ = release.send(());
        let (report, _peer) = outcome.expect("bounded shutdown");
        let report = report.unwrap();
        let [id] = &report.running_handlers[..] else {
            panic!("{protocol:?}: {report:?}");
        };
        let expected = match protocol {
            Protocol::H2 => HandlerStream::Http2(1),
            _ => HandlerStream::Http1(1),
        };
        assert_eq!(id.stream, expected);
    }
}
