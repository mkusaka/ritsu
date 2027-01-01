//! Wakers of a caller that panic or call back into the runtime.
#![cfg(all(unix, not(miri)))]
use ritsu_core_proto::{
    runtime::{Builder, Runtime},
    source::{sleep, Io},
};
use std::{
    future::{poll_fn, Future},
    io::{self, Read, Write},
    os::unix::net::UnixStream,
    pin::{pin, Pin},
    sync::{
        atomic::{AtomicUsize, Ordering::SeqCst},
        mpsc, Arc, Mutex,
    },
    task::{Context, Poll, Wake, Waker},
    time::Duration,
};

const LIMIT: Duration = Duration::from_secs(10);

/// Calls what it holds in the thread that wakes it.
struct Hook(Box<dyn Fn() + Send + Sync>);
impl Wake for Hook {
    fn wake(self: Arc<Self>) {
        (self.0)()
    }
}

fn waker(wake: impl Fn() + Send + Sync + 'static) -> Waker {
    Waker::from(Arc::new(Hook(Box::new(wake))))
}

fn source() -> (Arc<Io<UnixStream>>, UnixStream) {
    let (socket, peer) = UnixStream::pair().unwrap();
    socket.set_nonblocking(true).unwrap();
    (Arc::new(Io::new(socket)), peer)
}

type Read1 = Pin<Box<dyn Future<Output = io::Result<usize>> + Send>>;

fn read(source: Arc<Io<UnixStream>>) -> Read1 {
    Box::pin(async move {
        let mut byte = [0];
        source.read_with(|mut socket| socket.read(&mut byte)).await
    })
}

/// Poll once with a waker of the caller and keep the future.
async fn park(future: &mut Read1, waker: Waker) {
    poll_fn(|_| {
        assert!(future
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        Poll::Ready(())
    })
    .await
}

/// The runtime still delivers a socket event and a timer.
async fn works() {
    let (source, mut peer) = source();
    let mut pending = read(source);
    peer.write_all(b"x").unwrap();
    assert_eq!(pending.as_mut().await.unwrap(), 1);
    sleep(Duration::from_millis(20)).await;
}

fn run<F>(test: F)
where
    F: Future<Output = ()> + Send + 'static,
{
    let (done, result) = mpsc::channel();
    std::thread::spawn(move || {
        let runtime: Runtime = Builder::new(1).build().unwrap();
        runtime.block_on(runtime.spawn(test)).unwrap();
        runtime.shutdown(LIMIT).unwrap();
        done.send(()).unwrap();
    });
    result.recv_timeout(LIMIT).expect("the test did not end");
}

#[test]
fn a_socket_waker_that_panics_stops_neither_the_next_waiter_nor_the_runtime() {
    run(async {
        let (source, mut peer) = source();
        let (mut hostile, mut good) = (read(source.clone()), read(source));
        let (woken, wakes) = mpsc::channel();
        park(
            &mut hostile,
            waker(move || {
                woken.send(()).unwrap();
                panic!("the waker of a user");
            }),
        )
        .await;
        let calm = Arc::new(AtomicUsize::new(0));
        let count = calm.clone();
        park(
            &mut good,
            waker(move || {
                count.fetch_add(1, SeqCst);
            }),
        )
        .await;
        peer.write_all(b"ab").unwrap();
        wakes.recv_timeout(LIMIT).unwrap();
        works().await;
        // It comes after the panic, which takes as long as the report of it.
        while calm.load(SeqCst) == 0 {
            sleep(Duration::from_millis(1)).await;
        }
        assert_eq!(calm.load(SeqCst), 1);
        assert_eq!(good.as_mut().await.unwrap(), 1);
        assert_eq!(hostile.as_mut().await.unwrap(), 1);
    });
}

#[test]
fn a_timer_waker_that_panics_does_not_stop_the_runtime() {
    run(async {
        let (woken, wakes) = mpsc::channel();
        let hostile = waker(move || {
            woken.send(()).unwrap();
            panic!("the waker of a user");
        });
        let mut alarm = pin!(sleep(Duration::from_millis(5)));
        assert!(alarm
            .as_mut()
            .poll(&mut Context::from_waker(&hostile))
            .is_pending());
        works().await;
        wakes.recv_timeout(LIMIT).unwrap();
        works().await;
    });
}

#[test]
fn a_socket_waker_may_begin_a_read_and_drop_one_inside_of_the_wake() {
    run(async {
        let (source, mut peer) = source();
        let mut first = read(source.clone());
        let (woken, wakes) = mpsc::channel();
        let again = Mutex::new(Some(read(source.clone())));
        let kept = Arc::new(Mutex::new(None));
        let (slot, shared) = (kept.clone(), source);
        park(
            &mut first,
            waker(move || {
                if let Some(mut old) = again.lock().unwrap().take() {
                    let noop = waker(|| {});
                    let cx = &mut Context::from_waker(&noop);
                    let mut next = read(shared.clone());
                    // Either may take the byte.
                    let early = old.as_mut().poll(cx);
                    drop(old);
                    let late = next.as_mut().poll(cx);
                    *slot.lock().unwrap() = Some((early.is_ready(), late.is_ready()));
                    woken.send(()).unwrap();
                }
            }),
        )
        .await;
        peer.write_all(b"a").unwrap();
        wakes.recv_timeout(LIMIT).unwrap();
        assert!(kept.lock().unwrap().is_some());
        works().await;
    });
}
