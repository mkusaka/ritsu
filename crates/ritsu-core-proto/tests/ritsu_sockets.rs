//! Sockets of `ritsu` in tasks of this core. They report to the driver of `ritsu`, which wakes a
//! task as any other thread does. On Windows there are no others.
#![cfg(not(miri))]
use ritsu::io::{TcpListener, TcpStream, UdpSocket};
use ritsu_core_proto::{
    runtime::{Builder, Runtime, Spawner},
    source::sleep,
    task::JoinError,
};
use std::{
    net::SocketAddr,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const LONG: Duration = Duration::from_secs(60);

/// Ends the process instead of waiting forever.
fn with(workers: usize, test: impl FnOnce(&Runtime)) {
    let (ended, wait) = mpsc::channel::<()>();
    thread::spawn(move || {
        if wait.recv_timeout(LONG) == Err(mpsc::RecvTimeoutError::Timeout) {
            eprintln!("no progress within {LONG:?}");
            std::process::abort();
        }
    });
    let runtime = Builder::new(workers).build().unwrap();
    test(&runtime);
    runtime.shutdown(LONG).unwrap();
    drop(ended);
}

fn any_port() -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], 0))
}

/// Answers every connection in a task of its own.
fn serve(runtime: &Runtime) -> SocketAddr {
    let listener = TcpListener::bind(any_port()).unwrap();
    let address = listener.local_addr().unwrap();
    let server = async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let echo = async move {
                let mut buffer = [0; 1000];
                while let Ok(count @ 1..) = stream.read(&mut buffer).await {
                    if stream.write_all(&buffer[..count]).await.is_err() {
                        return;
                    }
                }
            };
            Spawner::current().unwrap().spawn(echo).detach();
        }
    };
    runtime.spawn(server).detach();
    address
}

async fn exchange(stream: &mut TcpStream, size: usize) {
    let sent: Vec<_> = (0..size).map(|at| at as u8).collect();
    let mut back = vec![0; size];
    // Smaller than the buffers of the system, so that nobody waits for the other.
    for (sent, back) in sent.chunks(4000).zip(back.chunks_mut(4000)) {
        stream.write_all(sent).await.unwrap();
        stream.read_exact(back).await.unwrap();
    }
    assert!(back == sent);
}

#[test]
fn many_connections_echo_all_bytes() {
    for workers in [1, 3] {
        with(workers, |runtime| {
            let address = serve(runtime);
            let clients: Vec<_> = (1..=20)
                .map(|id| {
                    runtime.spawn(async move {
                        let mut stream = TcpStream::connect(address).await.unwrap();
                        for size in [1, 999, 1001, id * 5000] {
                            exchange(&mut stream, size).await;
                        }
                    })
                })
                .collect();
            for client in clients {
                runtime.block_on(client).unwrap();
            }
        });
    }
}

#[test]
fn datagrams_reach_a_task_that_waits() {
    with(2, |runtime| {
        let server = UdpSocket::bind(any_port()).unwrap();
        let address = server.local_addr().unwrap();
        let received = runtime.spawn(async move {
            let mut buffer = [0; 10];
            let (count, _) = server.recv_from(&mut buffer).await.unwrap();
            buffer[..count].to_vec()
        });
        runtime.block_on(async {
            sleep(Duration::from_millis(20)).await;
            let client = UdpSocket::bind(any_port()).unwrap();
            assert_eq!(client.send_to(b"hello", address).await.unwrap(), 5);
        });
        assert_eq!(runtime.block_on(received).unwrap(), b"hello");
    });
}

#[test]
fn a_blocked_worker_does_not_hold_up_the_sockets() {
    with(2, |runtime| {
        let mut stream = {
            let address = serve(runtime);
            runtime.block_on(TcpStream::connect(address)).unwrap()
        };
        runtime.block_on(exchange(&mut stream, 10));
        let (started, running) = mpsc::channel();
        let (release, gate) = mpsc::channel::<()>();
        let blocked = runtime.spawn(async move {
            started.send(()).unwrap();
            gate.recv_timeout(LONG).unwrap();
        });
        running.recv_timeout(LONG).unwrap();
        runtime.block_on(async {
            for _ in 0..100 {
                exchange(&mut stream, 10).await;
            }
        });
        release.send(()).unwrap();
        runtime.block_on(blocked).unwrap();
    });
}

#[test]
fn a_task_that_waits_for_a_socket_ends_with_the_runtime() {
    let runtime = Builder::new(2).build().unwrap();
    let (send, socket) = mpsc::channel();
    let waiting = runtime.spawn(async move {
        let listener = TcpListener::bind(any_port()).unwrap();
        send.send(listener.local_addr().unwrap()).unwrap();
        listener.accept().await.map(drop)
    });
    let address = socket.recv_timeout(LONG).unwrap();
    runtime.shutdown(LONG).unwrap();
    // Its socket is closed, so the port can be used again.
    std::net::TcpListener::bind(address).unwrap();
    let other = Builder::new(1).build().unwrap();
    let ended = other.block_on(waiting);
    assert!(matches!(ended, Err(JoinError::Cancelled)));
}

/// On every system, and with the same promise: never early. How late depends on the system.
#[test]
fn timers_never_fire_early_and_none_is_forgotten() {
    with(2, |runtime| {
        let begin = Instant::now();
        let tasks: Vec<_> = (0..200u64)
            .map(|id| {
                runtime.spawn(async move {
                    let wait = Duration::from_micros(id * 500);
                    let begin = Instant::now();
                    sleep(wait).await;
                    let late = begin.elapsed().checked_sub(wait);
                    late.expect("a timer fired early")
                })
            })
            .collect();
        let mut late: Vec<_> = (tasks.into_iter())
            .map(|task| runtime.block_on(task).unwrap())
            .collect();
        late.sort();
        println!("late: median {:?}, most {:?}", late[100], late[199]);
        // One that was forgotten would only fire at the end of the runtime.
        assert!(begin.elapsed() < LONG / 2);
        // An earlier timer replaces the one that a worker already waits for.
        let far = runtime.spawn(sleep(LONG));
        thread::sleep(Duration::from_millis(20));
        let begin = Instant::now();
        runtime
            .block_on(runtime.spawn(sleep(Duration::from_millis(5))))
            .unwrap();
        assert!(begin.elapsed() < LONG / 2);
        drop(far);
    });
}
