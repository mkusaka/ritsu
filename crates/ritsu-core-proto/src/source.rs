//! Readiness of one source, and operations that wait for it.
//!
//! An edge sets READY and raises a counter. An operation runs while READY is set. If it
//! would block, READY is cleared, but only if the counter is still the one from before
//! the operation. So an edge that arrives during the operation is kept.
//!
//! **A short transfer clears READY as well**, which saves the second call before
//! each sleep. That needs all of these conditions:
//!
//! | Condition | Otherwise |
//! | --- | --- |
//! | The caller says so. Only the plain reads and writes of a TCP stream do | Pipes, terminals and datagrams return short although more is there. A Unix stream does it at a passed descriptor |
//! | Edge-triggered epoll or kqueue | Another driver would not report the rest |
//! | More than 0 and less than 1 GiB | 0 is the end, and the kernel cuts very long transfers |
//! | No end of the stream was reported | It came in the same edge, and none follows |
//! | No urgent data was reported | A read stops there |
use crate::{
    driver::Alarm,
    runtime::{self, Home},
    sys::{
        events::Queue,
        sync::{
            atomic::{AtomicU32, Ordering::SeqCst},
            Arc as Shared, Mutex,
        },
        time, Event,
    },
};
use std::{
    future::{poll_fn, Future},
    io,
    pin::Pin,
    sync::Arc,
    task::{ready, Context, Poll, Waker},
    time::{Duration, Instant},
};

const READY: u32 = 1;
const CLOSED: u32 = 2;
const URGENT: u32 = 4;
const EDGE: u32 = 8;

/// Which half of a source an operation uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// Reading and accepting.
    Read,
    /// Writing and connecting.
    Write,
}

#[derive(Default)]
struct Half {
    word: AtomicU32,
    waker: Mutex<Option<Waker>>,
}

#[derive(Default)]
pub(crate) struct Readiness {
    read: Half,
    write: Half,
}

impl Half {
    fn set(&self, closed: bool, urgent: bool) -> Option<Waker> {
        let bits = READY | if closed { CLOSED } else { 0 } | if urgent { URGENT } else { 0 };
        let mut seen = self.word.load(SeqCst);
        loop {
            let next = seen.wrapping_add(EDGE) | bits;
            match self.word.compare_exchange(seen, next, SeqCst, SeqCst) {
                Ok(_) => break,
                Err(now) => seen = now,
            }
        }
        self.waker.lock().unwrap().take()
    }

    fn clear(&self, seen: u32) {
        // A failure means that an edge came meanwhile.
        let _ = self
            .word
            .compare_exchange(seen, seen & !READY, SeqCst, SeqCst);
    }

    /// The state if it is ready. Otherwise the waker is called by the next edge.
    fn wait(&self, waker: &Waker) -> Poll<u32> {
        let seen = self.word.load(SeqCst);
        if seen & READY != 0 {
            return Poll::Ready(seen);
        }
        let mut slot = self.waker.lock().unwrap();
        // An edge sets the word before it takes the waker.
        let seen = self.word.load(SeqCst);
        if seen & READY != 0 {
            return Poll::Ready(seen);
        }
        let mut old = None;
        if !slot.as_ref().is_some_and(|slot| slot.will_wake(waker)) {
            old = slot.replace(waker.clone());
        }
        drop(slot);
        drop(old);
        Poll::Pending
    }
}

impl Readiness {
    pub(crate) fn set(&self, event: &Event, mut wake: impl FnMut(Waker)) {
        if event.readable {
            self.read.set(event.closed, event.urgent).map(&mut wake);
        }
        if event.writable {
            self.write.set(event.closed, false).map(&mut wake);
        }
    }
}

/// A source in the driver of a runtime. It is added at its first use.
pub struct Io<S> {
    source: S,
    place: Option<Place>,
}

struct Place {
    home: Shared<Home>,
    key: u64,
    readiness: Arc<Readiness>,
}

fn is_short(count: usize, asked: usize) -> bool {
    0 < count && count < asked && count < 1 << 30
}

/// What a source needs to be watched.
pub trait Watch {
    #[doc(hidden)]
    fn watch(&self, queue: &Queue, key: u64) -> io::Result<()>;
}
#[cfg(not(ritsu_model))]
impl<S: std::os::fd::AsFd> Watch for S {
    fn watch(&self, queue: &Queue, key: u64) -> io::Result<()> {
        queue.add(self, key)
    }
}
#[cfg(ritsu_model = "shuttle")]
impl Watch for ritsu_check::sim::Socket {
    fn watch(&self, queue: &Queue, key: u64) -> io::Result<()> {
        queue.add(self, key)
    }
}

impl<S: Watch> Io<S> {
    /// The source must not block.
    pub fn new(source: S) -> Self {
        Self {
            source,
            place: None,
        }
    }

    /// The source itself.
    pub fn get_ref(&self) -> &S {
        &self.source
    }

    fn place(&mut self) -> io::Result<&Place> {
        if self.place.is_none() {
            let (home, _) = runtime::nearest()?;
            let readiness = Arc::<Readiness>::default();
            // A new stream can nearly always be written. If not, the first try says so.
            readiness.write.set(false, false);
            let source = &self.source;
            let watch = |queue: &Queue, key| source.watch(queue, key);
            let key = home.shared.driver.add(readiness.clone(), watch)?;
            home.shared.attend();
            self.place = Some(Place {
                home,
                key,
                readiness,
            });
        }
        Ok(self.place.as_ref().expect("set above"))
    }

    /// Run an operation when the source is ready, until it does not block.
    ///
    /// `asked` turns on the shortcut for short transfers. Give the number of bytes only
    /// for a plain read or write of a TCP stream, and None for everything else.
    pub fn poll_io(
        &mut self,
        context: &mut Context<'_>,
        side: Side,
        asked: Option<usize>,
        operation: impl FnMut(&S) -> io::Result<usize>,
    ) -> Poll<io::Result<usize>> {
        let is_drained = |count: &usize| asked.is_some_and(|asked| is_short(*count, asked));
        self.poll_until(context, side, operation, is_drained)
    }

    /// Run any operation when the source is ready, until it does not block.
    ///
    /// The source counts as ready until the operation returns `WouldBlock`. So it may leave
    /// data behind, for example a peek, a datagram or a read up to a passed descriptor.
    pub fn poll_with<R>(
        &mut self,
        context: &mut Context<'_>,
        side: Side,
        operation: impl FnMut(&S) -> io::Result<R>,
    ) -> Poll<io::Result<R>> {
        self.poll_until(context, side, operation, |_| false)
    }

    /// Wait for an operation that reads or accepts. It runs only inside of a poll, so dropping
    /// this loses no result. See [`Io::poll_with`].
    pub async fn read_with<R>(
        &mut self,
        mut operation: impl FnMut(&S) -> io::Result<R>,
    ) -> io::Result<R> {
        poll_fn(|context| self.poll_with(context, Side::Read, &mut operation)).await
    }

    /// The same for an operation that writes or connects.
    pub async fn write_with<R>(
        &mut self,
        mut operation: impl FnMut(&S) -> io::Result<R>,
    ) -> io::Result<R> {
        poll_fn(|context| self.poll_with(context, Side::Write, &mut operation)).await
    }

    /// `is_drained` says of a result that the next attempt would block.
    fn poll_until<R>(
        &mut self,
        context: &mut Context<'_>,
        side: Side,
        mut operation: impl FnMut(&S) -> io::Result<R>,
        is_drained: impl Fn(&R) -> bool,
    ) -> Poll<io::Result<R>> {
        self.place()?;
        let place = self.place.as_ref().expect("set above");
        let half = match side {
            Side::Read => &place.readiness.read,
            Side::Write => &place.readiness.write,
        };
        loop {
            let seen = ready!(half.wait(context.waker()));
            match operation(&self.source) {
                Ok(result) => {
                    if is_drained(&result) && seen & (CLOSED | URGENT) == 0 {
                        half.clear(seen);
                    }
                    return Poll::Ready(Ok(result));
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    if place.home.shared.driver.is_closed() {
                        return Poll::Ready(Err(io::Error::other("the runtime has ended")));
                    }
                    half.clear(seen);
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Poll::Ready(Err(error)),
            }
        }
    }
}

impl<S> Drop for Io<S> {
    fn drop(&mut self) {
        if let Some(place) = self.place.take() {
            // The kernel forgets the descriptor when it is closed, right after this.
            place.home.shared.driver.remove(place.key);
        }
    }
}

/// Waits until a time has passed. See [`sleep`].
pub struct Sleep {
    due: Instant,
    alarm: Option<(Shared<Home>, Alarm)>,
}

/// Wait at least this long.
pub fn sleep(duration: Duration) -> Sleep {
    Sleep {
        due: time::now() + duration,
        alarm: None,
    }
}

impl Future for Sleep {
    type Output = ();

    /// # Panics
    /// Panics without a runtime, because nothing would wake it.
    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<()> {
        if time::now() >= self.due {
            self.cancel();
            return Poll::Ready(());
        }
        if let Some((home, alarm)) = &self.alarm {
            if home.shared.driver.renew(*alarm, context.waker()) {
                return Poll::Pending;
            }
        }
        let (home, current) = runtime::nearest().expect("sleep needs a runtime");
        let waker = context.waker().clone();
        let alarm = home.shared.driver.alarm(current, self.due, waker);
        home.shared.attend();
        self.alarm = Some((home, alarm));
        Poll::Pending
    }
}

impl Sleep {
    fn cancel(&mut self) {
        if let Some((home, alarm)) = self.alarm.take() {
            home.shared.driver.cancel(alarm);
        }
    }
}

impl Drop for Sleep {
    fn drop(&mut self) {
        self.cancel();
    }
}
