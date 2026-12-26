//! Private drivers and controlled loopback comparisons for Linux.
use super::*;
use crate::{io::Stream, LocalExecutor};
use std::{cell::Cell, rc::Rc, thread, time::Instant};

#[derive(Clone, Copy, Debug)]
enum Mode {
    Shared,
    Dedicated,
    Parked,
    Interruptible,
    Local,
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
    if matches!(mode, Mode::Interruptible | Mode::Local) {
        let prepared = prepare(interrupt_fd);
        // Never label a fallback sample as the private driver.
        assert!(prepared.is_ok());
        return run_endpoint(prepared, |driver| {
            let socket = Stream(Async::register(fd, driver).unwrap());
            async move {
                let work = exchange(socket, client, count);
                if matches!(mode, Mode::Local) {
                    local_tasks(|ex| ex.spawn_local(work)).await.unwrap()
                } else {
                    work.await
                }
            }
        })
        .unwrap();
    }
    let driver = match mode {
        Mode::Shared => Reactor::get(),
        _ => Reactor::create(),
    }
    .unwrap();
    let socket = Stream(Async::register(fd, driver.clone()).unwrap());
    let ex = LocalExecutor::new();
    let done = Rc::new(Cell::new(false));
    let signal = done.clone();
    let job = ex.spawn_local(async move {
        let times = exchange(socket, client, count).await;
        signal.set(true);
        times
    });
    match mode {
        Mode::Interruptible | Mode::Local => unreachable!(),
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
        Mode::Local,
    ];
    for round in 0..if measure { 10 } else { 1 } {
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
fn interrupt_fd() -> io::Result<OwnedFd> {
    use rustix::event::{eventfd, EventfdFlags};
    Ok(eventfd(0, EventfdFlags::CLOEXEC | EventfdFlags::NONBLOCK)?)
}

fn attach(driver: &Reactor, fd: OwnedFd) -> io::Result<Arc<OwnedFd>> {
    epoll::add(&driver.epoll, &fd, epoll::EventData::new_u64(0), Flags::IN)?;
    Ok(Arc::new(fd))
}

fn prepare(open: impl FnOnce() -> io::Result<OwnedFd>) -> io::Result<(Arc<Reactor>, Arc<OwnedFd>)> {
    let driver = Reactor::create()?;
    let fd = attach(&driver, open()?)?;
    Ok((driver, fd))
}

// Choose the driver before registration or the first poll. Replaying a
// partially executed future could duplicate a successful write.
fn run_endpoint<F: Future>(
    prepared: io::Result<(Arc<Reactor>, Arc<OwnedFd>)>,
    make: impl FnOnce(Arc<Reactor>) -> F,
) -> io::Result<F::Output> {
    match prepared {
        Ok((driver, fd)) => Ok(drive_attached(&driver, fd, make(driver.clone()))),
        Err(_) => Ok(LocalExecutor::new().run_until(make(Reactor::get()?))),
    }
}

fn drive<F: Future>(driver: &Reactor, future: F) -> F::Output {
    drive_attached(
        driver,
        attach(driver, interrupt_fd().unwrap()).unwrap(),
        future,
    )
}

fn drive_attached<F: Future>(driver: &Reactor, fd: Arc<OwnedFd>, future: F) -> F::Output {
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

#[test]
fn interrupt_setup_failure_uses_shared_driver_before_poll() {
    use std::io::{Read, Write};
    for setup in [
        prepare(|| Err(Errno::MFILE.into())),
        prepare(|| Ok(std::fs::File::open("/dev/null")?.into())),
    ] {
        assert!(setup.is_err());
        let (mut sender, reader) = UnixStream::pair().unwrap();
        reader.set_nonblocking(true).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let peer = thread::spawn(move || {
            rx.recv_timeout(Duration::from_secs(5)).unwrap();
            sender.write_all(b"x").unwrap();
        });
        let mut byte = [0];
        run_endpoint(setup, |driver| async move {
            assert!(Arc::ptr_eq(&driver, &Reactor::get().unwrap()));
            let socket = Async::register(reader, driver).unwrap();
            let mut read = std::pin::pin!(socket.read_with(|mut fd| fd.read(&mut byte)));
            let mut start = Some(tx);
            std::future::poll_fn(|cx| {
                let result = read.as_mut().poll(cx);
                if let Some(tx) = start.take() {
                    assert!(result.is_pending());
                    tx.send(()).unwrap();
                }
                result
            })
            .await
            .map(|n| assert_eq!(n, 1))
        })
        .unwrap()
        .unwrap();
        peer.join().unwrap();
    }
}

// The executor belongs to this root and cannot outlive its private driver.
// One FIFO turn per poll keeps the outer event-service bound effective.
async fn local_tasks<F: Future>(start: impl FnOnce(&LocalExecutor) -> F) -> F::Output {
    let executor =
        std::future::poll_fn(|cx| Poll::Ready(LocalExecutor::interruptible(cx.waker().clone())))
            .await;
    let mut root = std::pin::pin!(start(&executor));
    std::future::poll_fn(|cx| {
        if executor.tick() {
            // A turn may leave an older peer already in the queue.
            cx.waker().wake_by_ref();
        }
        root.as_mut().poll(cx)
    })
    .await
}

#[test]
fn local_fifo_services_busy_timer_external_and_socket_peers() {
    use std::io::{Read, Write};
    let driver = Reactor::create().unwrap();
    let (mut writer, reader) = UnixStream::pair().unwrap();
    reader.set_nonblocking(true).unwrap();
    let input = Async::register(reader, driver.clone()).unwrap();
    let (send, recv) = std::sync::mpsc::channel::<Waker>();
    let remote = thread::spawn(move || {
        let wake = recv.recv_timeout(Duration::from_secs(5)).unwrap();
        writer.write_all(b"ok").unwrap();
        wake.wake_by_ref();
        wake
    });
    drive(
        &driver,
        local_tasks(move |ex| {
            let socket = ex.spawn_local(async move {
                let mut buf = [0; 2];
                for item in &mut buf {
                    let n = input
                        .read_with(|mut s| s.read(std::slice::from_mut(item)))
                        .await
                        .unwrap();
                    assert_eq!(n, 1);
                }
                buf
            });
            let external = ex.spawn_local(async move {
                let mut tx = Some(send);
                std::future::poll_fn(|cx| match tx.take() {
                    Some(tx) => {
                        tx.send(cx.waker().clone()).unwrap();
                        Poll::Pending
                    }
                    None => Poll::Ready(42),
                })
                .await
            });
            let timer = ex.spawn_local(async { crate::io::sleep(Duration::from_millis(5)).await });
            let busy = ex.spawn_local(async {
                for _ in 0..128 {
                    crate::coop::yield_now().await;
                }
            });
            async move {
                assert_eq!(socket.await.unwrap(), *b"ok");
                assert_eq!(external.await.unwrap(), 42);
                busy.await.unwrap();
                timer.await.unwrap();
            }
        }),
    );
    remote.join().unwrap().wake();
}

fn loaded_exchange(
    ex: &LocalExecutor,
    socket: Stream,
    client: bool,
    count: usize,
    peers: usize,
) -> impl Future<Output = Vec<u64>> {
    let done = Rc::new(Cell::new(false));
    let mut tasks = Vec::new();
    for _ in 0..peers {
        let stop = done.clone();
        tasks.push(ex.spawn_local(async move {
            while !stop.get() {
                crate::coop::yield_now().await;
            }
        }));
    }
    let job = ex.spawn_local(exchange(socket, client, count));
    async move {
        let times = job.await.unwrap();
        done.set(true);
        for task in tasks {
            task.await.unwrap();
        }
        times
    }
}

fn loaded_endpoint(
    fd: TcpStream,
    client: bool,
    private: bool,
    count: usize,
    peers: usize,
) -> Vec<u64> {
    fd.set_nonblocking(true).unwrap();
    fd.set_nodelay(true).unwrap();
    if private {
        let prepared = prepare(interrupt_fd);
        assert!(prepared.is_ok());
        run_endpoint(prepared, |driver| {
            let socket = Stream(Async::register(fd, driver).unwrap());
            local_tasks(move |ex| loaded_exchange(ex, socket, client, count, peers))
        })
        .unwrap()
    } else {
        let socket = Stream(Async::register(fd, Reactor::get().unwrap()).unwrap());
        let ex = LocalExecutor::new();
        ex.run_until(loaded_exchange(&ex, socket, client, count, peers))
    }
}

#[test]
fn loaded_epoll_placement() {
    let measure = std::env::var_os("RITSU_EPOLL_SAMPLE").is_some();
    let count = if measure { 4096 } else { 64 };
    let mut cases = [
        (false, 1, 1),
        (true, 1, 1),
        (false, 8, 0),
        (true, 8, 0),
        (false, 0, 8),
        (true, 0, 8),
    ];
    for round in 0..if measure { cases.len() } else { 1 } {
        for (private, tx, rx) in cases {
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let server = listener.accept().unwrap().0;
            let peer = thread::spawn(move || loaded_endpoint(server, false, private, count, rx));
            let mut times = loaded_endpoint(client, true, private, count, tx);
            assert!(peer.join().unwrap().is_empty());
            assert_eq!(times.len(), count);
            times.sort_unstable();
            let mode = if private { "Local" } else { "Shared" };
            println!(
                "epoll_load,{mode},{tx},{rx},{round},{count},{},{},{}",
                times[count / 2],
                times[count * 99 / 100],
                times[count * 999 / 1000]
            );
        }
        cases.rotate_left(1);
    }
}
