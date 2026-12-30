#![cfg(not(miri))]
use ritsu_core_proto::{runtime::block_on, source::sleep, LocalExecutor};
use std::{
    future::{poll_fn, Future},
    task::Poll,
    time::Duration,
};

#[test]
fn moved_timer_and_nested_unwind() {
    let a = LocalExecutor::new();
    let b = LocalExecutor::new();
    let mut timer = std::pin::pin!(sleep(Duration::from_millis(10)));
    a.run_until(poll_fn(|cx| {
        let _ = timer.as_mut().poll(cx);
        Poll::Ready(())
    }));
    b.run_until(async {
        timer.await;
        block_on(sleep(Duration::from_millis(1)));
        a.run_until(sleep(Duration::from_millis(1)));
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            a.run_until(async {
                panic!("inner");
            });
        }));
        assert!(result.is_err());
        sleep(Duration::from_millis(1)).await;
    });
    block_on(sleep(Duration::from_millis(1)));
}

#[test]
fn busy_root_serves_timer() {
    let owner = LocalExecutor::new();
    let done = std::rc::Rc::new(std::cell::Cell::new(false));
    let child = done.clone();
    owner
        .spawn_local(async move {
            sleep(Duration::from_millis(1)).await;
            child.set(true);
        })
        .detach();
    owner.run_until(poll_fn(|cx| {
        if done.get() {
            Poll::Ready(())
        } else {
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    }));
}

#[cfg(unix)]
mod moved {
    use super::*;
    use ritsu_core_proto::source::Io;
    use std::{
        io::{Read, Write},
        os::unix::net::UnixStream,
    };

    #[test]
    fn local_and_foreign_reads() {
        for local_first in [true, false] {
            check_reads(local_first);
        }
    }

    fn check_reads(local_first: bool) {
        let (socket, peer) = UnixStream::pair().unwrap();
        socket.set_nonblocking(true).unwrap();
        let socket = Io::new(socket);
        let wait = || {
            let mut sent = false;
            let mut read = socket.read_with(|mut fd| fd.read(&mut [0]));
            let mut writer = &peer;
            poll_fn(move |cx| {
                let result = std::pin::Pin::new(&mut read).poll(cx);
                if !sent {
                    assert!(result.is_pending());
                    writer.write_all(&[1]).unwrap();
                    sent = true;
                }
                result
            })
        };
        if local_first {
            assert_eq!(LocalExecutor::new().run_until(wait()).unwrap(), 1);
        }
        assert_eq!(block_on(wait()).unwrap(), 1);
    }

    fn transfer(busy: bool, close: bool) {
        let (socket, mut peer) = UnixStream::pair().unwrap();
        socket.set_nonblocking(true).unwrap();
        let socket = Io::new(socket);
        let read = || socket.read_with(|mut fd| fd.read(&mut [0]));
        let a = LocalExecutor::new();
        a.run_until(poll_fn(|cx| {
            assert!(std::pin::pin!(read()).poll(cx).is_pending());
            Poll::Ready(())
        }));
        let a = (!close).then_some(a);
        std::thread::scope(|scope| {
            let (done, wait) = std::sync::mpsc::channel::<()>();
            let (start, go) = std::sync::mpsc::channel();
            let b = scope.spawn(move || {
                go.recv().unwrap();
                let b = LocalExecutor::new();
                let mut read = std::pin::pin!(read());
                let mut watchdog =
                    std::pin::pin!(ritsu::time::Timer::after(Duration::from_secs(5)));
                let mut sent = false;
                let received = b
                    .run_until(poll_fn(|cx| {
                        assert!(watchdog.as_mut().poll(cx).is_pending(), "missed wake");
                        if !sent {
                            assert!(read.as_mut().poll(cx).is_pending());
                            peer.write_all(&[42]).unwrap();
                            sent = true;
                            return Poll::Pending;
                        }
                        read.as_mut().poll(cx)
                    }))
                    .unwrap();
                assert_eq!(received, 1);
                drop(done);
            });
            if busy {
                a.as_ref().unwrap().run_until(async {
                    start.send(()).unwrap();
                    let _ = wait.recv();
                });
            } else {
                start.send(()).unwrap();
            }
            b.join().unwrap();
        });
    }

    #[test]
    fn idle() {
        transfer(false, false);
    }
    #[test]
    fn busy() {
        transfer(true, false);
    }
    #[test]
    fn dropped() {
        transfer(false, true);
    }
}
