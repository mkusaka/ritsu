//! Readiness of one source, and operations that wait for it.
//!
//! [`Readiness`] says when an operation may run. If the operation would block, the side is no
//! longer ready, unless an edge came meanwhile.
//!
//! | Way | Who | Waits |
//! | --- | --- | --- |
//! | [`Io::poll_io`], [`Io::poll_with`] | The only operation of its side, as `&mut` shows | Alone |
//! | [`Io::read_with`], [`Io::write_with`] | Any number through `&Io` | Together with the others |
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
    base::budget,
    driver::Alarm,
    readiness::{self, Signs, Ticket},
    runtime::{self, Home},
    sys::{events::Queue, sync::Arc as Shared, time, Event},
    time::later,
};
use std::{
    future::Future,
    io,
    pin::Pin,
    sync::{Arc, OnceLock},
    task::{ready, Context, Poll, Waker},
    time::{Duration, Instant},
};

impl Readiness {
    pub(crate) fn set(&self, event: &Event, mut wake: impl FnMut(Waker)) {
        let signs = Signs {
            closed: event.closed,
            urgent: event.urgent,
            broken: false,
        };
        if event.readable {
            self.edge(Side::Read, signs).wake(&mut wake);
        }
        if event.writable {
            let signs = Signs {
                urgent: false,
                ..signs
            };
            self.edge(Side::Write, signs).wake(&mut wake);
        }
    }
}

pub use crate::readiness::Side;

pub(crate) type Readiness = readiness::Readiness<Waker>;

/// A source in the driver of a runtime. It is added at the first operation that would block.
///
/// The kernel watches open files and not descriptors. If somebody may have a duplicate, the driver
/// tells it to stop when this is dropped, which costs a system call. That is so for every
/// source that comes from a user.
///
/// It can outlive its runtime. A wait outside the original driver uses a second,
/// independently serviced watch without evicting the original reader or writer.
pub struct Io<S: Watch> {
    source: S,
    place: OnceLock<Place>,
    /// Whether the file can live on after this, or the descriptor.
    shared: bool,
    // Only a migrated source needs the driver's secondary table on drop.
    moved: std::sync::atomic::AtomicBool,
}

pub(crate) struct Place {
    home: Shared<Home>,
    key: u64,
    readiness: Arc<Readiness>,
}

/// Whether a transfer of a TCP stream shows that nothing is left.
pub(crate) fn is_short(count: usize, asked: usize) -> bool {
    0 < count && count < asked && count < 1 << 30
}

/// What a source needs to be watched.
pub trait Watch {
    #[doc(hidden)]
    fn watch(&self, queue: &Queue, key: u64) -> io::Result<()>;
    #[doc(hidden)]
    fn forget(&self, queue: &Queue);
}
#[cfg(all(unix, not(ritsu_model)))]
impl<S: std::os::fd::AsFd> Watch for S {
    fn watch(&self, queue: &Queue, key: u64) -> io::Result<()> {
        queue.add(self, key)
    }
    fn forget(&self, queue: &Queue) {
        queue.delete(self);
    }
}
#[cfg(ritsu_model = "shuttle")]
impl Watch for ritsu_check::sim::Socket {
    fn watch(&self, queue: &Queue, key: u64) -> io::Result<()> {
        queue.add(self, key)
    }
    fn forget(&self, queue: &Queue) {
        queue.delete(self);
    }
}

impl<S: Watch> Io<S> {
    /// The source must not block.
    pub fn new(source: S) -> Self {
        Self {
            source,
            place: OnceLock::new(),
            shared: true,
            moved: false.into(),
        }
    }

    /// For a descriptor that this crate made and that nobody else has seen.
    #[cfg(all(unix, not(ritsu_model)))]
    pub(crate) fn own(source: S) -> Self {
        let mut io = Self::new(source);
        io.shared = false;
        io
    }

    /// The descriptor is about to be given out.
    #[cfg(all(unix, not(ritsu_model)))]
    pub(crate) fn share(&mut self) -> &mut Self {
        self.shared = true;
        self
    }

    /// The source itself.
    pub fn get_ref(&self) -> &S {
        &self.source
    }

    fn place(&self) -> io::Result<&Place> {
        match self.place.get() {
            Some(place) => Ok(place),
            None => {
                self.enter(runtime::nearest()?.0, |place| self.place.set(place).is_ok())?;
                // Without a place the runtime has ended before the closure ran.
                let place = self.place.get();
                place.ok_or_else(|| io::Error::other("the runtime has ended"))
            }
        }
    }

    /// A second place for a wait the original driver cannot serve. Keep the first
    /// for concurrent users and key the second by the full original generation.
    #[cold]
    fn place_after(&self, old: &Place) -> io::Result<Arc<Place>> {
        // Held while the source is added, so there is only one. The next driver never locks this.
        let mut moved = old.home.shared.driver.moved();
        if let Some(place) = moved.get(&old.key) {
            return Ok(place.clone());
        }
        let mut next = None;
        #[cfg(not(ritsu_model))]
        let home = runtime::helper_home()?;
        #[cfg(ritsu_model)]
        let home = runtime::nearest()?.0;
        self.enter(home, |place| {
            next = Some(Arc::new(place));
            true
        })?;
        let next = next.ok_or_else(|| io::Error::other("the runtime has ended"))?;
        moved.insert(old.key, next.clone());
        self.moved.store(true, std::sync::atomic::Ordering::Relaxed);
        Ok(next)
    }

    /// The driver has forgotten a source that the kernel refused.
    fn leave(&self, place: &Place) {
        if place.readiness.is_broken() {
            return;
        }
        let driver = &place.home.shared.driver;
        // The descriptor is still open here, and is closed right after this.
        if self.shared {
            driver.remove_with(place.key, |queue| self.source.forget(queue));
        } else {
            driver.remove(place.key);
        }
    }

    #[cold]
    fn leave_later_ones(&self, first: &Place) {
        let after = |place: &Place| place.home.shared.driver.moved().remove(&place.key);
        let mut next = after(first);
        while let Some(place) = next {
            self.leave(&place);
            next = after(&place);
        }
    }

    /// Watch the source now if this runs inside of a runtime.
    #[cfg(all(unix, not(ritsu_model)))]
    pub(crate) fn watch_if_possible(&self) -> io::Result<()> {
        if runtime::has_context() {
            self.place()?;
        }
        Ok(())
    }

    /// Several first uses can come at once. The one that stores its place tells the kernel, and
    /// the others use that place.
    #[cold]
    fn enter(&self, home: Shared<Home>, set: impl FnOnce(Place) -> bool) -> io::Result<()> {
        let readiness = Arc::<Readiness>::default();
        // A new stream can nearly always be written. If not, the first try says so.
        readiness
            .edge(Side::Write, Signs::default())
            .wake(|_| unreachable!("nobody knows it yet"));
        let driver = &home.shared.driver;
        let mut first = false;
        let added = driver.add(readiness.clone(), |queue, key| {
            let place = Place {
                home: home.clone(),
                key,
                readiness: readiness.clone(),
            };
            first = set(place);
            if !first {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            self.source.watch(queue, key)
        });
        if let (Err(error), true) = (added, first) {
            // Others can wait there already.
            let signs = Signs {
                broken: true,
                ..Signs::default()
            };
            for side in [Side::Read, Side::Write] {
                readiness.edge(side, signs).wake(Waker::wake);
            }
            return Err(error);
        }
        Ok(())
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
        self.poll_alone(context, side, is_drained, operation)
    }

    /// The caller makes sure that there is no other operation of this side. `is_drained` says of a
    /// result that the next attempt would block, see [`is_short`].
    pub(crate) fn poll_alone(
        &self,
        context: &mut Context<'_>,
        side: Side,
        is_drained: impl Fn(&usize) -> bool,
        operation: impl FnMut(&S) -> io::Result<usize>,
    ) -> Poll<io::Result<usize>> {
        let wait =
            |readiness: &Arc<Readiness>, waker: &Waker| readiness.wait_alone(side, waker.clone());
        self.poll_until(context, side, wait, operation, is_drained)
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
        let wait =
            |readiness: &Arc<Readiness>, waker: &Waker| readiness.wait_alone(side, waker.clone());
        self.poll_until(context, side, wait, operation, |_| false)
    }

    /// Wait for an operation that reads or accepts. See [`Io::poll_with`] for what it may do.
    ///
    /// Any number of them can wait at once. An event wakes all of them, in the order in which
    /// they began, and the first one that runs takes what is there. The operation runs only inside
    /// of a poll, so dropping this loses no result.
    pub fn read_with<R, F>(&self, operation: F) -> Operation<'_, S, F>
    where
        F: FnMut(&S) -> io::Result<R>,
    {
        Operation::new(self, Side::Read, operation)
    }

    /// The same for an operation that writes or connects.
    pub fn write_with<R, F>(&self, operation: F) -> Operation<'_, S, F>
    where
        F: FnMut(&S) -> io::Result<R>,
    {
        Operation::new(self, Side::Write, operation)
    }

    /// Every way to use a source goes through here. A result takes a unit of the budget, an error
    /// too, and without a unit nothing is tried.
    fn poll_until<R>(
        &self,
        context: &mut Context<'_>,
        side: Side,
        wait: impl FnMut(&Arc<Readiness>, &Waker) -> bool,
        operation: impl FnMut(&S) -> io::Result<R>,
        is_drained: impl Fn(&R) -> bool,
    ) -> Poll<io::Result<R>> {
        ready!(budget::poll_available(context));
        let result = ready!(self.attempt(context.waker(), side, wait, operation, is_drained));
        budget::spend();
        Poll::Ready(result)
    }

    /// `is_drained` says of a result that the next attempt would block.
    fn attempt<R>(
        &self,
        waker: &Waker,
        side: Side,
        mut wait: impl FnMut(&Arc<Readiness>, &Waker) -> bool,
        mut operation: impl FnMut(&S) -> io::Result<R>,
        is_drained: impl Fn(&R) -> bool,
    ) -> Poll<io::Result<R>> {
        if self.place.get().is_none() {
            // Often a request has arrived with its connection. Then this saves the registration
            // and an event. If not, the kernel reports the present state after the registration,
            // so nothing that comes in between is lost.
            loop {
                match operation(&self.source) {
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    result => return Poll::Ready(result),
                }
            }
        }
        let first = self.place()?;
        let mut moved = None;
        loop {
            let place = moved.as_deref().unwrap_or(first);
            let readiness = &place.readiness;
            let Some(seen) = readiness.may_try(side) else {
                #[cfg(not(ritsu_model))]
                if moved.is_none() && !runtime::serves(&place.home) {
                    moved = Some(self.place_after(place)?);
                    continue;
                }
                if wait(readiness, waker) {
                    return Poll::Pending;
                }
                continue;
            };
            if seen.is_broken() {
                return Poll::Ready(Err(io::Error::other("the source cannot be watched")));
            }
            match operation(&self.source) {
                Ok(result) => {
                    if is_drained(&result) && seen.trusts_short() {
                        readiness.nothing_left(side, seen);
                    }
                    return Poll::Ready(Ok(result));
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    if place.home.shared.driver.is_closed() {
                        #[cfg(not(ritsu_model))]
                        if runtime::serves(&place.home) {
                            return Poll::Ready(Err(io::Error::other("the runtime has ended")));
                        }
                        // It counts as ready for good, so every later poll comes here too.
                        let next = self.place_after(place)?;
                        moved = Some(next);
                        continue;
                    }
                    readiness.nothing_left(side, seen);
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Poll::Ready(Err(error)),
            }
        }
    }
}

impl<S: Watch + std::fmt::Debug> std::fmt::Debug for Io<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Io").field(&self.source).finish()
    }
}

impl<S: Watch> Drop for Io<S> {
    fn drop(&mut self) {
        let Some(first) = self.place.take() else {
            return;
        };
        self.leave(&first);
        if *self.moved.get_mut() {
            self.leave_later_ones(&first);
        }
    }
}

/// One of several operations on a source. See [`Io::read_with`].
#[must_use = "futures do nothing unless polled"]
pub struct Operation<'a, S: Watch, F> {
    io: &'a Io<S>,
    run: F,
    side: Side,
    /// Its place among those that wait, once it had to.
    ticket: Option<Ticket>,
    /// Where they wait, if the source has moved to another runtime.
    moved: Option<Arc<Readiness>>,
}

// The operation is never pinned.
impl<S: Watch, F> Unpin for Operation<'_, S, F> {}

impl<'a, S: Watch, F> Operation<'a, S, F> {
    fn new(io: &'a Io<S>, side: Side, run: F) -> Self {
        Self {
            io,
            run,
            side,
            ticket: None,
            moved: None,
        }
    }

    /// Done or given up.
    fn leave(&mut self) {
        if let (Some(ticket), Some(first)) = (self.ticket.take(), self.io.place.get()) {
            let readiness = self.moved.as_ref().unwrap_or(&first.readiness);
            readiness.leave(ticket);
        }
    }
}

impl<S: Watch, R, F: FnMut(&S) -> io::Result<R>> Future for Operation<'_, S, F> {
    type Output = io::Result<R>;

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<R>> {
        let this = &mut *self;
        let (side, io) = (this.side, this.io);
        let (ticket, moved) = (&mut this.ticket, &mut this.moved);
        let wait = |readiness: &Arc<Readiness>, waker: &Waker| {
            let first = &io.place.get().expect("it has a place by now").readiness;
            let old = moved.as_ref().unwrap_or(first);
            if !Arc::ptr_eq(old, readiness) {
                if let Some(ticket) = ticket.take() {
                    old.leave(ticket);
                }
                *moved = Some(readiness.clone());
            }
            readiness.wait(side, ticket, waker.clone())
        };
        let result = ready!(io.poll_until(context, side, wait, &mut this.run, |_| false));
        this.leave();
        Poll::Ready(result)
    }
}

impl<S: Watch, F> Drop for Operation<'_, S, F> {
    fn drop(&mut self) {
        self.leave();
    }
}

/// Waits until a time has passed. See [`sleep`].
pub struct Sleep {
    due: Instant,
    alarm: Option<(Shared<Home>, Alarm)>,
    #[cfg(feature = "test-clock")]
    test: Test,
}

/// Which clock a sleep goes by.
#[cfg(feature = "test-clock")]
enum Test {
    /// Not polled yet. `clock.scope(sleep(time))` makes it before the clock is there.
    Open(Duration),
    /// The clock of the system.
    No,
    /// The test clock under which it was made or polled first.
    Yes(crate::base::Timer),
}

/// Wait at least this long.
pub fn sleep(duration: Duration) -> Sleep {
    Sleep {
        due: later(time::now(), duration),
        alarm: None,
        #[cfg(feature = "test-clock")]
        test: match crate::base::current_test_clock() {
            Some(_) => Test::Yes(crate::base::Timer::after(duration)),
            None => Test::Open(duration),
        },
    }
}

impl Future for Sleep {
    type Output = ();

    /// A foreign executor uses the independent driver when no runtime is active.
    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<()> {
        #[cfg(feature = "test-clock")]
        {
            if let Test::Open(duration) = self.test {
                self.test = match crate::base::current_test_clock() {
                    Some(_) => Test::Yes(crate::base::Timer::after(duration)),
                    None => Test::No,
                };
            }
            if let Test::Yes(timer) = &mut self.test {
                return Pin::new(timer).poll(context).map(|_| ());
            }
        }
        if time::now() >= self.due {
            self.cancel();
            return Poll::Ready(());
        }
        if let Some((home, alarm)) = &self.alarm {
            #[cfg(not(ritsu_model))]
            let here = runtime::serves(home);
            #[cfg(ritsu_model)]
            let here = true;
            if here && home.shared.driver.renew(*alarm, context.waker()) {
                return Poll::Pending;
            }
        }
        self.cancel();
        let (home, current) = runtime::nearest().expect("cannot start timer driver");
        let waker = context.waker().clone();
        let alarm = home.shared.driver.alarm(current, self.due, waker);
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
