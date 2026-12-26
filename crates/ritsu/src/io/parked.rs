//! Controlled loopback comparison. Only a socket or the task's own
//! cooperative yield can wake a parked endpoint in this fixture.
use super::*;
use crate::{io::Stream, LocalExecutor};
use std::{cell::Cell, rc::Rc, thread, time::Instant};

#[derive(Clone, Copy, Debug)]
enum Mode {
    Shared,
    Dedicated,
    Parked,
    Interruptible,
}

async fn exchange(mut stream: Stream, client: bool, count: usize) -> Vec<u64> {
    let mut times = Vec::with_capacity(count);
    for i in 0..count + 256 {
        let sent = (i as u64).to_le_bytes();
        let mut received = [0; 8];
        let start = Instant::now();
        if client {
            stream.write_all(&sent).await.unwrap();
        }
        stream.read_exact(&mut received).await.unwrap();
        let ns = start.elapsed().as_nanos() as u64;
        assert_eq!(sent, received);
        if !client {
            stream.write_all(&received).await.unwrap();
        } else if i >= 256 {
            times.push(ns);
        }
    }
    times
}

fn endpoint(fd: TcpStream, client: bool, mode: Mode, count: usize) -> Vec<u64> {
    fd.set_nonblocking(true).unwrap();
    fd.set_nodelay(true).unwrap();
    let driver = match mode {
        Mode::Shared => Reactor::get(),
        _ => Reactor::create(),
    }
    .unwrap();
    let socket = Stream(Async::register(fd, driver.clone()).unwrap());
    // Isolate the cost of the interruptible single-root path. This arm
    // also skips local task dispatch, so it is not an eventfd-only delta.
    if let Mode::Interruptible = mode {
        return drive(&driver, exchange(socket, client, count));
    }
    let ex = LocalExecutor::new();
    let done = Rc::new(Cell::new(false));
    let signal = done.clone();
    let job = ex.spawn_local(async move {
        let times = exchange(socket, client, count).await;
        signal.set(true);
        times
    });
    match mode {
        Mode::Interruptible => unreachable!(),
        Mode::Shared => ex.run_until(job).unwrap(),
        Mode::Dedicated => {
            use rustix::event::{eventfd, EventfdFlags};
            let stop = eventfd(1, EventfdFlags::CLOEXEC).unwrap();
            let worker = driver.clone();
            let handle = thread::spawn(move || worker.run());
            let times = ex.run_until(job).unwrap();
            epoll::add(
                &driver.epoll,
                &stop,
                epoll::EventData::new_u64(0),
                Flags::IN,
            )
            .unwrap();
            handle.join().unwrap();
            times
        }
        Mode::Parked => {
            let mut events = Vec::with_capacity(256);
            let limit = Timespec {
                tv_sec: 5,
                tv_nsec: 0,
            };
            while !done.get() {
                if ex.tick() {
                    continue;
                }
                match epoll::wait(&driver.epoll, spare_capacity(&mut events), Some(&limit)) {
                    Err(Errno::INTR) => continue,
                    result => {
                        result.unwrap();
                    }
                }
                assert!(!events.is_empty(), "no socket event within five seconds");
                assert!(driver.dispatch(&mut events));
            }
            ex.run_until(job).unwrap()
        }
    }
}

#[test]
fn worker_epoll_placement() {
    let measure = std::env::var_os("RITSU_EPOLL_SAMPLE").is_some();
    let count = if measure { 4096 } else { 64 };
    let mut variants = [
        Mode::Shared,
        Mode::Dedicated,
        Mode::Parked,
        Mode::Interruptible,
    ];
    for round in 0..if measure { 12 } else { 1 } {
        for mode in variants {
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let server = listener.accept().unwrap().0;
            let peer = thread::spawn(move || endpoint(server, false, mode, count));
            let mut times = endpoint(client, true, mode, count);
            assert!(peer.join().unwrap().is_empty());
            assert_eq!(times.len(), count);
            times.sort_unstable();
            println!(
                "epoll_sample,{mode:?},{round},{count},{},{},{}",
                times[count / 2],
                times[count * 99 / 100],
                times[count * 999 / 1000]
            );
        }
        variants.rotate_left(1);
    }
}

use std::{
    future::Future,
    sync::atomic::{AtomicBool, Ordering},
    task::{Context, Poll, Wake, Waker},
    time::Duration,
};
#[path = "interrupt.rs"]
mod interrupt;

struct Root {
    fd: Weak<OwnedFd>,
    owner: thread::ThreadId,
    ready: interrupt::Ready,
}
impl Wake for Root {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref()
    }
    fn wake_by_ref(self: &Arc<Self>) {
        if !self.ready.notify(self.owner == thread::current().id()) {
            return;
        }
        if let Some(fd) = self.fd.upgrade() {
            loop {
                match rustix::io::write(&*fd, &1u64.to_ne_bytes()) {
                    Ok(8) | Err(Errno::AGAIN) => return,
                    Err(Errno::INTR) => continue,
                    other => panic!("unexpected interrupt write {other:?}"),
                }
            }
        }
    }
}

// A single root, with ownership of the interrupt descriptor independent
// of escaped wakers. The stop token is private to this test reactor.
fn drive<F: Future>(driver: &Reactor, future: F) -> F::Output {
    use rustix::event::{eventfd, EventfdFlags};
    let fd = Arc::new(eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK).unwrap());
    epoll::add(&driver.epoll, &*fd, epoll::EventData::new_u64(0), Flags::IN).unwrap();
    let root = Arc::new(Root {
        fd: Arc::downgrade(&fd),
        owner: thread::current().id(),
        ready: interrupt::Ready::initial(),
    });
    let waker = Waker::from(root.clone());
    let mut cx = Context::from_waker(&waker);
    let mut task = std::pin::pin!(future);
    let mut events = Vec::with_capacity(256);
    let limit = Timespec {
        tv_sec: 5,
        tv_nsec: 0,
    };
    // A self-waking root may also have an armed socket listener. Once
    // the burst ends, service a batch without consuming the pending bit.
    const BURST: u8 = 32;
    let mut remaining = BURST;
    let immediate = Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    loop {
        if remaining != 0 && root.ready.claim() {
            remaining -= 1;
            if let Poll::Ready(out) = crate::coop::scoped(|| task.as_mut().poll(&mut cx)) {
                epoll::delete(&driver.epoll, &*fd).unwrap();
                return out;
            }
            continue;
        }
        let timeout = if remaining == 0 { &immediate } else { &limit };
        match epoll::wait(&driver.epoll, spare_capacity(&mut events), Some(timeout)) {
            Err(Errno::INTR) => continue,
            result => {
                result.unwrap();
            }
        }
        assert!(remaining == 0 || !events.is_empty(), "missed interrupt");
        remaining = BURST;
        // A control message must not discard data edges in the same batch.
        events.retain(|event| {
            if !is_stop(event.data.u64()) {
                return true;
            }
            let mut bytes = [0; 8];
            loop {
                match rustix::io::read(&*fd, &mut bytes[..]) {
                    Ok(8) | Err(Errno::AGAIN) => break,
                    Err(Errno::INTR) => continue,
                    other => panic!("unexpected interrupt read {other:?}"),
                }
            }
            false
        });
        assert!(driver.dispatch(&mut events));
    }
}

#[test]
fn parked_root_handles_timer_socket_and_external_wakes() {
    use std::io::Write;
    let driver = Reactor::create().unwrap();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let mut sender = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let reader = listener.accept().unwrap().0;
    reader.set_nonblocking(true).unwrap();
    let mut stream = Stream(Async::register(reader, driver.clone()).unwrap());
    let (tx, rx) = std::sync::mpsc::channel::<Waker>();
    let peer = thread::spawn(move || {
        let wake = rx.recv().unwrap();
        sender.write_all(b"test").unwrap();
        for _ in 0..16 {
            wake.wake_by_ref();
        }
        wake
    });
    drive(&driver, async move {
        crate::io::sleep(Duration::from_millis(2)).await;
        let mut first = true;
        std::future::poll_fn(|cx| {
            if std::mem::take(&mut first) {
                tx.send(cx.waker().clone()).unwrap();
                Poll::Pending
            } else {
                Poll::Ready(())
            }
        })
        .await;
        let mut buf = [0; 4];
        stream.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"test");
        crate::coop::yield_now().await;
    });
    let escaped = peer.join().unwrap();
    thread::spawn(move || escaped.wake()).join().unwrap();
}

#[test]
fn busy_root_services_subscribed_socket() {
    use std::io::Write;
    let driver = Reactor::create().unwrap();
    let (mut sender, reader) = std::os::unix::net::UnixStream::pair().unwrap();
    reader.set_nonblocking(true).unwrap();
    let socket = Async::register(reader, driver.clone()).unwrap();
    let mut pending = std::pin::pin!(socket.readable());
    let mut attempts = 0;
    drive(
        &driver,
        std::future::poll_fn(|cx| {
            attempts += 1;
            if let Poll::Ready(result) = pending.as_mut().poll(cx) {
                result.unwrap();
                return Poll::Ready(());
            }
            if attempts == 1 {
                sender.write_all(b"x").unwrap();
            }
            assert!(attempts < 65, "self-wakes starved a subscribed socket");
            cx.waker().wake_by_ref();
            Poll::Pending
        }),
    );
    assert!(attempts > 1);
}
