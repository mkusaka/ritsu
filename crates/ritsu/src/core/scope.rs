//! Limits for one client: live tasks, bytes, blocking jobs and time. The application opens a scope
//! for each client, because the runtime cannot know who one is.
//!
//! - A task holds its place from before its spawn to the destruction of its future. What it
//!   spawns belongs to the same scope, on whatever worker it runs, also from a `block_on` inside
//!   it and also after its handle was detached.
//! - Whoever waits for room is served in strict order, see [`crate::moving_core::room`].
//! - Without a limit a spawn never fails and never waits, and it costs a test of a pointer.
//!   A limit that is not set costs nothing either.
//!
//! **What a scope does not cover:**
//!
//! - A thread that a task starts itself, and a closure on the threads for blocking work. They have
//!   no scope unless the code passes the [`Scope`] on and spawns with it.
//! - Memory that nobody charges.
//! - Code that means harm. Whoever has a [`Spawner`] can open another scope. The limits are for
//!   clients whose requests our own code serves.
//!
//! **A future that waits for room has to be polled or dropped.** Once it was woken, it has its place
//! or its bytes. If a `select!` with a long branch only keeps it, others wait for them.
//!
//! **A wait for room can last forever** if those who have the room wait for the caller. A task that
//! waits in its own scope keeps its place meanwhile, so leave room for the children of as many tasks
//! as may spawn at once.
use crate::moving_core::{
    base::{blocking, yield_now},
    room::{NoRoom, Room, Take},
    runtime::{current_limit, Header, Seat, Spawner},
    sys::sync::Mutex,
    task::{discard, Handle, JoinError, Later, Reference, Runnable},
    term::Term,
    time::{later, Clock, Set},
};
use std::{
    future::{poll_fn, Future},
    pin::{pin, Pin},
    sync::{Arc, Weak},
    task::{Context, Poll, Wake, Waker},
    time::{Duration, Instant},
};

#[path = "scope/places.rs"]
mod places;

/// How much a [`Scope`] may have at a time. None is no limit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Limits {
    /// Live tasks.
    pub tasks: Option<usize>,
    /// Bytes that somebody charges with [`Scope::charge`].
    pub bytes: Option<usize>,
    /// Blocking jobs that wait or run.
    pub jobs: Option<usize>,
    /// How long the scope may last, from its creation.
    pub time: Option<Duration>,
}

/// The time limit of a scope. One timer, whatever the scope has.
struct Time {
    term: Arc<Term<Reference<Header>>>,
    begin: Instant,
    due: Instant,
    /// For the timer and for the rest of the work at the end.
    spawner: Spawner,
    /// Taken back with the scope. The timer can fire before it is written here.
    alarm: Mutex<Option<Set>>,
    clock: Clock,
}

pub(crate) struct Limit {
    tasks: Option<Arc<Room>>,
    bytes: Option<Arc<Room>>,
    jobs: Option<Arc<Room>>,
    time: Option<Time>,
}

/// Fires at the end of the time. It does not keep the scope alive.
struct Bell(Weak<Limit>);
impl Wake for Bell {
    fn wake(self: Arc<Self>) {
        if let Some(limit) = self.0.upgrade() {
            Limit::end(&limit);
        }
    }
}

/// The most tasks and waiting calls that one turn stops or wakes at the end of a scope. Whoever
/// fills a scope decides how many there are, and must not decide how long a turn takes.
const PORTION: usize = if cfg!(ritsu_core_model) { 2 } else { 64 };

/// What is left to do at the end of a scope. The tasks are stopped first. Whoever waits is told
/// after that and always in a task, because a waker can block.
struct Rest {
    limit: Arc<Limit>,
    /// The last task that was stopped.
    last: Option<usize>,
    waiting: Later,
}

impl Rest {
    /// Stop the next tasks. False if these were the last ones. This runs no code of a user.
    fn stop(&mut self) -> bool {
        let Some(time) = &self.limit.time else {
            return false;
        };
        // The references leave the lock before they are used.
        let tasks = time.term.portion(self.last, PORTION);
        let more = crate::moving_core::term::advance(&mut self.last, &tasks, PORTION);
        tasks.into_iter().for_each(|(_, task)| task.abort());
        more
    }

    async fn finish(mut self) {
        while self.stop() {
            yield_now().await;
        }
        while !self.waiting.is_empty() {
            self.waiting.portion(PORTION).run();
            yield_now().await;
        }
    }
}

/// Without this, somebody outside of the runtime would wait forever if that ends in between.
impl Drop for Rest {
    fn drop(&mut self) {
        let waiting = std::mem::take(&mut self.waiting);
        if let Some(time) = &self.limit.time {
            time.spawner.announce(waiting);
        }
    }
}

/// The header lies in the allocation of its task, so this is different for all live tasks.
fn number(header: &Header) -> usize {
    std::ptr::from_ref(header).addr()
}

impl Limit {
    /// The timer fired.
    fn end(self: &Arc<Self>) {
        let Some(time) = &self.time else { return };
        let left = time.due.saturating_duration_since(time.clock.now());
        if !left.is_zero() {
            // The end of the runtime wakes all timers, but whoever waits for the time still does.
            self.set_alarm(time, left, true);
            return;
        }
        self.stop(time);
    }

    /// The time is over.
    fn stop(self: &Arc<Self>, time: &Time) {
        // This first, so that nothing gets in while the rest goes on. Whoever then sees a closed
        // room also sees the reason.
        let over = time.term.end().into_values().collect();
        let waiting = self.rooms().map(|room| room.close());
        let mut rest = Rest {
            waiting: waiting.fold(over, Later::and),
            limit: self.clone(),
            last: None,
        };
        // This is inside of the call of a timer, so the wakers have to wait for the task.
        if rest.stop() || !rest.waiting.is_empty() {
            time.spawner.spawn_free(rest.finish()).detach();
        }
    }

    /// The first alarm can ring and be followed by the next one before it is written here. Then it
    /// is spent and must not replace that one.
    fn set_alarm(self: &Arc<Self>, time: &Time, after: Duration, again: bool) {
        let bell = Waker::from(Arc::new(Bell(Arc::downgrade(self))));
        let alarm = time.clock.alarm(&time.spawner, after, bell);
        let mut place = time.alarm.lock().unwrap();
        let old = places::install_alarm(&mut place, alarm, again);
        // Not under the lock.
        drop(place);
        drop(old);
    }

    fn rooms(&self) -> impl Iterator<Item = &Arc<Room>> {
        [&self.tasks, &self.bytes, &self.jobs].into_iter().flatten()
    }

    async fn wait(&self, room: &Option<Arc<Room>>, units: usize) -> Result<(), NoRoom> {
        if self.is_over() {
            return Err(NoRoom::Late);
        }
        let result = match room {
            Some(room) => room.take(units).await,
            None => Ok(()),
        };
        match result {
            Err(NoRoom::Closed) if self.is_over() => Err(NoRoom::Late),
            result => result,
        }
    }

    fn close(&self) {
        // All of them first.
        let waiting = self.rooms().map(|room| room.close());
        waiting.fold(Later::default(), Later::and).run();
    }

    /// Wait until nobody gets the place of a task any more, and say why.
    async fn ended(&self) -> NoRoom {
        // The end of the time closes the room as well. A scope without a room still has its time.
        match (&self.tasks, &self.time) {
            (Some(room), _) => room.closed().await,
            (None, Some(time)) => time.term.over().await,
            (None, None) => std::future::pending().await,
        }
        if self.is_over() {
            NoRoom::Late
        } else {
            NoRoom::Closed
        }
    }

    pub(crate) fn is_over(&self) -> bool {
        self.time.as_ref().is_some_and(|time| time.term.is_over())
    }

    /// Take the place of one task, or say why there is none.
    pub(crate) fn refuses(&self) -> Option<JoinError> {
        // Also without a limit for tasks, whose room would be closed.
        if self.is_over() {
            return Some(JoinError::Late);
        }
        (!self.take()).then_some(JoinError::Full)
    }

    /// False if the time is over. The end of the scope stops every task that entered.
    pub(crate) fn enter(&self, task: &Runnable<Header>) -> bool {
        self.time.as_ref().is_none_or(|time| {
            let number = number(task.header());
            time.term.enter(number, task.reference()).is_ok()
        })
    }

    /// The future of this task is gone.
    pub(crate) fn leave(&self, header: &Header) -> Later {
        if let Some(time) = &self.time {
            // Whoever ends the task still has another reference to it.
            drop(time.term.leave(number(header)));
        }
        self.give_back()
    }

    /// Take the place of one task, without waiting.
    pub(crate) fn take(&self) -> bool {
        self.tasks.as_ref().is_none_or(|room| room.try_take(1))
    }

    /// The task has ended.
    pub(crate) fn give_back(&self) -> Later {
        let room = self.tasks.as_ref();
        room.map_or_else(Later::default, |room| room.give_back(1))
    }
}

/// Tasks, bytes and jobs that share their limits. A clone is the same scope. Dropping it does
/// nothing, and its tasks go on.
#[derive(Clone)]
pub struct Scope {
    spawner: Spawner,
    limit: Arc<Limit>,
}

/// The scope was full or closed. The future comes back and was never polled.
pub struct Rejected<F>(pub F);

impl<F> std::fmt::Debug for Rejected<F> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Rejected")
    }
}

impl Scope {
    /// A scope whose tasks start with this spawner.
    pub fn new(spawner: Spawner, limits: Limits) -> Self {
        let clock = Clock::current();
        let begin = clock.now();
        let room = |most: Option<usize>| most.map(|most| Arc::new(Room::new(most)));
        let limit = Limit {
            tasks: room(limits.tasks),
            bytes: room(limits.bytes),
            jobs: room(limits.jobs),
            time: limits.time.map(|time| Time {
                term: Arc::default(),
                begin,
                due: later(begin, time),
                spawner: spawner.clone(),
                clock,
                alarm: Mutex::new(None),
            }),
        };
        let limit = Arc::new(limit);
        if let (Some(time), Some(after)) = (&limit.time, limits.time) {
            limit.set_alarm(time, after, false);
        }
        Self { spawner, limit }
    }

    /// The scope of the running task. Code that keeps bytes for a client charges them here.
    pub fn current() -> Option<Self> {
        let limit = current_limit()?;
        Some(Self {
            spawner: Spawner::current()?,
            limit,
        })
    }

    /// Start a task, or return the future if the scope or the runtime is full or closed, or if
    /// others wait for room that is not there yet.
    #[cfg_attr(feature = "runtime-debug", track_caller)]
    pub fn try_spawn<F>(&self, future: F) -> Result<Handle<F::Output>, Rejected<F>>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        places::attempt(future, self.limit.refuses(), |future| {
            self.spawner.spawn_charged(future, self.limit.clone())
        })
        .map_err(Rejected)
    }

    /// Wait for the place of one task, before its future is built. Dropping the wait leaves the
    /// line, and a place that it was given goes to the next one.
    ///
    /// The place in the scope comes first and then one in the runtime, so that a client whose scope
    /// is full keeps no place from others.
    pub async fn reserve(&self) -> Result<Permit, NoRoom> {
        self.limit.wait(&self.limit.tasks, 1).await?;
        // Gives the place back if this ends before there is one in the runtime.
        let mut place = Place {
            limit: Some(&self.limit),
            seat: None,
        };
        let seat = match self.spawner.try_seat() {
            Some(seat) => Ok(seat),
            None => self.wait_for_seat(&mut place).await,
        };
        places::handoff(&mut place.limit, seat, || self.clone()).map(Permit)
    }

    /// The runtime is full. This also ends if the scope does.
    async fn wait_for_seat(&self, place: &mut Place<'_>) -> Result<Seat, NoRoom> {
        place.seat = self.spawner.wait_for_seat();
        let mut end = pin!(self.limit.ended());
        poll_fn(|context| {
            // Without a limit there is a place at once.
            let mut look = |context: &mut Context<'_>| {
                let seat = place.seat.as_mut();
                seat.map_or(Poll::Ready(Ok(())), |seat| Pin::new(seat).poll(context))
            };
            let polled = places::select(look(context), || end.as_mut().poll(context));
            if polled.is_pending() {
                // The observer can drop the last old waker. If that returns a seat to a new waker
                // that fails, our number is gone, so look again before the wait.
                return look(context);
            }
            polled
        })
        .await?;
        Ok(self.spawner.taken_seat())
    }

    /// Start a task as soon as there is room. If the scope is closed, the future comes back.
    ///
    /// Dropping the wait drops the future, which was not polled.
    // An async function would store the future twice.
    #[allow(clippy::manual_async_fn)]
    pub fn spawn_wait<F>(
        &self,
        future: F,
    ) -> impl Future<Output = Result<Handle<F::Output>, Rejected<F>>> + use<'_, F>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        async move {
            match self.reserve().await {
                Ok(permit) => Ok(permit.spawn(future)),
                Err(_) => Err(Rejected(future)),
            }
        }
    }

    /// Wait until this many bytes are free and take them. Do that before the memory is
    /// allocated, and drop the result when it is gone.
    ///
    /// # Errors
    /// More than the limit can never be free, so that fails at once.
    pub async fn charge(&self, bytes: usize) -> Result<Charge, NoRoom> {
        self.limit.wait(&self.limit.bytes, bytes).await?;
        Ok(self.charged(bytes))
    }

    /// Take the bytes now, or return None if they are not free or others wait for more than
    /// there is.
    pub fn try_charge(&self, bytes: usize) -> Option<Charge> {
        if self.limit.is_over() {
            return None;
        }
        let room = self.limit.bytes.as_ref();
        room.is_none_or(|room| room.try_take(bytes))
            .then(|| self.charged(bytes))
    }

    fn charged(&self, bytes: usize) -> Charge {
        Charge {
            room: self.limit.bytes.clone(),
            bytes,
        }
    }

    /// Run a closure on the threads for blocking work as soon as the scope has room for a job.
    ///
    /// Dropping the wait before that drops the closure. Afterwards the closure runs to its end,
    /// and its place is free only then, also if nobody waits for it any more.
    pub async fn block<T, F>(&self, job: F) -> Result<T, BlockError>
    where
        T: Send + 'static,
        F: FnOnce() -> T + Send + 'static,
    {
        let room = self.limit.wait(&self.limit.jobs, 1).await;
        room.map_err(BlockError::NoRoom)?;
        let place = Charge {
            room: self.limit.jobs.clone(),
            bytes: 1,
        };
        blocking::spawn(move || {
            // Dropped after the closure and what it owns, also if it panics or never runs.
            let _place = place;
            job()
        })
        .await
        .map_err(BlockError::Job)
    }

    /// Admit nothing any more. Whoever waits for room gets an error. Tasks, bytes and jobs that
    /// were admitted stay, and a spawn inside of them ends with [`JoinError::Full`]. This does
    /// nothing for a limit that is not set.
    pub fn close(&self) {
        self.limit.close();
    }

    /// Wait until the time of the scope is over. Without a limit that never happens.
    ///
    /// At that moment the scope closes, its tasks are aborted, 64 in a turn, and whoever waits for
    /// room gets [`NoRoom::Late`]. A task ends with [`JoinError::Late`] if its future is destroyed
    /// after the end, also if it was aborted by hand just before. A task that computes without a pause
    /// goes on until its next await, because nothing can stop it. [`Self::overdue`] names it.
    /// The same holds for a blocking job, which counts in [`Self::used`].
    pub async fn over(&self) {
        match &self.limit.time {
            Some(time) => time.term.over().await,
            None => std::future::pending().await,
        }
    }

    /// The tasks that are still there although the time is over, by the type of their future.
    /// Right after the end this also has tasks that are about to go. Empty before it.
    pub fn overdue(&self) -> Vec<&'static str> {
        let time = self.limit.time.as_ref();
        let left = time.map_or(Vec::new(), |time| time.term.overdue());
        left.iter().map(Reference::kind).collect()
    }

    /// What is in use now, where there is a limit.
    pub fn used(&self) -> Limits {
        let used = |room: &Option<Arc<Room>>| room.as_ref().map(|room| room.used());
        Limits {
            tasks: used(&self.limit.tasks),
            bytes: used(&self.limit.bytes),
            jobs: used(&self.limit.jobs),
            time: self
                .limit
                .time
                .as_ref()
                .map(|time| time.clock.now().saturating_duration_since(time.begin)),
        }
    }
}

/// The place of one task that was not started yet. Dropping it gives the place back.
#[must_use = "dropping it gives the place back"]
pub struct Permit(Option<(Scope, Seat)>);

impl Permit {
    /// Start the task. This cannot fail. After the end of the runtime the task is cancelled.
    #[cfg_attr(feature = "runtime-debug", track_caller)]
    pub fn spawn<F>(mut self, future: F) -> Handle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        let (Scope { spawner, limit }, seat) = places::take(&mut self.0).expect("spawned once");
        spawner.spawn_seated(future, Some(limit), seat)
    }
}

impl Drop for Permit {
    fn drop(&mut self) {
        if let Some((scope, seat)) = places::take(&mut self.0) {
            // Both, and then the calls.
            scope.limit.give_back().and(seat.give_back()).run();
        }
    }
}

/// The place of one task in a scope, while it waits for one in the runtime.
struct Place<'a> {
    limit: Option<&'a Limit>,
    seat: Option<Take>,
}
impl Drop for Place<'_> {
    fn drop(&mut self) {
        // Both, and then the calls.
        let (seat, own) = self
            .seat
            .as_mut()
            .map_or_else(Default::default, Take::leave);
        let place = self.limit.map_or_else(Later::default, Limit::give_back);
        place.and(seat).run();
        discard(own);
    }
}

/// Bytes that a scope has given out. Dropping it gives them back.
#[must_use = "dropping it gives the bytes back"]
pub struct Charge {
    room: Option<Arc<Room>>,
    bytes: usize,
}

impl Charge {
    /// How many.
    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

impl Drop for Charge {
    fn drop(&mut self) {
        if let Some(room) = &self.room {
            room.give_back(self.bytes).run();
        }
    }
}

/// Why [`Scope::block`] returned no value.
#[derive(Debug)]
pub enum BlockError {
    /// The scope has no room for jobs. The closure was dropped.
    NoRoom(NoRoom),
    /// The closure panicked, or no thread could be started.
    Job(blocking::JobError),
}

impl std::fmt::Display for BlockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NoRoom(error) => error.fmt(f),
            Self::Job(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for BlockError {}

impl Spawner {
    /// Start a task as soon as the scope of the running task and the runtime have room. Without a
    /// limit this starts it with the first poll. If the scope is closed, the result is that of a
    /// task which never started, [`JoinError::Full`].
    ///
    /// **Tasks that all wait here wait for each other**, because each keeps its own place. See
    /// [`Builder::limit`](crate::moving_core::runtime::Builder::limit).
    ///
    /// Dropping the wait drops the future, which was not polled.
    // An async function would store the future twice. The result is a handle that nobody awaited.
    #[allow(clippy::manual_async_fn, clippy::async_yields_async)]
    pub fn spawn_wait<F>(&self, future: F) -> impl Future<Output = Handle<F::Output>> + use<'_, F>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        async move {
            let Some(limit) = current_limit() else {
                let seat = match self.try_seat() {
                    Some(seat) => Ok(seat),
                    None => self.seat().await,
                };
                return match seat {
                    Ok(seat) => self.spawn_seated(future, None, seat),
                    // The runtime refuses it.
                    Err(_) => self.spawn(future),
                };
            };
            let scope = Scope {
                spawner: self.clone(),
                limit,
            };
            match scope.reserve().await {
                Ok(permit) => permit.spawn(future),
                Err(_) if !self.is_open() => Handle::refused(JoinError::Closed),
                Err(_) => Handle::refused(JoinError::Full),
            }
        }
    }
}

#[cfg(all(test, not(ritsu_core_model)))]
mod tests {
    use super::*;
    use crate::moving_core::{
        runtime::{block_on, Builder},
        time,
    };
    use std::{sync::mpsc, task::Context};

    #[test]
    fn cancelling_admission_wakes_the_scope_before_retiring_the_seat_observer() {
        struct Signals(mpsc::Sender<&'static str>);
        impl Wake for Signals {
            fn wake(self: Arc<Self>) {
                self.0.send("ready").unwrap();
            }
        }
        struct Retires(mpsc::Sender<&'static str>);
        impl Wake for Retires {
            fn wake(self: Arc<Self>) {
                self.0.send("seat woke").unwrap();
            }
        }
        impl Drop for Retires {
            fn drop(&mut self) {
                self.0.send("retired").unwrap();
            }
        }
        let scope = Arc::new(Room::new(1));
        let runtime = Arc::new(Room::new(1));
        assert!(scope.try_take(1));
        assert!(runtime.try_take(1));
        let limit = Limit {
            tasks: Some(scope.clone()),
            bytes: None,
            jobs: None,
            time: None,
        };
        let (send, seen) = mpsc::channel();
        let mut next = scope.take(1);
        let waker = Waker::from(Arc::new(Signals(send.clone())));
        assert!(Pin::new(&mut next)
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        let mut seat = runtime.take(1);
        let waker = Waker::from(Arc::new(Retires(send)));
        assert!(Pin::new(&mut seat)
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        drop(waker);
        drop(Place {
            limit: Some(&limit),
            seat: Some(seat),
        });
        assert_eq!(seen.try_iter().collect::<Vec<_>>(), ["ready", "retired"]);
    }

    #[cfg(all(unix, not(miri)))]
    #[test]
    fn a_blocking_destructor_in_an_ended_scope_leaves_event_service_live() {
        use crate::moving_core::source::sleep;

        const LIMIT: Duration = Duration::from_secs(5);
        if std::thread::available_parallelism().map_or(1, usize::from) < 2 {
            return;
        }
        struct Block(
            mpsc::Sender<(std::thread::ThreadId, bool)>,
            Mutex<mpsc::Receiver<()>>,
        );
        impl Block {
            fn enter(&self) {
                let here = std::thread::current();
                let lookout = here.name().is_some_and(|n| n.ends_with("-lookout"));
                let _ = self.0.send((here.id(), lookout));
                let _ = self.1.lock().unwrap().recv_timeout(LIMIT);
            }
        }
        impl Wake for Block {
            fn wake(self: Arc<Self>) {
                self.enter();
            }
        }
        struct OnDrop(Block);
        impl Wake for OnDrop {
            fn wake(self: Arc<Self>) {
                // A wake is not the intended last-registration drop.
                let _ = self.0 .0.send((std::thread::current().id(), true));
            }
        }
        impl Drop for OnDrop {
            fn drop(&mut self) {
                self.0.enter();
            }
        }
        struct Signal(mpsc::Sender<()>);
        impl Wake for Signal {
            fn wake(self: Arc<Self>) {
                let _ = self.0.send(());
            }
        }
        let blocker = || {
            let (entered, on) = mpsc::channel();
            let (release, gate) = mpsc::channel();
            (Block(entered, Mutex::new(gate)), on, release)
        };
        let runtime = Builder::new(2).build().unwrap();
        let scope = Scope::new(
            runtime.spawner(),
            Limits {
                tasks: Some(1),
                ..Limits::default()
            },
        );
        let (destructor, dropped, release_drop) = blocker();
        {
            let mut closed = scope.limit.tasks.as_ref().unwrap().closed();
            let waker = Waker::from(Arc::new(OnDrop(destructor)));
            assert!(Pin::new(&mut closed)
                .poll(&mut Context::from_waker(&waker))
                .is_pending());
            // A forgotten borrowed observer leaves its waker in the room without retaining it.
            std::mem::forget(closed);
        }
        let (up, started) = mpsc::channel();
        let other_up = up.clone();
        let (unblock_other, wait_other) = mpsc::channel::<()>();
        let other = runtime.spawn(async move {
            other_up.send(()).unwrap();
            let _ = wait_other.recv_timeout(LIMIT);
        });
        let (lookout, on_lookout, release_lookout) = blocker();
        let (held, timers) = mpsc::channel();
        let (finish, end) = mpsc::channel::<()>();
        let (signal, fired) = mpsc::channel();
        scope
            .try_spawn(async move {
                let arm = |after, waker: Waker| {
                    let mut timer = Box::pin(sleep(Duration::from_millis(after)));
                    assert!(timer
                        .as_mut()
                        .poll(&mut Context::from_waker(&waker))
                        .is_pending());
                    timer
                };
                let first = arm(20, Waker::from(Arc::new(lookout)));
                up.send(()).unwrap();
                end.recv_timeout(LIMIT).unwrap();
                let next = arm(250, Waker::from(Arc::new(Signal(signal))));
                held.send((first, next, std::thread::current().id()))
                    .unwrap();
            })
            .unwrap()
            .detach();
        drop(scope); // The task header now owns the last reference to the budget.
        started.recv_timeout(LIMIT).unwrap();
        started.recv_timeout(LIMIT).unwrap();
        assert!(on_lookout.recv_timeout(LIMIT).unwrap().1);
        drop(unblock_other);
        finish.send(()).unwrap();
        let timers = timers.recv_timeout(LIMIT).unwrap();
        assert_eq!(dropped.recv_timeout(LIMIT).unwrap(), (timers.2, false));
        let seen = fired.recv_timeout(Duration::from_secs(1));
        drop((release_drop, release_lookout, timers));
        block_on(other).unwrap();
        assert!(
            seen.is_ok(),
            "a blocked registry drop and lookout left the timer unattended"
        );
    }

    fn hour(limits: Limits) -> Limits {
        Limits {
            time: Some(Duration::from_secs(3_600)),
            ..limits
        }
    }

    /// The end of the time, without a wait for it. So no test depends on how fast it is.
    fn end(scope: &Scope) {
        scope.limit.stop(scope.limit.time.as_ref().unwrap());
    }

    // Test-only connection owner. Clones of the budget must not keep a disconnected peer alive.
    struct Connection(Scope);

    impl Connection {
        fn new(runtime: &crate::moving_core::runtime::Runtime, age: Duration) -> Self {
            Self(Scope::new(
                runtime.spawner(),
                Limits {
                    tasks: Some(128),
                    bytes: Some(16 << 20),
                    jobs: Some(1),
                    time: Some(age),
                },
            ))
        }

        // The connection does not wait for a job result. Only the pool can release its place.
        fn try_job(&self, pool: &blocking::Pool, job: impl FnOnce() + Send + 'static) -> bool {
            let limit = &self.0.limit;
            let room = limit.jobs.as_ref().unwrap();
            if limit.is_over() || !room.try_take(1) {
                return false;
            }
            let place = Charge {
                room: Some(room.clone()),
                bytes: 1,
            };
            let limit = limit.clone();
            pool.submit(move || {
                let _place = place;
                if limit.is_over() {
                    drop(job);
                } else {
                    job();
                }
            })
            .is_ok()
        }
    }

    impl Drop for Connection {
        fn drop(&mut self) {
            // Reuse the timer's cancellation sweep. This trial reports disconnect as Late.
            let limit = &self.0.limit;
            let time = limit.time.as_ref().unwrap();
            limit.stop(time);
            // A running job may keep the budget alive long after disconnect.
            let alarm = time.alarm.lock().unwrap().take();
            drop(alarm);
        }
    }

    // Stand in for accept: wrap setup and all requests, not each handler call.
    fn accepted(
        runtime: &crate::moving_core::runtime::Runtime,
        driver: impl Future<Output = ()> + Send + 'static,
    ) -> (Scope, Handle<()>) {
        let owner = Connection::new(runtime, Duration::from_secs(900));
        let budget = owner.0.clone();
        let task = budget
            .try_spawn(async move {
                let _owner = owner;
                driver.await;
            })
            .unwrap();
        (budget, task)
    }

    fn drained(scope: &Scope) {
        let start = Instant::now();
        while scope.used().tasks != Some(0) {
            assert!(start.elapsed() < Duration::from_secs(60));
            std::thread::yield_now();
        }
        assert_eq!(scope.used().bytes, Some(0));
        assert!(scope.try_spawn(async {}).is_err());
    }

    #[test]
    fn accepted_handler_spawns_until_full() {
        let runtime = Builder::new(2).build().unwrap();
        let spawner = runtime.spawner();
        let (budget, driver) = accepted(&runtime, async move {
            let scope = Scope::current().unwrap();
            for _ in 0..127 {
                spawner.spawn(std::future::pending::<()>()).detach();
            }
            // Keep trying after refusal, but bound the test itself.
            for _ in 0..128 {
                assert_eq!(spawner.spawn(async {}).await, Err(JoinError::Full));
                assert_eq!(scope.used().tasks, Some(128));
            }
        });
        block_on(driver).unwrap();
        drained(&budget);
    }

    #[test]
    fn accepted_disconnect_does_not_preempt_a_running_poll() {
        let runtime = Builder::new(2).build().unwrap();
        let (started, running) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let (child, handle) = mpsc::channel();
        let spawner = runtime.spawner();
        let (budget, driver) = accepted(&runtime, async move {
            child.send(spawner.spawn(computes(started, gate))).unwrap();
            std::future::pending::<()>().await;
        });
        running.recv_timeout(Duration::from_secs(60)).unwrap();
        driver.abort();
        assert!(block_on(driver).is_err());
        assert_eq!(budget.overdue().len(), 1);
        assert!(budget.try_charge(1).is_none());
        release.send(()).unwrap();
        assert_eq!(block_on(handle.recv().unwrap()), Err(JoinError::Late));
        drained(&budget);
    }

    #[test]
    fn accepted_return_ends_a_detached_child() {
        let runtime = Builder::new(2).build().unwrap();
        let spawner = runtime.spawner();
        let (started, running) = mpsc::channel();
        let (finish, eof) = crate::channel::oneshot::channel();
        let (budget, driver) = accepted(&runtime, async move {
            spawner
                .spawn(async move {
                    let _bytes = Scope::current().unwrap().try_charge(4096).unwrap();
                    started.send(()).unwrap();
                    std::future::pending::<()>().await;
                })
                .detach();
            eof.await.unwrap();
        });
        running.recv_timeout(Duration::from_secs(60)).unwrap();
        assert_eq!(budget.used().bytes, Some(4096));
        finish.send(()).unwrap();
        block_on(driver).unwrap();
        drained(&budget);
    }

    #[test]
    fn accepted_grace_cut_reaches_children_even_if_driver_blocks() {
        let runtime = Builder::new(2).build().unwrap();
        let spawner = runtime.spawner();
        let (started, running) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let (child, handle) = mpsc::channel();
        let (budget, driver) = accepted(&runtime, async move {
            child
                .send(spawner.spawn(std::future::pending::<()>()))
                .unwrap();
            computes(started, gate).await;
        });
        running.recv_timeout(Duration::from_secs(60)).unwrap();
        end(&budget);
        assert_eq!(block_on(handle.recv().unwrap()), Err(JoinError::Late));
        assert_eq!(budget.overdue().len(), 1);
        release.send(()).unwrap();
        assert_eq!(block_on(driver), Err(JoinError::Late));
        drained(&budget);
    }

    #[test]
    fn accepted_shutdown_ends_driver_and_child() {
        let runtime = Builder::new(2).build().unwrap();
        let spawner = runtime.spawner();
        let (started, running) = mpsc::channel();
        let (budget, driver) = accepted(&runtime, async move {
            spawner
                .spawn(async move {
                    started.send(()).unwrap();
                    std::future::pending::<()>().await;
                })
                .detach();
            std::future::pending::<()>().await;
        });
        running.recv_timeout(Duration::from_secs(60)).unwrap();
        assert_eq!(budget.used().tasks, Some(2));
        runtime.shutdown(Duration::from_secs(60)).unwrap();
        assert!(block_on(driver).is_err());
        assert!(budget.try_charge(1).is_none());
        drained(&budget);
    }

    #[test]
    fn connection_disconnect_reaches_detached_children() {
        let runtime = Builder::new(2).build().unwrap();
        let owner = Connection::new(&runtime, Duration::from_secs(900));
        let budget = owner.0.clone();
        let driver = budget
            .try_spawn(async {
                let scope = Scope::current().unwrap();
                let bytes = scope.try_charge(16 << 20).unwrap();
                let child = scope
                    .try_spawn(async move {
                        let _held = bytes;
                        std::future::pending::<()>().await;
                    })
                    .unwrap();
                child.detach();
            })
            .unwrap();
        block_on(driver).unwrap();
        assert!(budget.try_charge(1).is_none());
        let others: Vec<_> = (1..128)
            .map(|_| budget.try_spawn(std::future::pending::<()>()).unwrap())
            .collect();
        assert!(budget.try_spawn(async {}).is_err());
        budget.close();
        let held = budget.used();
        assert_eq!((held.tasks, held.bytes), (Some(128), Some(16 << 20)));
        println!("close only: tasks {:?}, bytes {:?}", held.tasks, held.bytes);
        drop(owner);
        for task in others {
            assert_eq!(block_on(task), Err(JoinError::Late));
        }
        // No runtime shutdown to clean up a missed child.
        let start = Instant::now();
        while budget.used().tasks != Some(0) {
            assert!(start.elapsed() < Duration::from_secs(60));
            std::thread::yield_now();
        }
        let drained = budget.used();
        assert_eq!((drained.tasks, drained.bytes), (Some(0), Some(0)));
        println!(
            "after drain: tasks {:?}, bytes {:?}",
            drained.tasks, drained.bytes
        );
    }

    #[test]
    fn connection_refuses_jobs_and_keeps_the_charge_through_disconnect() {
        let runtime = Builder::new(1).build().unwrap();
        let pool = blocking::Pool::new(1, 1).unwrap();
        let expired = Connection::new(&runtime, Duration::ZERO);
        block_on(expired.0.over());
        assert!(!expired.try_job(&pool, || ()));
        assert!(expired.0.try_spawn(async {}).is_err());
        assert!(expired.0.try_charge(1).is_none());
        let open = || Connection::new(&runtime, Duration::from_secs(900));
        let owner = open();
        let budget = owner.0.clone();
        let (started, running) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        let bytes = budget.try_charge(4096).unwrap();
        assert!(owner.try_job(&pool, move || {
            let _held = bytes;
            started.send(()).unwrap();
            gate.recv().unwrap();
        }));
        running.recv_timeout(Duration::from_secs(60)).unwrap();
        assert!(!owner.try_job(&pool, || ()));
        let other = open();
        let queued = other.0.clone();
        let (ran, result) = mpsc::channel();
        assert!(other.try_job(&pool, move || ran.send(()).unwrap()));
        drop(other);
        assert_eq!(queued.used().jobs, Some(1));
        let third = open();
        assert!(!third.try_job(&pool, || ()));
        assert_eq!(third.0.used().jobs, Some(0), "pool refusal rolls back");
        drop(owner);
        let time = budget.limit.time.as_ref().unwrap();
        assert!(time.alarm.lock().unwrap().is_none());
        let held = budget.used();
        assert_eq!((held.jobs, held.bytes), (Some(1), Some(4096)));
        release.send(()).unwrap();
        pool.shutdown();
        let drained = budget.used();
        assert_eq!((drained.jobs, drained.bytes), (Some(0), Some(0)));
        assert_eq!(queued.used().jobs, Some(0));
        assert_eq!(result.try_recv(), Err(mpsc::TryRecvError::Disconnected));
    }

    #[cfg(feature = "test-clock")]
    #[test]
    fn the_connection_age_ends_admission_and_cancels_existing_work() {
        let runtime = Builder::new(1).build().unwrap();
        let clock = time::TestClock::new();
        let age = Duration::from_secs(900);
        let owner = clock.enter(|| Connection::new(&runtime, age));
        let budget = &owner.0;
        let task = budget.try_spawn(std::future::pending::<()>()).unwrap();
        clock.advance(age - Duration::from_secs(1));
        assert!(budget.try_charge(1).is_some());
        assert!(!task.is_finished());
        clock.advance(Duration::from_secs(2));
        assert_eq!(block_on(task), Err(JoinError::Late));
        assert!(budget.try_spawn(async {}).is_err());
        assert!(budget.try_charge(1).is_none());
        assert!(matches!(
            block_on(budget.block(|| ())),
            Err(BlockError::NoRoom(NoRoom::Late))
        ));
        runtime.shutdown(Duration::from_secs(60)).unwrap();
    }

    #[test]
    #[cfg_attr(miri, ignore = "the idle threads of the shared pool outlive the test")]
    fn shutdown_drains_tasks_but_not_the_bytes_of_a_queued_job() {
        let runtime = Builder::new(1).build().unwrap();
        let pool = blocking::Pool::new(1, 1).unwrap();
        let age = Duration::from_secs(900);
        let busy = Connection::new(&runtime, age);
        let (started, running) = mpsc::channel();
        let (release, gate) = mpsc::channel();
        assert!(busy.try_job(&pool, move || {
            started.send(()).unwrap();
            gate.recv_timeout(Duration::from_secs(60)).unwrap();
        }));
        running.recv_timeout(Duration::from_secs(60)).unwrap();

        let owner = Connection::new(&runtime, age);
        let budget = owner.0.clone();
        let task = budget.try_spawn(std::future::pending::<()>()).unwrap();
        let bytes = budget.try_charge(16 << 20).unwrap();
        let (ran, result) = mpsc::channel();
        assert!(owner.try_job(&pool, move || ran.send(bytes).unwrap()));
        assert!(budget.try_charge(1).is_none());
        assert!(busy.0.try_charge(16 << 20).is_some());
        runtime.shutdown(Duration::from_secs(60)).unwrap();
        assert!(block_on(task).unwrap_err().is_cancelled());
        drop(owner);
        let held = budget.used();
        assert_eq!(
            (held.tasks, held.jobs, held.bytes),
            (Some(0), Some(1), Some(16 << 20))
        );
        release.send(()).unwrap();
        pool.shutdown();
        assert!(matches!(
            result.try_recv(),
            Err(mpsc::TryRecvError::Disconnected)
        ));
        let drained = budget.used();
        assert_eq!((drained.jobs, drained.bytes), (Some(0), Some(0)));
    }

    // No timer of the driver is early today. If one ever is, the scope still has to end.
    #[test]
    fn a_timer_that_is_early_is_set_again() {
        let runtime = Builder::new(1).build().unwrap();
        let limits = Limits {
            time: Some(Duration::from_millis(100)),
            ..Limits::default()
        };
        let scope = Scope::new(runtime.spawner(), limits);
        let time = scope.limit.time.as_ref().unwrap();
        for _ in 0..3 {
            // As if it had fired.
            let alarm = time.alarm.lock().unwrap().take().unwrap();
            drop(alarm);
            Limit::end(&scope.limit);
            if time::now() < time.due {
                assert!(!scope.limit.is_over(), "it ended too early");
            }
            if time.alarm.lock().unwrap().is_none() {
                // This one was not early any more.
                break;
            }
        }
        block_on(scope.over());
        assert!(time::now() >= time.due);
    }

    // More than one turn stops, of each kind.
    #[test]
    fn the_end_reaches_many_tasks_and_everybody_who_waits() {
        const MANY: usize = if cfg!(miri) { 2 * PORTION } else { 1_000 };
        let runtime = Builder::new(2).build().unwrap();
        let limits = hour(Limits {
            bytes: Some(1),
            jobs: Some(1),
            ..Limits::default()
        });
        let scope = Scope::new(runtime.spawner(), limits);
        let sleepers: Vec<_> = (0..MANY)
            .map(|_| scope.try_spawn(std::future::pending::<()>()).unwrap())
            .collect();
        // Held by nobody who ends with the scope.
        let byte = scope.try_charge(1).unwrap();
        let mut waits: Vec<_> = (0..MANY).map(|_| Box::pin(scope.charge(1))).collect();
        let mut context = Context::from_waker(Waker::noop());
        for wait in &mut waits {
            assert!(wait.as_mut().poll(&mut context).is_pending());
        }
        end(&scope);
        for wait in waits {
            assert_eq!(block_on(wait).err(), Some(NoRoom::Late));
        }
        for sleeper in sleepers {
            assert_eq!(block_on(sleeper), Err(JoinError::Late));
        }
        assert!(scope.overdue().is_empty());
        drop(byte);
    }

    // Somebody can wait with code that blocks. The tasks are stopped all the same, and the timer that
    // ends the scope goes on.
    #[test]
    fn the_end_does_not_wait_for_whoever_waits_for_it() {
        struct Blocks(mpsc::Sender<()>, std::sync::Mutex<mpsc::Receiver<()>>);
        impl Wake for Blocks {
            fn wake(self: Arc<Self>) {
                self.0.send(()).unwrap();
                let _ = self.1.lock().unwrap().recv();
            }
        }
        // One worker for the waker that blocks, and one for the rest.
        let runtime = Builder::new(2).build().unwrap();
        let scope = Scope::new(runtime.spawner(), hour(Limits::default()));
        let tasks: Vec<_> = (0..2 * PORTION)
            .map(|_| scope.try_spawn(std::future::pending::<()>()).unwrap())
            .collect();
        let (called, wait) = mpsc::channel();
        let (open, gate) = mpsc::channel();
        let waker = Waker::from(Arc::new(Blocks(called, std::sync::Mutex::new(gate))));
        let mut over = pin!(scope.over());
        let pending = over.as_mut().poll(&mut Context::from_waker(&waker));
        assert!(pending.is_pending());
        // All of this hangs if it waits for the waker.
        end(&scope);
        for task in tasks {
            assert_eq!(block_on(task), Err(JoinError::Late));
        }
        wait.recv().unwrap();
        drop(open);
    }

    async fn computes(started: mpsc::Sender<()>, stop: mpsc::Receiver<()>) {
        started.send(()).unwrap();
        // No await, so nothing can stop it.
        stop.recv().unwrap();
        std::future::pending::<()>().await;
    }

    #[test]
    fn a_task_that_cannot_be_stopped_is_named_after_the_end() {
        let runtime = Builder::new(2).build().unwrap();
        let scope = Scope::new(runtime.spawner(), hour(Limits::default()));
        let (started, running) = mpsc::channel();
        let (stop, stopped) = mpsc::channel();
        let busy = scope.try_spawn(computes(started, stopped)).unwrap();
        let asleep = scope.try_spawn(std::future::pending::<()>()).unwrap();
        running.recv().unwrap();
        assert!(scope.overdue().is_empty(), "nothing is late before the end");
        end(&scope);
        block_on(scope.over());
        assert_eq!(block_on(asleep), Err(JoinError::Late));
        let names = scope.overdue();
        assert_eq!(names.len(), 1);
        assert!(names[0].contains("scope::tests::computes"), "{names:?}");
        assert!(!busy.is_finished());
        stop.send(()).unwrap();
        let late = block_on(busy).unwrap_err();
        assert!(late.is_late() && late.is_cancelled());
        assert!(scope.overdue().is_empty());
        // Nothing starts any more, although there is no limit for tasks, bytes or jobs.
        assert!(scope.try_spawn(async {}).is_err());
        assert!(scope.try_charge(1).is_none());
        assert_eq!(block_on(scope.charge(1)).err(), Some(NoRoom::Late));
        assert!(matches!(
            block_on(scope.block(|| ())),
            Err(BlockError::NoRoom(NoRoom::Late))
        ));
    }

    // The runtime can end while a scope is made. Its first alarm then rings and is followed by the
    // next one before the constructor writes the first one down.
    #[test]
    #[cfg_attr(miri, ignore = "the thread of the process queue never ends")]
    fn the_first_alarm_does_not_replace_the_one_that_followed_it() {
        let runtime = Builder::new(1).build().unwrap();
        let limits = Limits {
            time: Some(Duration::from_millis(100)),
            ..Limits::default()
        };
        let scope = Scope::new(runtime.spawner(), limits);
        runtime.shutdown(Duration::from_secs(60)).unwrap();
        // The late write. This one stands for a spent alarm, as it does not ring in time.
        let limit = &scope.limit;
        limit.set_alarm(
            limit.time.as_ref().unwrap(),
            Duration::from_secs(3600),
            false,
        );
        let (done, wait) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            block_on(scope.over());
            let _ = done.send(());
        });
        let over = wait.recv_timeout(Duration::from_secs(10));
        over.expect("the next alarm was taken back");
    }

    // The end can come after a spawn has asked and before the task is in the list of its worker.
    // Such a task has no place there, and must not give up that of another one.
    #[test]
    fn a_task_that_comes_too_late_leaves_the_others_listed() {
        let runtime = Builder::new(1).build().unwrap();
        let first = runtime.spawn(std::future::pending::<()>());
        let limits = Limits {
            time: Some(Duration::ZERO),
            ..Limits::default()
        };
        let scope = Scope::new(runtime.spawner(), limits);
        block_on(scope.over());
        let limit = scope.limit.clone();
        let late = block_on(
            scope
                .spawner
                .spawn_charged(async {}, limit)
                .unwrap_or_else(|_| unreachable!("the runtime has no limit")),
        );
        assert_eq!(late, Err(JoinError::Late));
        // This cancels what is in the list.
        runtime.shutdown(Duration::from_secs(60)).unwrap();
        assert!(first.is_finished(), "it was forgotten");
        assert_eq!(block_on(first), Err(JoinError::Cancelled));
    }
}
