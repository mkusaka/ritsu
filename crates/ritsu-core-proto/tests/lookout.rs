//! Foreign waits inside the last running turn. No other executor drives the runtime.
#![cfg(not(miri))]
use ritsu_core_proto::{net::TcpListener, runtime::Builder, source::sleep};
use std::{
    future::Future,
    net::TcpStream,
    pin::pin,
    sync::{mpsc, Arc},
    task::{Context, Wake, Waker},
    thread,
    time::Duration,
};

const BOUND: Duration = Duration::from_millis(20);
const LIMIT: Duration = Duration::from_secs(5);

struct Flag(mpsc::Sender<()>);
impl Wake for Flag {
    fn wake(self: Arc<Self>) {
        let _ = self.0.send(());
    }
}

fn foreign_block_on<F: Future>(future: F, ready: impl FnOnce()) -> F::Output {
    let (send, woken) = mpsc::channel();
    let waker = Waker::from(Arc::new(Flag(send)));
    let mut cx = Context::from_waker(&waker);
    let mut future = pin!(future);
    assert!(future.as_mut().poll(&mut cx).is_pending());
    ready();
    loop {
        woken.recv_timeout(BOUND).expect("no service within 20 ms");
        if let std::task::Poll::Ready(value) = future.as_mut().poll(&mut cx) {
            return value;
        }
    }
}

fn blocked(workers: usize, test: impl FnOnce() + Send + 'static) {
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
    result.unwrap();
}

macro_rules! cases {
    ($name:ident, $workers:expr) => {
        mod $name {
            use super::*;

            #[test]
            fn a_blocked_worker_delays_a_timer_but_does_not_lose_it() {
                blocked($workers, || {
                    foreign_block_on(sleep(Duration::from_millis(2)), || {})
                });
            }

            #[test]
            fn a_foreign_block_on_inside_a_task_makes_progress() {
                blocked($workers, || {
                    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).unwrap();
                    let address = listener.local_addr().unwrap();
                    let (send, wait) = mpsc::channel();
                    let peer = thread::spawn(move || {
                        wait.recv_timeout(LIMIT).unwrap();
                        TcpStream::connect(address).unwrap()
                    });
                    let _socket =
                        foreign_block_on(listener.accept(), || send.send(()).unwrap()).unwrap();
                    peer.join().unwrap();
                });
            }
        }
    };
}

cases!(one, 1);
cases!(two, 2);
cases!(eight, 8);
