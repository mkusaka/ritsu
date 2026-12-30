//! Foreign waits inside the last running turn. No other executor drives the runtime.
#![cfg(not(miri))]
#[cfg(unix)]
use ritsu_core_proto::net::TcpListener;
use ritsu_core_proto::{runtime::Builder, source::sleep};
#[cfg(unix)]
use std::net::TcpStream;
use std::{
    future::Future,
    pin::pin,
    sync::{mpsc, Arc},
    task::{Context, Wake, Waker},
    thread,
    time::{Duration, Instant},
};

const BOUND: Duration = Duration::from_millis(20);
const LIMIT: Duration = Duration::from_secs(5);

struct Flag(mpsc::Sender<()>);
impl Wake for Flag {
    fn wake(self: Arc<Self>) {
        let _ = self.0.send(());
    }
}

// The longest wait for a wake. A lost wake fails at LIMIT.
fn foreign_block_on<F: Future>(future: F, ready: impl FnOnce()) -> (F::Output, Duration) {
    let (send, woken) = mpsc::channel();
    let waker = Waker::from(Arc::new(Flag(send)));
    let mut cx = Context::from_waker(&waker);
    let mut future = pin!(future);
    assert!(future.as_mut().poll(&mut cx).is_pending());
    ready();
    let mut longest = Duration::ZERO;
    loop {
        let start = Instant::now();
        woken.recv_timeout(LIMIT).expect("a wake was lost");
        longest = longest.max(start.elapsed());
        if let std::task::Poll::Ready(value) = future.as_mut().poll(&mut cx) {
            return (value, longest);
        }
    }
}

// The lookout needs up to 17 ms, so a busy machine can delay one attempt past the bound.
fn served(workers: usize, test: fn() -> Duration) {
    assert!(
        (0..5).any(|_| blocked(workers, test) <= BOUND),
        "no service within 20 ms"
    );
}

fn blocked(workers: usize, test: fn() -> Duration) -> Duration {
    let runtime = Builder::new(workers).build().unwrap();
    let mut others = Vec::new();
    for _ in 1..workers {
        let (started, running) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let task = runtime.spawn(async move {
            started.send(()).unwrap();
            wait.recv_timeout(LIMIT).unwrap();
        });
        running.recv_timeout(LIMIT).unwrap();
        others.push((release, task));
    }
    let result = runtime.block_on(runtime.spawn(async move { test() }));
    for (release, task) in others {
        release.send(()).unwrap();
        runtime.block_on(task).unwrap();
    }
    result.unwrap()
}

macro_rules! cases {
    ($name:ident, $workers:expr) => {
        mod $name {
            use super::*;

            #[test]
            fn a_blocked_worker_delays_a_timer_but_does_not_lose_it() {
                served($workers, || {
                    foreign_block_on(sleep(Duration::from_millis(2)), || {}).1
                });
            }

            #[cfg(unix)]
            #[test]
            fn a_foreign_block_on_inside_a_task_makes_progress() {
                served($workers, || {
                    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
                    let address = listener.local_addr().unwrap();
                    let (send, wait) = mpsc::channel();
                    let peer = thread::spawn(move || {
                        wait.recv_timeout(LIMIT).unwrap();
                        TcpStream::connect(address).unwrap()
                    });
                    let (socket, wait) =
                        foreign_block_on(listener.accept(), || send.send(()).unwrap());
                    socket.unwrap();
                    peer.join().unwrap();
                    wait
                });
            }
        }
    };
}

cases!(one, 1);
cases!(two, 2);
cases!(eight, 8);

// The worker leaving the event queue blocks before it can return to it.
#[cfg(unix)]
#[test]
fn a_sleeper_takes_over_an_existing_socket() {
    let runtime = Builder::new(2).build().unwrap();
    let (send, wait) = mpsc::channel();
    let task = runtime.spawn(async move {
        let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
        send.send(listener.local_addr().unwrap()).unwrap();
        let _first = listener.accept().await.unwrap();
        foreign_block_on(listener.accept(), || {
            send.send(listener.local_addr().unwrap()).unwrap()
        })
        .0
        .unwrap();
    });
    let address = wait.recv_timeout(LIMIT).unwrap();
    thread::sleep(Duration::from_millis(100));
    let _first = TcpStream::connect(address).unwrap();
    let _second = TcpStream::connect(wait.recv_timeout(LIMIT).unwrap()).unwrap();
    runtime.block_on(task).unwrap();
}

#[test]
fn out_of_rest_without_a_worker_watcher_and_drop_inside_the_turn() {
    let runtime = Builder::new(1).watch(None).build().unwrap();
    let spawner = runtime.spawner();
    thread::sleep(Duration::from_millis(100));
    let task = spawner.spawn(async move {
        foreign_block_on(sleep(Duration::from_millis(2)), || {});
        drop(runtime);
    });
    let (send, wait) = mpsc::channel();
    thread::spawn(move || {
        send.send(ritsu_core_proto::runtime::block_on(task))
            .unwrap()
    });
    wait.recv_timeout(LIMIT).unwrap().unwrap();
}
