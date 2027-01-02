//! Loopback HTTP/1.1 debug fixture. `faults` and `clean` run three requests; `bench` serves until stdin.
#[cfg(unix)]
mod demo {
    use ritsu::sync::Mutex;
    use ritsu_core_proto::{
        net::{TcpListener, TcpStream},
        runtime::{Builder, Spawner},
        time::sleep,
    };
    use ritsu_http::{proto::Status, Response, ServerConfig, ServerConnection};
    use std::{
        io::{BufRead, Read, Write},
        sync::{mpsc, Arc},
        time::{Duration, Instant},
    };

    const BODY: &str = "debug fixture: 0123456789abcdef0123456789abcdef0123456789abcdef01";
    const LONG: Duration = Duration::from_millis(80);

    #[cfg(feature = "runtime-debug")]
    use ritsu_core_proto::debug::named;
    #[cfg(not(feature = "runtime-debug"))]
    fn named<F>(_: &'static str, future: F) -> F {
        future
    }

    async fn answer(stream: TcpStream, mode: usize, faults: bool, lock: Arc<Mutex<()>>) {
        stream.set_nodelay(true).unwrap();
        ServerConnection::new(stream, ServerConfig::default())
            .run(&|mut request| {
                let lock = lock.clone();
                async move {
                    if mode == 3 {
                        // Price one ordinary application acquisition per benchmark reply.
                        drop(lock.lock().await);
                    } else if faults {
                        match mode {
                            0 => sleep(LONG).await,
                            1 => {
                                let _guard = lock.lock().await;
                            }
                            _ => {
                                let end = Instant::now() + Duration::from_millis(50);
                                while Instant::now() < end {
                                    std::hint::spin_loop();
                                }
                            }
                        }
                    }
                    request.respond(Response::text(Status::OK, BODY)).await
                }
            })
            .await
            .unwrap();
    }

    pub fn main() {
        let mode = std::env::args().nth(1).unwrap_or_else(|| "faults".into());
        assert!(matches!(mode.as_str(), "faults" | "clean" | "bench"));
        let faults = mode == "faults";
        let bench = mode == "bench";
        #[cfg(feature = "runtime-debug")]
        if bench {
            ritsu_core_proto::debug::start();
        }
        let runtime = Builder::new(2).build().unwrap();
        let lock = Arc::new(Mutex::new(()));
        if faults {
            let lock = lock.clone();
            let (acquired, confirm) = mpsc::channel();
            runtime
                .spawn(named("holds cache lock", async move {
                    let _guard = lock.lock().await;
                    acquired.send(()).unwrap();
                    sleep(Duration::from_millis(160)).await;
                }))
                .detach();
            confirm.recv_timeout(Duration::from_secs(3)).unwrap();
        }
        let listen = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
        let address = listen.local_addr().unwrap();
        let server = runtime.spawn(async move {
            let spawner = Spawner::current().unwrap();
            for route in 0..if bench { usize::MAX } else { 3 } {
                let stream = listen.accept().await.unwrap();
                let lock = lock.clone();
                match route {
                    0 if !bench => spawner
                        .spawn(named("slow handler", answer(stream, 0, faults, lock)))
                        .detach(),
                    1 if !bench => spawner
                        .spawn(named("waits for cache", answer(stream, 1, faults, lock)))
                        .detach(),
                    2 if !bench => spawner
                        .spawn(named("CPU hog handler", answer(stream, 2, faults, lock)))
                        .detach(),
                    _ => spawner.spawn(answer(stream, 3, false, lock)).detach(),
                }
            }
        });
        if bench {
            println!("listening {address}");
            std::io::stdout().flush().unwrap();
            let _ = std::io::stdin().lock().lines().next();
        } else {
            let mut peers = Vec::new();
            for _ in 0..3 {
                let mut peer = std::net::TcpStream::connect(address).unwrap();
                peer.set_read_timeout(Some(Duration::from_secs(4))).unwrap();
                peer.write_all(b"GET / HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                    .unwrap();
                peers.push(peer);
            }
            for mut peer in peers {
                let mut reply = String::new();
                peer.read_to_string(&mut reply).unwrap();
                assert!(
                    reply.starts_with("HTTP/1.1 200") && reply.ends_with(BODY),
                    "{reply}"
                );
            }
            runtime.block_on(server).unwrap();
        }
    }
}

fn main() {
    #[cfg(unix)]
    demo::main();
}
