//! A borrowing root and local FIFO with one permanent owner of the event queue.
use crate::{
    base,
    driver::{Driver, Kind, Scratch},
};
use std::{
    cell::RefCell,
    future::Future,
    io,
    sync::{Arc, OnceLock, Weak},
    task::Wake,
    thread,
    time::Instant,
};

#[derive(Default)]
struct Seat(OnceLock<Arc<Driver>>);
impl Seat {
    fn driver(&self) -> &Arc<Driver> {
        self.0
            .get_or_init(|| Arc::new(Driver::single(Kind::Local).expect("local event queue")))
    }
}

thread_local! {
    static HERE: RefCell<Option<Arc<Seat>>> = const { RefCell::new(None) };
}

pub(crate) struct Restore(Option<Arc<Seat>>);
impl Drop for Restore {
    fn drop(&mut self) {
        HERE.set(self.0.take());
    }
}

pub(crate) fn suspend() -> Restore {
    Restore(HERE.take())
}

pub(crate) fn current() -> Option<Arc<Driver>> {
    HERE.try_with(|slot| slot.borrow().as_ref().map(|seat| seat.driver().clone()))
        .ok()
        .flatten()
}

pub(crate) fn here(driver: &Arc<Driver>) -> bool {
    HERE.try_with(|slot| {
        slot.borrow()
            .as_ref()
            .is_some_and(|seat| Arc::ptr_eq(driver, seat.driver()))
    })
    .unwrap_or(false)
}

/// Foreign loops never enter our wait. One process queue serves those registrations.
pub(crate) fn fallback() -> io::Result<Arc<Driver>> {
    static DRIVER: OnceLock<io::Result<Arc<Driver>>> = OnceLock::new();
    DRIVER
        .get_or_init(|| {
            let driver = Arc::new(Driver::single(Kind::Foreign)?);
            let owner = driver.clone();
            thread::Builder::new().spawn(move || {
                let mut scratch = Scratch::new(64);
                loop {
                    owner.poll_once(&mut scratch, false);
                }
            })?;
            Ok(driver)
        })
        .as_ref()
        .cloned()
        .map_err(|e| io::Error::new(e.kind(), e.to_string()))
}

struct Interrupt(Weak<Seat>, thread::ThreadId);
impl Wake for Interrupt {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }
    fn wake_by_ref(self: &Arc<Self>) {
        // Delivery runs between the kernel return and the next ready-lock acquisition.
        // A wake on the waiting thread itself therefore never needs a bell.
        if self.1 != thread::current().id() {
            if let Some(seat) = self.0.upgrade() {
                seat.driver().interrupt();
            }
        }
    }
}

struct Poller {
    seat: Arc<Seat>,
    scratch: Option<Scratch>,
    turns: u8,
    looked: Instant,
}
impl base::LocalPoller for Poller {
    fn enter(&self) -> impl Drop + use<> {
        Restore(HERE.replace(Some(self.seat.clone())))
    }
    fn park(&mut self) {
        self.turns = 0;
        self.seat
            .driver()
            .poll_once(self.scratch.get_or_insert_with(|| Scratch::new(64)), false);
        self.looked = Instant::now();
    }
    fn turn(&mut self) -> bool {
        let Some(driver) = self.seat.0.get() else {
            return false;
        };
        self.turns += 1;
        let now = Instant::now();
        if self.turns < 32 && now.duration_since(self.looked) < crate::runtime::LOOK_AFTER {
            return false;
        }
        self.turns = 0;
        self.looked = now;
        driver.poll_once(self.scratch.get_or_insert_with(|| Scratch::new(64)), true);
        true
    }
}
#[cfg(all(test, not(miri)))]
#[test]
fn long_local_turn_checks_events_before_turn_32() {
    use base::LocalPoller;
    let mut poller = Poller {
        seat: Arc::default(),
        scratch: None,
        turns: 0,
        looked: Instant::now(),
    };
    poller.seat.driver();
    poller.looked -= std::time::Duration::from_micros(50);
    assert!(poller.turn());
    assert_eq!(poller.turns, 0);
    assert!(poller.scratch.is_some());
}

impl Drop for Poller {
    fn drop(&mut self) {
        if let Some(driver) = self.seat.0.get() {
            driver.close().run();
        }
    }
}

/// Runs non-Send tasks on the caller. Only scheduling signals cross threads.
pub struct LocalExecutor {
    tasks: base::LocalQueue<Poller>,
    seat: Arc<Seat>,
}
impl Default for LocalExecutor {
    fn default() -> Self {
        Self::new()
    }
}
impl LocalExecutor {
    /// Create a local queue. No worker or helper thread is started.
    pub fn new() -> Self {
        let seat = Arc::new(Seat::default());
        let bell = Arc::new(Interrupt(Arc::downgrade(&seat), thread::current().id()));
        let poller = Poller {
            seat: seat.clone(),
            scratch: None,
            turns: 0,
            looked: Instant::now(),
        };
        Self {
            tasks: base::local_executor(poller, bell.into()),
            seat,
        }
    }

    /// Queue without polling. Dropping the handle cancels unless detached.
    pub fn spawn_local<T: 'static>(
        &self,
        future: impl Future<Output = T> + 'static,
    ) -> base::Task<T> {
        self.tasks.spawn_local(future)
    }

    /// Run one queued task. A standalone tick promises no further event service.
    pub fn tick(&self) -> bool {
        let _restore = suspend();
        self.tasks.tick()
    }

    /// Drive to completion. A panic unwinds through the caller.
    pub fn run_until<F: Future>(&self, future: F) -> F::Output {
        self.run_until_with_spin_budget(future, 0)
    }

    /// As `run_until`, probing for remote publications before sleep.
    pub fn run_until_with_spin_budget<F: Future>(&self, future: F, budget: u16) -> F::Output {
        let _restore = Restore(HERE.replace(Some(self.seat.clone())));
        self.tasks.run_until_with_spin_budget(future, budget)
    }
}

#[cfg(all(test, unix, not(miri)))]
#[test]
fn plain_thread_drives_both_waits_without_a_runtime() {
    use crate::{
        runtime,
        source::{sleep, Io},
    };
    use std::{
        future::poll_fn,
        io::{Read, Write},
        os::unix::net::UnixStream,
        task::Poll,
        time::Duration,
    };

    thread::spawn(|| {
        let caller = thread::current().id();
        let owner = LocalExecutor::new();
        let (socket, mut peer) = UnixStream::pair().unwrap();
        socket.set_nonblocking(true).unwrap();
        let socket = Io::new(socket);
        owner.run_until(async {
            assert!(runtime::nearest().is_err());
            let driver = owner.seat.driver();
            assert!(here(driver));
            let mut read = std::pin::pin!(socket.read_with(|mut fd| fd.read(&mut [0])));
            poll_fn(|cx| {
                assert!(read.as_mut().poll(cx).is_pending());
                assert_eq!(driver.count_sources(), 1);
                peer.write_all(&[1]).unwrap();
                Poll::Ready(())
            })
            .await;
            assert_eq!(read.await.unwrap(), 1);
            let mut timer = std::pin::pin!(sleep(Duration::from_millis(20)));
            poll_fn(|cx| {
                assert!(timer.as_mut().poll(cx).is_pending());
                assert_eq!(driver.count_timers(), 1);
                Poll::Ready(())
            })
            .await;
            timer.await;
            assert_eq!(driver.count_timers(), 0);
            assert_eq!(thread::current().id(), caller);
            assert!(runtime::nearest().is_err());
            println!("plain thread: no runtime; private source and timer served on caller");
        });
        drop(socket);
        assert_eq!(owner.seat.driver().count_sources(), 0);
    })
    .join()
    .unwrap();
}

#[cfg(all(test, unix, not(miri)))]
#[test]
fn promotion_after_shutdown_still_unregisters_the_worker_key() {
    use crate::{runtime, source::Io};
    use std::{future::poll_fn, io::Read, os::unix::net::UnixStream, task::Poll};

    let (fd, _peer) = UnixStream::pair().unwrap();
    fd.set_nonblocking(true).unwrap();
    let io = Io::new(fd);
    let wait = || {
        poll_fn(|cx| {
            let read = io.read_with(|mut fd| fd.read(&mut [0]));
            assert!(std::pin::pin!(read).poll(cx).is_pending());
            Poll::Ready(())
        })
    };
    let worker = runtime::Builder::new(1).build().unwrap().block_on(async {
        wait().await;
        runtime::nearest().unwrap().0
    });
    let a = LocalExecutor::new();
    a.run_until(wait());
    assert_eq!(a.seat.driver().count_sources(), 1);
    LocalExecutor::new().run_until(wait());
    assert_eq!(a.seat.driver().count_sources(), 0);
    assert_eq!(worker.count_sources(), 1);
    drop(io.into_inner().unwrap());
    assert_eq!(worker.count_sources(), 0);
    assert!(worker.moved().is_empty());
}

#[cfg(all(test, unix, not(miri)))]
#[test]
fn promotion_withdraws_the_private_key_and_keeps_the_other_reader() {
    use crate::source::Io;
    use std::{
        future::poll_fn,
        io::{Read, Write},
        os::unix::net::UnixStream,
        task::Poll,
    };
    let (fd, mut peer) = UnixStream::pair().unwrap();
    fd.set_nonblocking(true).unwrap();
    let io = Io::new(fd);
    let read = || io.read_with(|mut fd| fd.read(&mut [0]));
    let a = LocalExecutor::new();
    let b = LocalExecutor::new();
    let mut reader = std::pin::pin!(read());
    a.run_until(poll_fn(|cx| {
        assert!(reader.as_mut().poll(cx).is_pending());
        Poll::Ready(())
    }));
    assert_eq!(a.seat.driver().count_sources(), 1);
    b.run_until(poll_fn(|cx| {
        assert!(std::pin::pin!(read()).poll(cx).is_pending());
        Poll::Ready(())
    }));
    assert_eq!(a.seat.driver().count_sources(), 0);
    peer.write_all(&[1]).unwrap();
    assert_eq!(a.run_until(reader).unwrap(), 1);
}
