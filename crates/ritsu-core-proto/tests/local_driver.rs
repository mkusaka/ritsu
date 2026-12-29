//! A registration must not depend on the previous caller returning.
#![cfg(all(unix, not(miri)))]
use ritsu_core_proto::{
    runtime::{block_on, Builder, LocalExecutor},
    source::{sleep, Io},
};
use std::{
    future::{poll_fn, Future},
    io::{Read, Write},
    os::unix::net::UnixStream,
    sync::mpsc,
    task::Poll,
    time::Duration,
};

#[test]
fn cancelled_read_moves_while_first_queue_is_idle() {
    let (stream, mut peer) = UnixStream::pair().unwrap();
    stream.set_nonblocking(true).unwrap();
    let io = Io::new(stream);
    let first = Builder::new(1).watch(None).build().unwrap();
    let (ready, started) = mpsc::channel();
    let (_release, resume) = mpsc::channel::<()>();
    let _busy = first.spawn(async move {
        ready.send(()).unwrap();
        let _ = resume.recv_timeout(Duration::from_secs(10));
    });
    started.recv_timeout(Duration::from_secs(5)).unwrap();
    let read = || io.read_with(|mut s| s.read(&mut [0]));
    let mut cancelled = Box::pin(read());
    first.block_on(poll_fn(|cx| {
        assert!(cancelled.as_mut().poll(cx).is_pending());
        Poll::Ready(())
    }));
    drop(cancelled);
    let second = Builder::new(1).build().unwrap();
    let mut next = Box::pin(read());
    let mut limit = Box::pin(sleep(Duration::from_secs(2)));
    let mut send = true;
    second.block_on(poll_fn(|cx| {
        if let Poll::Ready(n) = next.as_mut().poll(cx) {
            assert_eq!(n.unwrap(), 1);
            return Poll::Ready(());
        }
        if std::mem::take(&mut send) {
            peer.write_all(b"x").unwrap();
        }
        assert!(
            limit.as_mut().poll(cx).is_pending(),
            "second reader stranded"
        );
        Poll::Pending
    }));
}

fn bounded(test: impl FnOnce() + Send + 'static) {
    let (tx, rx) = mpsc::channel();
    let owner = std::thread::spawn(move || {
        test();
        tx.send(()).unwrap();
    });
    let done = rx.recv_timeout(Duration::from_secs(10));
    if !matches!(done, Err(mpsc::RecvTimeoutError::Timeout)) {
        owner.join().unwrap();
    }
    done.expect("local driver did not finish");
}

#[test]
fn move_after_cancel_with_first_local_idle_or_closed() {
    bounded(|| {
        for close in [false, true] {
            let (stream, mut peer) = UnixStream::pair().unwrap();
            stream.set_nonblocking(true).unwrap();
            let io = Io::new(stream);
            let first = LocalExecutor::new();
            let second = LocalExecutor::new();
            let read = || io.read_with(|mut s| s.read(&mut [0]));
            let mut cancelled = Box::pin(read());
            first.run_until(poll_fn(|cx| {
                assert!(cancelled.as_mut().poll(cx).is_pending());
                Poll::Ready(())
            }));
            drop(cancelled);
            let _keep = (!close).then_some(first);
            let mut next = Box::pin(read());
            second.run_until(poll_fn(|cx| {
                assert!(next.as_mut().poll(cx).is_pending());
                Poll::Ready(())
            }));
            peer.write_all(b"x").unwrap();
            assert_eq!(second.run_until(next).unwrap(), 1);
            drop(peer);
            assert_eq!(second.run_until(read()).unwrap(), 0);
        }
    });
}

#[test]
fn a_pending_read_can_return_home_without_cancelling_a_foreign_reader() {
    bounded(|| {
        let (stream, mut peer) = UnixStream::pair().unwrap();
        stream.set_nonblocking(true).unwrap();
        let io = Io::new(stream);
        let first = LocalExecutor::new();
        let second = LocalExecutor::new();
        let read = || Box::pin(io.read_with(|mut s| s.read(&mut [0])));
        let mut moving = read();
        let mut other = read();
        for executor in [&first, &second, &first] {
            executor.run_until(poll_fn(|cx| {
                assert!(moving.as_mut().poll(cx).is_pending());
                Poll::Ready(())
            }));
        }
        second.run_until(poll_fn(|cx| {
            assert!(other.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        }));
        drop(moving);
        drop(first);
        peer.write_all(b"x").unwrap();
        assert_eq!(second.run_until(other).unwrap(), 1);
    });
}

#[test]
fn nested_roots_restore_the_driver_and_move_a_pending_timer() {
    bounded(|| {
        let outer = LocalExecutor::new();
        let mut timer = Box::pin(sleep(Duration::from_secs(1)));
        outer.run_until(poll_fn(|cx| {
            assert!(timer.as_mut().poll(cx).is_pending());
            Poll::Ready(())
        }));
        outer.run_until(async {
            block_on(timer);
            assert!(std::panic::catch_unwind(|| block_on(async { panic!("inner") })).is_err());
            sleep(Duration::from_millis(1)).await;
        });
        // The present executor is foreign to the prototype.
        ritsu::LocalExecutor::new().run_until(sleep(Duration::from_millis(1)));
    });
}

#[test]
fn busy_fifo_drives_the_queue_and_shutdown_drops_local_jobs_here() {
    bounded(|| {
        use std::{cell::Cell, rc::Rc};
        let executor = LocalExecutor::new();
        let turns = Rc::new(Cell::new(0usize));
        let count = turns.clone();
        executor
            .spawn_local(poll_fn(move |cx| {
                count.set(count.get() + 1);
                cx.waker().wake_by_ref();
                Poll::<()>::Pending
            }))
            .detach();
        assert!(executor.tick());
        let task = executor.spawn_local(async {
            sleep(Duration::from_millis(2)).await;
            7
        });
        assert_eq!(executor.run_until(task).unwrap(), 7);
        assert!(turns.get() > 1);
        drop(executor);
        assert_eq!(Rc::strong_count(&turns), 1);
    });
}

#[test]
fn remote_cancel_and_late_wake_cannot_destroy_a_job_off_owner() {
    bounded(|| {
        use std::rc::Rc;
        let owner = LocalExecutor::new();
        let value = Rc::new(());
        let held = value.clone();
        let (tx, rx) = mpsc::channel();
        let task = owner.spawn_local(poll_fn(move |cx| {
            let _keep = &held;
            tx.send(cx.waker().clone()).unwrap();
            Poll::<()>::Pending
        }));
        assert!(owner.tick());
        let wake = rx.recv().unwrap();
        let cancel = task.abort_handle();
        let sender = std::thread::spawn(move || {
            cancel.abort();
            wake.wake();
        });
        drop(owner);
        sender.join().unwrap();
        assert!(block_on(task).unwrap_err().is_cancelled());
        assert_eq!(Rc::strong_count(&value), 1);
    });
}

#[test]
fn foreign_wake_interrupts_a_caller_waiting_in_the_kernel() {
    bounded(|| {
        let (tx, rx) = mpsc::channel();
        let sender = std::thread::spawn(move || {
            let waker: std::task::Waker = rx.recv().unwrap();
            waker.wake();
        });
        let mut sent = false;
        let mut timer = Box::pin(sleep(Duration::from_secs(60)));
        block_on(poll_fn(|cx| {
            assert!(timer.as_mut().poll(cx).is_pending());
            if sent {
                return Poll::Ready(());
            }
            sent = true;
            tx.send(cx.waker().clone()).unwrap();
            Poll::Pending
        }));
        sender.join().unwrap();
    });
}
