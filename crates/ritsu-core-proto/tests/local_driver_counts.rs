//! One process per sample. See perf/local_driver.py. The echo peer is outside the counters.
#![cfg(all(unix, not(miri)))]
use ritsu_core_proto::{runtime::LocalExecutor, source::sleep};
use std::{hint::black_box, net::TcpStream, time::Duration};

fn run(arm: &str, work: &str, count: usize, peer: &str) {
    let delay = Duration::from_millis(1);
    macro_rules! sample {
        ($executor:expr, $stream:ty, $sleep:path) => {{
            let executor = $executor;
            match work {
                "root" => {
                    for i in 0..count {
                        assert_eq!(executor.run_until(async { black_box(i) }), i);
                    }
                }
                "spawn" => {
                    for i in 0..count {
                        let task = executor.spawn_local(async move { black_box(i) });
                        assert_eq!(executor.run_until(task).unwrap(), i);
                    }
                }
                "tcp" => executor.run_until(async {
                    let socket = TcpStream::connect(peer).unwrap();
                    socket.set_nodelay(true).unwrap();
                    let mut socket = <$stream>::from_std(socket).unwrap();
                    for i in 0..count {
                        let byte = [i as u8];
                        socket.write_all(&byte).await.unwrap();
                        let mut reply = [0];
                        socket.read_exact(&mut reply).await.unwrap();
                        assert_eq!(reply, byte);
                    }
                }),
                "sleep" => executor.run_until(async {
                    for _ in 0..count {
                        $sleep(delay).await;
                    }
                }),
                _ => panic!("unknown operation"),
            }
        }};
    }
    match arm {
        "default" => sample!(
            ritsu::LocalExecutor::new(),
            ritsu::io::TcpStream,
            ritsu::time::sleep
        ),
        "worker" => sample!(
            {
                let executor = ritsu::LocalExecutor::with_io_driver(ritsu::io::IoDriver::Worker);
                assert!(
                    executor.polls_io(),
                    "Worker control fell back to the reactor"
                );
                executor
            },
            ritsu::io::TcpStream,
            ritsu::time::sleep
        ),
        "caller" => sample!(
            LocalExecutor::new(),
            ritsu_core_proto::net::TcpStream,
            sleep
        ),
        "foreign" => sample!(
            ritsu::LocalExecutor::new(),
            ritsu_core_proto::net::TcpStream,
            sleep
        ),
        _ => panic!("unknown control"),
    }
}

#[test]
#[ignore = "Linux counter harness only"]
fn sample() {
    let get = |name| std::env::var(name).unwrap();
    run(
        &get("ARM"),
        &get("WORK"),
        get("COUNT").parse().unwrap(),
        &get("PEER"),
    );
}

#[test]
fn controls_complete_the_same_work() {
    for arm in ["default", "worker", "caller", "foreign"] {
        for work in ["root", "spawn", "sleep"] {
            run(arm, work, 2, "");
        }
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let peer = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = stream.try_clone().unwrap();
            assert_eq!(std::io::copy(&mut reader, &mut stream).unwrap(), 2);
        });
        run(arm, "tcp", 2, &address.to_string());
        peer.join().unwrap();
    }
}
