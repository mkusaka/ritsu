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
//! | All of the bytes asked for were passed to the kernel | It takes 1,024 buffers in one call, and more can be there |
//! | Edge-triggered epoll or kqueue | Another driver would not report the rest |
//! | More than 0 and less than 1 GiB | 0 is the end, and the kernel cuts very long transfers |
//! | For a read, less than 1 KiB | The peer of a bulk transfer is often still sending, and a wait costs the place in the queue |
//! | No end of the stream was reported | It came in the same edge, and none follows |
//! | No urgent data was reported | A read stops there |
use crate::{
    base::budget,
    driver::{Alarm, Driver, Kind},
    readiness::{self, Signs, Ticket},
    runtime,
    sys::{events::Queue, sync::Arc as Shared, time, Event},
    time::later,
};
use std::{
    future::Future,
    io,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        Arc, OnceLock,
    },
    task::{ready, Context, Poll, Waker},
    time::{Duration, Instant},
};

impl Readiness {
    pub(crate) fn set(&self, event: &Event, wake: &mut Vec<Waker>) {
        let signs = Signs {
            closed: event.closed,
            urgent: event.urgent,
            broken: false,
        };
        self.report(event.readable, event.writable, signs, wake);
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
/// It can outlive its runtime. The next operation that would block then adds it to the runtime
/// where it is polled.
pub struct Io<S: Watch> {
    source: Option<S>,
    place: OnceLock<Place>,
    /// Whether the file can live on after this, or the descriptor.
    shared: AtomicBool,
    // Only a local place can promote, and its successor is permanent.
    promoted: AtomicBool,
}

type Owner = Shared<Driver>;

#[cfg(all(test, unix, not(ritsu_model), not(miri)))]
#[test]
fn exposed_descriptor_survives_registration_migration() {
    use std::{
        io::{Read, Write},
        os::fd::AsFd,
        os::unix::net::UnixStream,
    };

    let first = runtime::Builder::new(1).build().unwrap();
    let second = runtime::Builder::new(1).build().unwrap();
    let (fd, mut peer) = UnixStream::pair().unwrap();
    fd.set_nonblocking(true).unwrap();
    peer.set_nonblocking(true).unwrap();
    let mut socket = Io::own(fd);
    first.block_on(async { socket.watch_if_possible().unwrap() });
    let mut exposed = UnixStream::from(socket.expose().as_fd().try_clone_to_owned().unwrap());
    assert!(socket.shared.load(Relaxed));
    drop(first);
    second.block_on(async {
        assert!(socket
            .poll_io(
                &mut Context::from_waker(Waker::noop()),
                Side::Read,
                None,
                |_| Err(io::ErrorKind::WouldBlock.into()),
            )
            .is_pending());
        let before = socket.place.get().unwrap();
        let (driver, _) = runtime::nearest().unwrap();
        assert!(before
            .home
            .moved()
            .get(&before.key)
            .is_some_and(|after| Shared::ptr_eq(&after.home, &driver)));
    });
    drop(socket);
    exposed.write_all(b"a").unwrap();
    let mut byte = [0];
    peer.read_exact(&mut byte).unwrap();
    assert_eq!(byte, *b"a");
}

#[cfg(all(test, unix, not(ritsu_model)))]
mod accepted_tests {
    use super::*;

    #[test]
    fn refusing_registration_releases_the_accepted_seat() {
        struct Refused;
        impl Watch for Refused {
            fn watch(&self, _: &Queue, _: u64) -> io::Result<()> {
                Err(io::ErrorKind::PermissionDenied.into())
            }
            fn forget(&self, _: &Queue) {}
        }

        let releases = Arc::new(std::sync::Mutex::new(0));
        let counted = releases.clone();
        let held = readiness::Held(crate::net::Release::new(move || {
            *counted.lock().unwrap() += 1;
        }));
        // Use a scoped driver, not the process fallback thread that never exits.
        let result = crate::LocalExecutor::new().run_until(async { Io::own_held(Refused, held) });
        assert!(matches!(result, Err(e) if e.kind() == io::ErrorKind::PermissionDenied));
        assert_eq!(*releases.lock().unwrap(), 1);
    }
}

fn nearest(socket: bool) -> io::Result<(Owner, Option<usize>)> {
    #[cfg(not(ritsu_model))]
    if let Some(driver) = crate::executor::current() {
        return Ok((driver, Some(0)));
    }
    let worker = if socket {
        runtime::nearest_for(true)
    } else {
        runtime::nearest()
    };
    #[cfg(not(ritsu_model))]
    if worker.is_err() {
        return Ok((crate::executor::fallback()?, None));
    }
    worker
}

fn away(home: &Owner) -> bool {
    match home.kind {
        #[cfg(not(ritsu_model))]
        Kind::Local => !crate::executor::here(home),
        _ => false,
    }
}

pub(crate) struct Place {
    home: Owner,
    key: u64,
    readiness: Arc<Readiness>,
}

pub(crate) use crate::readiness::is_short;

/// What a source needs to be watched.
pub trait Watch {
    #[doc(hidden)]
    fn descriptor(&self) -> Option<i32> {
        None
    }

    #[doc(hidden)]
    fn watch(&self, queue: &Queue, key: u64) -> io::Result<()>;
    #[doc(hidden)]
    fn forget(&self, queue: &Queue);
}
#[cfg(all(unix, not(ritsu_model)))]
impl<S: std::os::fd::AsFd> Watch for S {
    fn descriptor(&self) -> Option<i32> {
        use std::os::fd::AsRawFd;
        Some(self.as_fd().as_raw_fd())
    }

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
            source: Some(source),
            place: OnceLock::new(),
            shared: AtomicBool::new(true),
            promoted: AtomicBool::new(false),
        }
    }

    /// For a descriptor that this crate made and that nobody else has seen.
    #[cfg(all(unix, not(ritsu_model)))]
    pub(crate) fn own(source: S) -> Self {
        let mut io = Self::new(source);
        *io.shared.get_mut() = false;
        io
    }

    #[cfg(all(unix, not(ritsu_model)))]
    pub(crate) fn own_held(source: S, held: readiness::Held) -> io::Result<(Self, Arc<Readiness>)> {
        let table = crate::waiters::Table::holding(held);
        let readiness = Arc::new(Readiness::with_table(std::sync::Mutex::new(table)));
        let io = Self::own(source);
        io.enter_with(readiness.clone(), |place| io.place.set(place).is_ok())?;
        if io.place.get().is_none() {
            return Err(io::Error::other("the runtime has ended"));
        }
        Ok((io, readiness))
    }

    /// The descriptor is about to be given out.
    #[cfg(all(unix, not(ritsu_model)))]
    pub(crate) fn share(&mut self) -> &mut Self {
        *self.shared.get_mut() = true;
        self
    }

    /// An AsFd borrower can duplicate the file. Exclusive teardown observes
    /// every completed borrow, so the flag needs no ordering of its own.
    #[cfg(all(unix, not(ritsu_model)))]
    pub(crate) fn expose(&self) -> &S {
        self.shared.store(true, Relaxed);
        self.get_ref()
    }

    /// The source itself.
    pub fn get_ref(&self) -> &S {
        self.source.as_ref().expect("source already taken")
    }

    /// Stop watching the source before returning it, still nonblocking.
    /// As on drop, wake outstanding polls so they can observe the missing source.
    pub fn into_inner(mut self) -> io::Result<S> {
        *self.shared.get_mut() = true;
        let registration = self.unregister();
        let source = self.source.take().expect("source already taken");
        drop(registration);
        Ok(source)
    }

    fn place(&self) -> io::Result<&Place> {
        match self.place.get() {
            Some(place) => Ok(place),
            None => {
                self.enter(|place| self.place.set(place).is_ok())?;
                // Without a place the runtime has ended before the closure ran.
                let place = self.place.get();
                place.ok_or_else(|| io::Error::other("the runtime has ended"))
            }
        }
    }

    /// The place after one whose runtime has ended. Operations can still use the old one, so it
    /// stays, and the ended driver knows the next one. Then a source needs no memory for this.
    #[cold]
    fn place_after(&self, old: &Place) -> io::Result<Arc<Place>> {
        // Held while the source is added, so there is only one. The next driver never locks this.
        let mut moved = old.home.moved();
        if let Some(place) = moved.get(&old.key) {
            return Ok(place.clone());
        }
        let mut next = None;
        self.enter(|place| {
            next = Some(Arc::new(place));
            true
        })?;
        let next = next.ok_or_else(|| io::Error::other("the runtime has ended"))?;
        moved.insert(old.key, next.clone());
        Ok(next)
    }

    // A private queue need not be driven again. Keep both waiter rows and their
    // tickets; attach the same readiness to a permanent queue before deleting A's key.
    #[cfg(not(ritsu_model))]
    #[cold]
    fn promote(&self, old: &Place) -> io::Result<()> {
        let driver = &old.home;
        let mut moved = driver.moved();
        if moved.contains_key(&old.key) {
            return Ok(());
        }
        if old.readiness.is_broken() {
            return Err(io::Error::other("the source cannot be watched"));
        }
        let next = crate::executor::fallback()?;
        let readiness = old.readiness.clone();
        let key = next.add(readiness.clone(), |queue, key| {
            self.get_ref().watch(queue, key)
        })?;
        driver.remove_with(old.key, |queue| self.get_ref().forget(queue));
        moved.insert(
            old.key,
            Arc::new(Place {
                home: next,
                key,
                readiness,
            }),
        );
        // A stale false only retries under moved; exclusive teardown sees the store.
        self.promoted.store(true, Relaxed);
        Ok(())
    }

    fn leave(&self, place: &Place) {
        let driver = &place.home;
        if self.shared.load(Relaxed) {
            driver.remove_with(place.key, |queue| self.get_ref().forget(queue));
        } else {
            driver.remove(place.key);
        }
        // Only final teardown comes here. Promotion keeps the same waiter rows.
        place.readiness.end_watch(crate::task::call);
    }

    #[cold]
    fn leave_later_ones(&self, first: &Place) {
        let after = |place: &Place| place.home.moved().remove(&place.key);
        let mut next = after(first);
        while let Some(place) = next {
            self.leave(&place);
            next = after(&place);
        }
    }

    /// Watch the source now if this runs inside of a runtime.
    #[cfg(all(unix, not(ritsu_model)))]
    pub(crate) fn watch_if_possible(&self) -> io::Result<()> {
        if crate::executor::current().is_some() || runtime::has_driver() {
            self.place()?;
        }
        Ok(())
    }

    /// Several first uses can come at once. The one that stores its place tells the kernel, and
    /// the others use that place.
    #[cold]
    fn enter(&self, set: impl FnOnce(Place) -> bool) -> io::Result<()> {
        self.enter_with(Arc::<Readiness>::default(), set)
    }

    fn enter_with(
        &self,
        readiness: Arc<Readiness>,
        set: impl FnOnce(Place) -> bool,
    ) -> io::Result<()> {
        let (home, _) = nearest(true)?;
        // A new stream can nearly always be written. If not, the first try says so.
        readiness
            .edge(Side::Write, Signs::default())
            .wake(|_| unreachable!("nobody knows it yet"));
        let mut first = false;
        let added = home.add(readiness.clone(), |queue, key| {
            let place = Place {
                home: home.clone(),
                key,
                readiness: readiness.clone(),
            };
            // Only this thread registers in its private queue. Install before
            // publication so promotion cannot delete a not-yet-installed key.
            #[cfg(not(ritsu_model))]
            if home.kind == Kind::Local {
                first = true;
                self.get_ref().watch(queue, key)?;
                first = set(place);
                if first {
                    return Ok(());
                }
                self.get_ref().forget(queue);
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            first = set(place);
            if !first {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            home.reserve(key, || self.get_ref().descriptor())?;
            self.get_ref().watch(queue, key)
        });
        if let (Err(error), true) = (added, first) {
            // Others can wait there already.
            readiness.end_watch(crate::task::call);
            return Err(error);
        }
        Ok(())
    }

    /// Run an operation when the source is ready, until it does not block.
    ///
    /// `asked` turns on the shortcut for short transfers. Give the number of bytes only
    /// for a plain read or write of a TCP stream, and None for everything else. Do not count
    /// buffers that one call cannot take.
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
        mut operation: impl FnMut(&S) -> io::Result<R>,
        is_drained: impl Fn(&R) -> bool,
    ) -> Poll<io::Result<R>> {
        ready!(budget::poll_available(context));
        let result = ready!(self.attempt(
            context.waker(),
            side,
            wait,
            (&mut operation, |op, source| op(source)),
            is_drained
        ));
        budget::spend();
        Poll::Ready(result)
    }

    #[inline]
    fn looking(&self) -> bool {
        budget::looks()
    }
}

impl<S: Watch + std::fmt::Debug> std::fmt::Debug for Io<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Io").field(self.get_ref()).finish()
    }
}

impl<S: Watch> Drop for Io<S> {
    fn drop(&mut self) {
        let registration = self.unregister();
        drop(self.source.take());
        drop(registration);
    }
}

impl<S: Watch> Io<S> {
    fn unregister(&mut self) -> Option<Place> {
        let first = self.place.take()?;
        // The driver has forgotten a source that the kernel refused. Its key can be that of another.
        if first.readiness.is_broken() {
            return Some(first);
        }
        let removed =
            key::first_removed(first.home.kind == Kind::Worker, self.promoted.load(Relaxed));
        if !removed {
            self.leave(&first);
        }
        if removed || first.home.is_closed() {
            self.leave_later_ones(&first);
        }
        Some(first)
    }
}

mod attempt;
pub(crate) mod key;
mod polling;
pub use polling::PollState;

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
    alarm: Option<(Owner, Alarm)>,
    #[cfg(feature = "runtime-debug")]
    site: &'static std::panic::Location<'static>,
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
#[cfg_attr(feature = "runtime-debug", track_caller)]
pub fn sleep(duration: Duration) -> Sleep {
    Sleep {
        due: later(time::now(), duration),
        alarm: None,
        #[cfg(feature = "runtime-debug")]
        site: std::panic::Location::caller(),
        #[cfg(feature = "test-clock")]
        test: match crate::base::current_test_clock() {
            Some(_) => Test::Yes(crate::base::Timer::after(duration)),
            None => Test::Open(duration),
        },
    }
}

impl Future for Sleep {
    type Output = ();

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
        #[cfg(feature = "runtime-debug")]
        crate::debug::waiting_at(crate::debug::Wait::Timer(self.due), Some(self.site));
        if let Some((home, alarm)) = &self.alarm {
            if !away(home) && home.renew(*alarm, context.waker()) {
                return Poll::Pending;
            }
        }
        self.cancel();
        let (home, current) = nearest(false).expect("timer driver");
        self.alarm = Some(alarm(home, current, self.due, context.waker()));
        Poll::Pending
    }
}

/// Wake at `due`, whatever becomes of this runtime.
///
/// Nobody fires the timers of a closed driver. The close sets its mark before it takes and wakes
/// all timers. So it takes this one, or the mark is seen here and the process queue gets it.
pub(crate) fn alarm(
    home: Owner,
    current: Option<usize>,
    due: Instant,
    waker: &Waker,
) -> (Owner, Alarm) {
    let alarm = home.alarm(current, due, waker.clone());
    #[cfg(not(ritsu_model))]
    if home.is_closed() {
        home.cancel(alarm);
        let home = crate::executor::fallback().expect("timer driver");
        let alarm = home.alarm(None, due, waker.clone());
        return (home, alarm);
    }
    (home, alarm)
}

impl Sleep {
    fn cancel(&mut self) {
        if let Some((home, alarm)) = self.alarm.take() {
            home.cancel(alarm);
        }
    }
}

impl Drop for Sleep {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[cfg(all(test, unix, not(ritsu_model), not(miri)))]
mod tests {
    use super::*;
    use std::{os::unix::net::UnixStream, sync::mpsc, task::Wake};

    #[cfg(feature = "replacement-candidate")]
    #[test]
    fn descriptorless_watches_do_not_alias() {
        struct Logical;
        impl Watch for Logical {
            fn watch(&self, _: &Queue, _: u64) -> io::Result<()> {
                Ok(())
            }
            fn forget(&self, _: &Queue) {}
        }
        let bare = Io::new(Logical);
        bare.watch_if_possible().unwrap();
        assert!(bare.place.get().is_none());
        let runtime = runtime::Builder::new(1)
            .replacement_candidate(true)
            .build()
            .unwrap();
        runtime
            .block_on(runtime.spawn(async {
                let a = Io::new(Logical);
                let b = Io::new(Logical);
                a.watch_if_possible().unwrap();
                b.watch_if_possible().unwrap();
                assert_ne!(a.place.get().unwrap().key, b.place.get().unwrap().key);
            }))
            .unwrap();
    }

    #[test]
    fn a_pending_descriptor_repoll_keeps_its_place() {
        struct Notify(mpsc::Sender<u8>, u8);
        impl Wake for Notify {
            fn wake(self: Arc<Self>) {
                self.0.send(self.1).unwrap();
            }
        }
        let (fd, _peer) = UnixStream::pair().unwrap();
        fd.set_nonblocking(true).unwrap();
        let socket = Io::new(fd);
        let (send, seen) = mpsc::channel();
        let waker = |number| Waker::from(Arc::new(Notify(send.clone(), number)));
        let (first, second) = (waker(1), waker(2));
        let read = |_: &UnixStream| Err::<(), _>(io::ErrorKind::WouldBlock.into());
        let (mut a, mut b) = (socket.read_with(read), socket.read_with(read));
        crate::LocalExecutor::new().run_until(std::future::poll_fn(|_| {
            let poll = |op: &mut Operation<'_, _, _>, wake| {
                assert!(Pin::new(op)
                    .poll(&mut Context::from_waker(wake))
                    .is_pending());
            };
            poll(&mut a, &first);
            poll(&mut b, &second);
            poll(&mut a, &first);
            let place = socket.place.get().unwrap();
            let mut wakes = Vec::new();
            place.readiness.set(
                &Event {
                    key: place.key,
                    readable: true,
                    writable: false,
                    closed: false,
                    urgent: false,
                },
                &mut wakes,
            );
            crate::task::deliver(&mut wakes);
            Poll::Ready(())
        }));
        assert_eq!(seen.try_iter().collect::<Vec<_>>(), [1, 2]);
    }

    #[test]
    fn dropping_a_pending_sleep_withdraws_its_alarm() {
        let executor = crate::LocalExecutor::new();
        let mut nap = sleep(Duration::from_secs(60));
        let driver = executor.run_until(std::future::poll_fn(|cx| {
            assert!(Pin::new(&mut nap).poll(cx).is_pending());
            Poll::Ready(nap.alarm.as_ref().unwrap().0.clone())
        }));
        assert_eq!(driver.count_timers(), 1);
        drop(nap);
        assert_eq!(driver.count_timers(), 0);
    }

    #[test]
    fn final_removal_unlists_the_source_before_waking() {
        struct Observe(Owner, mpsc::Sender<usize>);
        impl Wake for Observe {
            fn wake(self: Arc<Self>) {
                self.1.send(self.0.count_sources()).unwrap();
            }
        }
        let runtime = runtime::Builder::new(1).build().unwrap();
        let (fd, _peer) = UnixStream::pair().unwrap();
        fd.set_nonblocking(true).unwrap();
        let socket = Io::new(fd);
        runtime.block_on(async { socket.watch_if_possible().unwrap() });
        let place = socket.place.get().unwrap();
        let (send, seen) = mpsc::channel();
        assert_eq!(place.home.count_sources(), 1);
        let waker = Waker::from(Arc::new(Observe(place.home.clone(), send)));
        assert!(place.readiness.wait_alone(Side::Read, waker));
        drop(socket);
        assert_eq!(seen.try_recv(), Ok(0));
    }
}
