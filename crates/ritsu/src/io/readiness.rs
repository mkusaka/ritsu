//! Wait registration and retries shared by the epoll and kqueue drivers.
use super::{
    driver::{check, Async},
    polling::{PollState, Waiters},
};
#[cfg(not(feature = "inline-readiness"))]
use crate::primitives::BorrowedEvent as Edge;
use crate::{coop, primitives::Listener};
#[cfg(feature = "inline-readiness")]
#[path = "edge.rs"]
mod edge;
#[cfg(feature = "inline-readiness")]
use edge::Edge;
use rustix::{event::PollFlags, io::Errno};
use std::{
    fmt,
    future::Future,
    io,
    os::fd::{AsFd, AsRawFd, BorrowedFd, RawFd},
    pin::Pin,
    sync::{
        atomic::{AtomicBool, Ordering},
        OnceLock,
    },
    task::{ready, Context, Poll},
};

include!("readiness_steps.rs");
// The shared bodies are private. Expose them to the sibling drivers.
macro_rules! driver_items {
    ($($(#[$attribute:meta])* fn $name:ident $(<$($generic:ident),*>)? ($($args:tt)*) $(-> $output:ty)? $body:block)*) => {
        $($(#[$attribute])* pub(super) fn $name $(<$($generic),*>)? ($($args)*) $(-> $output)? $body)*
    };
}
readiness_steps!(driver_items);
#[cfg(feature = "retained-readiness")]
generation_steps!(driver_items);
#[cfg(any(target_os = "linux", test))]
drain_steps!(driver_items);
registry_steps!(driver_items);
shutdown_steps!(driver_items);

/// Waiters for one direction of a descriptor.
#[derive(Default)]
pub(super) struct Direction {
    #[cfg(feature = "retained-readiness")]
    reports: std::sync::atomic::AtomicUsize,
    // Futures borrow this queue and never allocate for it.
    futures: Edge,
    // Hand-written polls keep an owned listener between calls.
    polls: Waiters,
}

impl Direction {
    #[cfg(all(test, not(miri)))]
    pub(super) fn abandon(&self, cx: &mut Context<'_>) {
        // Forget the borrowed registration just as forgetting a pending read would.
        let mut wait = self.futures.listen();
        assert!(Pin::new(&mut wait).poll(cx).is_pending());
        std::mem::forget(wait);
    }

    #[cfg(feature = "retained-readiness")]
    fn generation(&self, enrolled: bool) -> usize {
        // Inline overflow is lazy: publish its installation to a later report
        // even when the notifier has not seen the OnceLock yet.
        if cfg!(feature = "inline-readiness") && enrolled {
            return self.reports.fetch_add(0, Ordering::AcqRel);
        }
        self.reports.load(Ordering::Acquire)
    }

    pub(super) fn notify_guarded(&self) {
        #[cfg(feature = "runtime-debug")]
        let _source = crate::runtime_debug::from(crate::runtime_debug::Event::Readiness, 0);
        #[cfg(feature = "retained-readiness")]
        self.reports
            .update(Ordering::AcqRel, Ordering::Acquire, advance_report);
        self.futures.notify_guarded();
        self.polls.notify_guarded();
    }
}

#[derive(Default)]
pub(super) struct Interest {
    #[cfg(any(target_os = "linux", test))]
    stream: std::sync::atomic::AtomicUsize,
    pub(super) readers: Direction,
    pub(super) writers: Direction,
    // Set before the last notification when the driver has failed.
    pub(super) failure: OnceLock<Errno>,
    // Of an accepted socket that a server counts. Set before the Arc is made,
    // and dropped with its last owner: the socket or its Keep.
    #[allow(dead_code)] // Held for its drop.
    held: Option<crate::io::Held>,
}

/// What [crate::io::Keep] owns.
pub(super) type Kept = std::sync::Arc<Interest>;

impl Interest {
    pub(super) fn holding(held: Option<crate::io::Held>) -> Self {
        Self {
            held,
            ..Self::default()
        }
    }

    #[cfg(any(target_os = "linux", test))]
    pub(super) fn report_read(&self, stop: bool) {
        self.stream
            .update(Ordering::AcqRel, Ordering::Acquire, |word| {
                report_read(word, stop)
            });
        self.readers.notify_guarded();
    }

    // PollState can outlive the descriptor, unlike borrowed operations.
    pub(super) fn end_polls(&self) {
        self.readers.polls.notify_guarded();
        self.writers.polls.notify_guarded();
    }

    pub(super) fn retire_abandoned(&self) {
        self.readers.futures.retire();
        self.writers.futures.retire();
    }

    pub(super) fn fail(&self, error: Errno) {
        let _ = self.failure.set(error);
        self.readers.notify_guarded();
        self.writers.notify_guarded();
    }
}

/// One operation on a registered descriptor.
struct Attempt<'a, T> {
    fd: &'a T,
    source: &'a Direction,
    failure: &'a OnceLock<Errno>,
}

fn poll_budget(slot: &mut Option<Listener>, cx: &mut Context<'_>, interrupted: bool) -> Poll<()> {
    let budget = if interrupted {
        coop::poll_retry_interrupted(cx)
    } else {
        coop::poll_checkpoint(cx)
    };
    if budget.is_ready() {
        return Poll::Ready(());
    }
    // The checkpoint already scheduled us. Replace a previous caller's
    // waker too, unless the edge has already detached the listener.
    if let Some(wait) = slot {
        let _ = Pin::new(wait).poll(cx);
    }
    Poll::Pending
}

impl<T> Attempt<'_, T> {
    async fn run<R>(self, mut op: impl FnMut(&T, bool) -> io::Result<R>) -> io::Result<R> {
        coop::checkpoint().await;
        let mut listener = None;
        // The control always rechecks; only the experiment needs a report sample in its future.
        #[cfg(feature = "retained-readiness")]
        let mut missed = None;
        loop {
            #[cfg(feature = "retained-readiness")]
            let seen = self.source.generation(listener.is_some());
            #[cfg(feature = "retained-readiness")]
            let reuse = unchanged(missed.take(), seen);
            #[cfg(not(feature = "retained-readiness"))]
            let reuse = false;
            match op(self.fd, reuse) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                    retry_interrupted(self.failure.get().copied())?;
                    coop::retry_interrupted().await;
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    // Even a reused miss must check failure after enrollment.
                    if let Some(wait) = retry_interest(&mut listener, self.failure.get().copied())?
                    {
                        #[cfg(feature = "runtime-debug")]
                        let wait = crate::runtime_debug::observe_wait(
                            crate::runtime_debug::Wait::Io,
                            wait,
                        );
                        wait.await;
                        // A racing edge can settle every listener before
                        // its first poll, even if a peer drains the socket.
                        coop::checkpoint().await;
                    } else {
                        listener = Some(self.source.futures.listen());
                        #[cfg(feature = "retained-readiness")]
                        {
                            missed = Some(seen);
                        }
                    }
                }
                result => return result,
            }
        }
    }

    fn poll<R>(
        self,
        slot: &mut Option<Listener>,
        cx: &mut Context<'_>,
        op: impl FnMut(&T) -> io::Result<R>,
    ) -> Poll<io::Result<R>> {
        let result = ready!(self.poll_retry(slot, cx, op));
        // The syscall may already have consumed bytes. Retiring a previous
        // caller's observer must not unwind past that committed result.
        if let Some(wait) = slot.take() {
            let _ = crate::blocking::isolated(|| drop(wait));
        }
        Poll::Ready(result)
    }

    // The same decisions as run. The listener outlives a pending return, so
    // an edge between two polls stays recorded in it.
    fn poll_retry<R>(
        self,
        slot: &mut Option<Listener>,
        cx: &mut Context<'_>,
        mut op: impl FnMut(&T) -> io::Result<R>,
    ) -> Poll<io::Result<R>> {
        ready!(poll_budget(slot, cx, false));
        loop {
            match op(self.fd) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                    retry_interrupted(self.failure.get().copied())?;
                    ready!(poll_budget(slot, cx, true));
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    // A listener found here was registered before this attempt.
                    if let Some(mut wait) = retry_interest(slot, self.failure.get().copied())? {
                        if Pin::new(&mut wait).poll(cx).is_pending() {
                            #[cfg(feature = "runtime-debug")]
                            crate::runtime_debug::waiting(crate::runtime_debug::Wait::Io);
                            *slot = Some(wait);
                            return Poll::Pending;
                        }
                        ready!(poll_budget(slot, cx, false));
                    } else {
                        *slot = Some(self.source.polls.subscribe());
                    }
                }
                result => return Poll::Ready(result),
            }
        }
    }
}

impl<T: AsFd> Async<T> {
    fn attempt<'a>(&'a self, source: &'a Direction) -> Attempt<'a, T> {
        Attempt {
            fd: self.get_ref(),
            source,
            failure: &self.interest().failure,
        }
    }

    // Check the home after subscription even when reusing a miss. A
    // subscription kept from an earlier poll needs the check at once.
    fn at_home<'a, R>(
        &'a self,
        mut subscribed: bool,
        mut op: impl FnMut(&T) -> io::Result<R> + 'a,
    ) -> impl FnMut(&T, bool) -> io::Result<R> + 'a {
        let home = self.home();
        let interest = self.shared_interest();
        move |fd, reuse| {
            if std::mem::replace(&mut subscribed, true) {
                home.settle(fd.as_fd(), interest)?;
            }
            if reuse {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            op(fd)
        }
    }

    /// Run a nonblocking read operation until it stops returning WouldBlock.
    /// Interrupted calls are retried. Cancellation removes the wait. The
    /// operation never runs while suspended, so no completed result is lost.
    pub async fn read_with<R>(&self, op: impl FnMut(&T) -> io::Result<R>) -> io::Result<R> {
        let op = self.at_home(false, op);
        self.attempt(&self.interest().readers).run(op).await
    }

    /// Like [read_with](Self::read_with), waiting for write readiness.
    pub async fn write_with<R>(&self, op: impl FnMut(&T) -> io::Result<R>) -> io::Result<R> {
        let op = self.at_home(false, op);
        self.attempt(&self.interest().writers).run(op).await
    }

    /// Poll form of [read_with](Self::read_with) for hand-written futures
    /// and streams. The operation runs on every call that has cooperative
    /// budget. Pending means the operation would block or the budget ran
    /// out. A deferred poll schedules a retry and refreshes any active
    /// registration. Dropping the state cancels the wait.
    pub fn poll_read_with<R>(
        &self,
        state: &mut PollState,
        cx: &mut Context<'_>,
        op: impl FnMut(&T) -> io::Result<R>,
    ) -> Poll<io::Result<R>> {
        state.stream_blocked = false;
        let mut op = self.at_home(state.read.is_some(), op);
        self.attempt(&self.interest().readers)
            .poll(&mut state.read, cx, |fd| op(fd, false))
    }

    // Recheck the same descriptor latch on both sides of listener enrollment.
    #[cfg(any(target_os = "linux", test))]
    pub(super) fn poll_epoll_stream(
        &self,
        state: &mut PollState,
        cx: &mut Context<'_>,
        asked: usize,
        mut read: impl FnMut(&T) -> io::Result<usize>,
    ) -> Poll<io::Result<usize>>
    where
        T: 'static,
    {
        let stream = &self.interest().stream;
        self.poll_stream_read(state, cx, |fd| {
            let seen = stream.load(Ordering::Acquire);
            if seen % 2 != 0 {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            let count = read(fd)?;
            if let Some(next) = drain_read(seen, count, asked) {
                // Unix ancillary data can split a read with bytes still queued.
                if std::any::TypeId::of::<T>() == std::any::TypeId::of::<std::net::TcpStream>()
                    || matches!(check(fd, PollFlags::IN | PollFlags::PRI), Err(e) if e.kind() == io::ErrorKind::WouldBlock)
                {
                    let _ = stream.compare_exchange(seen, next, Ordering::AcqRel, Ordering::Acquire);
                }
            }
            Ok(count)
        })
    }

    // Only stream reads can reuse a previous WouldBlock. Feed it through the
    // normal failure and listener checks once, after budget and relocation.
    pub(super) fn poll_stream_read<R>(
        &self,
        state: &mut PollState,
        cx: &mut Context<'_>,
        mut read: impl FnMut(&T) -> io::Result<R>,
    ) -> Poll<io::Result<R>> {
        let mut blocked = state.stream_blocked;
        let mut reuse = blocked;
        let result = self.poll_read_with(state, cx, |fd| {
            if std::mem::take(&mut reuse) {
                return Err(io::ErrorKind::WouldBlock.into());
            }
            let result = read(fd);
            // Interrupted can defer with a ticket but without a completed recheck.
            blocked = matches!(&result, Err(e) if e.kind() == io::ErrorKind::WouldBlock);
            result
        });
        state.stream_blocked = blocked && state.read.is_some();
        result
    }

    /// Like [poll_read_with](Self::poll_read_with), waiting for write readiness.
    pub fn poll_write_with<R>(
        &self,
        state: &mut PollState,
        cx: &mut Context<'_>,
        op: impl FnMut(&T) -> io::Result<R>,
    ) -> Poll<io::Result<R>> {
        let mut op = self.at_home(state.write.is_some(), op);
        self.attempt(&self.interest().writers)
            .poll(&mut state.write, cx, |fd| op(fd, false))
    }

    /// Wait until a write attempt would not block. Another task can still
    /// use up the readiness first.
    pub async fn writable(&self) -> io::Result<()> {
        self.write_with(|s| check(s, PollFlags::OUT)).await
    }

    /// Wait until a read attempt would not block. Another task can still
    /// use up the readiness first.
    pub async fn readable(&self) -> io::Result<()> {
        self.read_with(|s| check(s, PollFlags::IN)).await
    }
}

impl<T: AsFd> AsFd for Async<T> {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.get_ref().as_fd()
    }
}

impl<T: AsFd> AsRawFd for Async<T> {
    fn as_raw_fd(&self) -> RawFd {
        self.as_fd().as_raw_fd()
    }
}

impl<T: AsFd + fmt::Debug> fmt::Debug for Async<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Async").field(self.get_ref()).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{time::timeout, LocalExecutor};
    use std::{
        future::poll_fn,
        io::{Read, Write},
        os::unix::net::UnixStream,
        sync::{
            atomic::{AtomicUsize, Ordering},
            mpsc, Arc,
        },
        task::{Wake, Waker},
        time::Duration,
    };
    const LIMIT: Duration = Duration::from_secs(20);

    #[test]
    fn small_request_receives() {
        let (fd, _peer) = UnixStream::pair().unwrap();
        let a = Async::new(fd).unwrap();
        let mut state = PollState::default();
        let mut cx = Context::from_waker(Waker::noop());
        for shortcut in [false, true] {
            let mut calls = 0;
            let mut receive = |_: &UnixStream| {
                calls += 1;
                if calls == 1 {
                    Ok(32usize)
                } else {
                    Err(io::ErrorKind::WouldBlock.into())
                }
            };
            let mut poll = || {
                if shortcut {
                    a.poll_epoll_stream(&mut state, &mut cx, 4096, &mut receive)
                } else {
                    a.poll_stream_read(&mut state, &mut cx, &mut receive)
                }
            };
            assert!(matches!(poll(), Poll::Ready(Ok(32))));
            assert!(poll().is_pending());
            assert!(poll().is_pending());
            println!(
                "shortcut={shortcut}: {calls} receives, {} empty/request",
                calls - 1
            );
            assert_eq!(calls, if shortcut { 1 } else { 3 });
            state = PollState::default();
        }
    }

    #[test]
    fn read_report_clears_the_drain_before_waking() {
        struct Observe(Arc<Interest>, mpsc::Sender<usize>);
        impl Wake for Observe {
            fn wake(self: Arc<Self>) {
                self.1.send(self.0.stream.load(Ordering::Acquire)).unwrap();
            }
        }
        let interest = Arc::new(Interest {
            stream: AtomicUsize::new(1),
            ..Interest::default()
        });
        let (send, observed) = mpsc::channel();
        let waker = Waker::from(Arc::new(Observe(interest.clone(), send)));
        let mut wait = std::pin::pin!(interest.readers.futures.listen());
        assert!(wait
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        interest.report_read(false);
        assert_eq!(observed.try_recv(), Ok(2));
    }

    #[test]
    fn short_tcp_read_cannot_consume_a_new_report_or_terminal_state() {
        use std::net::{TcpListener, TcpStream};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut peer = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let fd = listener.accept().unwrap().0;
        peer.write_all(b"a").unwrap();
        fd.set_read_timeout(Some(LIMIT)).unwrap();
        assert_eq!(fd.peek(&mut [0]).unwrap(), 1);
        let a = Async::new(fd).unwrap();
        let mut state = PollState::default();
        let mut cx = Context::from_waker(Waker::noop());
        let mut buf = [0; 8];

        let first = a.poll_epoll_stream(&mut state, &mut cx, 8, |mut fd| {
            let n = fd.read(&mut buf)?;
            peer.write_all(b"b").unwrap();
            a.interest().report_read(false);
            Ok(n)
        });
        assert!(matches!(first, Poll::Ready(Ok(1))));
        assert_eq!(buf[0], b'a');
        assert_eq!(a.interest().stream.load(Ordering::Acquire) % 2, 0);
        a.interest().report_read(true);
        a.interest().report_read(false);
        let next = poll_fn(|cx| a.poll_epoll_stream(&mut state, cx, 8, |mut fd| fd.read(&mut buf)));
        assert_eq!(
            LocalExecutor::new()
                .run_until(timeout(LIMIT, next))
                .unwrap()
                .unwrap(),
            1
        );
        assert_eq!(buf[0], b'b');
        assert!(matches!(
            a.poll_epoll_stream(&mut state, &mut cx, 8, |_| Ok(1)),
            Poll::Ready(Ok(1))
        ));
    }

    #[test]
    fn drained_waiters_wake_on_half_or_full_close() {
        for half in [true, false] {
            let (fd, peer) = UnixStream::pair().unwrap();
            let a = Async::new(fd).unwrap();
            let mut states = [PollState::default(), PollState::default()];
            let (send, wakes) = mpsc::channel();
            let waker = Waker::from(Arc::new(Signal(send)));
            let mut cx = Context::from_waker(&waker);
            assert!(matches!(
                a.poll_epoll_stream(&mut states[0], &mut cx, 8, |_| Ok(1)),
                Poll::Ready(Ok(1))
            ));
            let mut poll = |state: &mut PollState| {
                a.poll_epoll_stream(state, &mut cx, 8, |mut fd| fd.read(&mut [0; 8]))
            };
            for state in &mut states {
                assert!(poll(state).is_pending());
            }
            if half {
                peer.shutdown(std::net::Shutdown::Write).unwrap();
            } else {
                drop(peer);
            }
            // In CI epoll itself must publish the close.
            #[cfg(target_os = "macos")]
            a.interest().report_read(true);
            for state in &mut states {
                wakes.recv_timeout(LIMIT).unwrap();
                assert!(matches!(poll(state), Poll::Ready(Ok(0))));
            }
        }
    }

    #[test]
    fn unix_short_boundary_with_queued_bytes_is_not_a_drain() {
        let (fd, mut peer) = UnixStream::pair().unwrap();
        let a = Async::new(fd).unwrap();
        peer.write_all(b"ab").unwrap();
        let mut state = PollState::default();
        let mut cx = Context::from_waker(Waker::noop());
        let mut poll = || a.poll_epoll_stream(&mut state, &mut cx, 8, |mut fd| fd.read(&mut [0]));
        assert!(matches!(poll(), Poll::Ready(Ok(1))));
        assert!(matches!(poll(), Poll::Ready(Ok(1))));
    }

    #[test]
    fn failure_is_visible_to_reentrant_reader() {
        struct Check(Arc<Interest>, AtomicBool);
        impl Wake for Check {
            fn wake(self: Arc<Self>) {
                self.1
                    .store(self.0.failure.get() == Some(&Errno::IO), Ordering::SeqCst);
            }
        }
        let interest = Arc::new(Interest::default());
        let check = Arc::new(Check(interest.clone(), AtomicBool::new(false)));
        let waker = Waker::from(check.clone());
        let mut wait = std::pin::pin!(interest.readers.futures.listen());
        assert!(wait
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        interest.fail(Errno::IO);
        assert!(check.1.load(Ordering::SeqCst));
    }

    #[derive(Default)]
    struct Count(AtomicUsize);
    impl Wake for Count {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    impl Count {
        fn get(&self) -> usize {
            self.0.load(Ordering::SeqCst)
        }
    }
    struct Signal(mpsc::Sender<()>);
    impl Wake for Signal {
        fn wake(self: Arc<Self>) {
            let _ = self.0.send(());
        }
    }
    fn blocked(_: &UnixStream) -> io::Result<()> {
        Err(io::ErrorKind::WouldBlock.into())
    }
    fn byte(mut fd: &UnixStream) -> io::Result<u8> {
        let mut byte = [0];
        fd.read_exact(&mut byte).map(|_| byte[0])
    }

    #[test]
    fn committed_poll_survives_panicking_observer_retirement() {
        struct Hostile(Arc<AtomicUsize>);
        impl Wake for Hostile {
            fn wake(self: Arc<Self>) {
                self.0.fetch_add(10, Ordering::SeqCst);
            }
        }
        impl Drop for Hostile {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::SeqCst);
                panic!("retired observer");
            }
        }

        // Manual polling may retry successfully before the driver publishes.
        let source = Direction::default();
        let failure = OnceLock::new();
        let attempt = || Attempt {
            fd: &(),
            source: &source,
            failure: &failure,
        };
        let count = Arc::new(AtomicUsize::new(0));
        let old = Waker::from(Arc::new(Hostile(count.clone())));
        let mut slot = None;
        let pending = attempt().poll(&mut slot, &mut Context::from_waker(&old), |_| {
            Err::<(), _>(io::ErrorKind::WouldBlock.into())
        });
        assert!(pending.is_pending());
        drop(old);
        assert_eq!(count.load(Ordering::SeqCst), 0);

        let mut cx = Context::from_waker(Waker::noop());
        let mut calls = 0;
        let ready = attempt().poll(&mut slot, &mut cx, |_| {
            calls += 1;
            Ok(17)
        });
        assert!(matches!(ready, Poll::Ready(Ok(17))));
        assert_eq!(calls, 1);
        assert!(slot.is_none());
        source.notify_guarded();
        assert_eq!(count.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn deferred_observer_withdraws_while_a_detached_callback_runs() {
        struct Pause {
            entered: mpsc::Sender<()>,
            resume: std::sync::Mutex<mpsc::Receiver<()>>,
            returned: AtomicBool,
        }
        impl Wake for Pause {
            fn wake(self: Arc<Self>) {
                self.entered.send(()).unwrap();
                self.resume.lock().unwrap().recv_timeout(LIMIT).unwrap();
                self.returned.store(true, Ordering::SeqCst);
            }
        }

        let source = Direction::default();
        let (entered, wait) = mpsc::channel();
        let (resume, gate) = mpsc::channel();
        let pause = Arc::new(Pause {
            entered,
            resume: std::sync::Mutex::new(gate),
            returned: AtomicBool::new(false),
        });
        let arm = |waker: Waker| {
            let mut slot = source.polls.subscribe();
            let mut cx = Context::from_waker(&waker);
            assert!(Pin::new(&mut slot).poll(&mut cx).is_pending());
            slot
        };
        let _first = arm(Waker::from(pause.clone()));
        let captured = Arc::new(Count::default());
        let peer = arm(Waker::from(captured.clone()));
        std::thread::scope(|scope| {
            let task = scope.spawn(|| source.notify_guarded());
            wait.recv_timeout(LIMIT).unwrap();
            let replacement = Arc::new(Count::default());
            let mut fresh = arm(Waker::from(replacement.clone()));
            drop(peer);
            source.notify_guarded();
            assert_eq!(replacement.get(), 1);
            assert_eq!(captured.get(), 0);
            let mut cx = Context::from_waker(Waker::noop());
            assert!(Pin::new(&mut fresh).poll(&mut cx).is_ready());
            resume.send(()).unwrap();
            task.join().unwrap();
            assert!(pause.returned.load(Ordering::SeqCst));
            source.notify_guarded();
            assert_eq!(captured.get(), 1);
            assert_eq!(replacement.get(), 1);
        });
    }

    #[test]
    fn deferred_observer_reenters_before_detached_peer_delivery() {
        fn poll(listener: &mut Listener, waker: &Waker) -> Poll<()> {
            Pin::new(listener).poll(&mut Context::from_waker(waker))
        }

        struct Nested {
            source: Arc<Direction>,
            peer: std::sync::Mutex<Listener>,
            updated: Arc<Count>,
            completed: AtomicBool,
        }

        impl Wake for Nested {
            fn wake(self: Arc<Self>) {
                let inner = Arc::new(Count::default());
                let mut fresh = self.source.polls.subscribe();
                let waker = Waker::from(inner.clone());
                assert!(poll(&mut fresh, &waker).is_pending());
                assert!(poll(&mut self.peer.lock().unwrap(), &waker).is_ready());
                assert_eq!(self.updated.get(), 0);
                self.source.notify_guarded();
                assert_eq!(inner.get(), 1);
                assert_eq!(self.updated.get(), 0);
                self.completed.store(true, Ordering::SeqCst);
            }
        }

        let source = Arc::new(Direction::default());
        let mut first = source.polls.subscribe();
        let mut peer = source.polls.subscribe();
        let prior = Arc::new(Count::default());
        let updated = Arc::new(Count::default());
        assert!(poll(&mut peer, &Waker::from(prior.clone())).is_pending());
        assert!(poll(&mut peer, &Waker::from(updated.clone())).is_pending());
        let nested = Arc::new(Nested {
            source: source.clone(),
            peer: std::sync::Mutex::new(peer),
            updated: updated.clone(),
            completed: AtomicBool::new(false),
        });
        assert!(poll(&mut first, &Waker::from(nested.clone())).is_pending());
        source.notify_guarded();
        assert!(nested.completed.load(Ordering::SeqCst));
        assert_eq!(updated.get(), 1);
        source.notify_guarded();
        assert_eq!(prior.get(), 0);
        assert_eq!(updated.get(), 1);
    }

    #[test]
    fn deferred_observer_cannot_park_again_on_a_selected_ticket() {
        let source = Direction::default();
        let failure = OnceLock::new();
        let attempt = || Attempt {
            fd: &(),
            source: &source,
            failure: &failure,
        };
        let mut slot = None;
        let old = Arc::new(Count::default());
        let waker = Waker::from(old.clone());
        let mut cx = Context::from_waker(&waker);
        let blocked = attempt().poll(&mut slot, &mut cx, |_| {
            Err::<(), _>(io::ErrorKind::WouldBlock.into())
        });
        assert!(blocked.is_pending());
        source.notify_guarded();
        assert_eq!(old.get(), 1);

        let next = Arc::new(Count::default());
        let waker = Waker::from(next.clone());
        let mut cx = Context::from_waker(&waker);
        for _ in 0..2 {
            coop::scoped(|| {
                for _ in 0..coop::DEFAULT_BUDGET {
                    assert!(coop::poll_checkpoint(&mut cx).is_ready());
                }
                let outcome: Poll<io::Result<()>> =
                    attempt().poll(&mut slot, &mut cx, |_| panic!("no budget"));
                assert!(outcome.is_pending());
                assert!(slot.is_some());
            });
        }
        assert_eq!(next.get(), 2);
        let mut calls = 0;
        // Without a budget the interruption would end this poll.
        let result: Poll<io::Result<()>> = coop::scoped(|| {
            attempt().poll(&mut slot, &mut cx, |_| {
                calls += 1;
                match calls {
                    1 => Err(io::ErrorKind::Interrupted.into()),
                    2..=4 => Err(io::ErrorKind::WouldBlock.into()),
                    _ => panic!("failed to park on the fresh ticket"),
                }
            })
        });
        assert!(result.is_pending());
        assert_eq!(calls, 4);
        source.notify_guarded();
        assert_eq!(next.get(), 3);
        assert_eq!(old.get(), 1);
        let done = attempt().poll(&mut slot, &mut cx, |_| Ok(()));
        assert!(matches!(done, Poll::Ready(Ok(()))));
        assert!(slot.is_none());
    }

    #[test]
    fn deferred_observer_races_terminal_withdrawal_and_peer_reuse() {
        for peer_first in [false, true] {
            for notify_first in [false, true] {
                let source = Direction::default();
                let failure = OnceLock::new();
                let attempt = || Attempt {
                    fd: &(),
                    source: &source,
                    failure: &failure,
                };
                let mut peer = None;
                let mut slot = None;
                let other = Arc::new(Count::default());
                let old = Arc::new(Count::default());
                let latest = Arc::new(Count::default());
                let arm = |slot: &mut Option<Listener>, count: &Arc<Count>| {
                    let waker = Waker::from(count.clone());
                    let mut cx = Context::from_waker(&waker);
                    let result = attempt().poll(slot, &mut cx, |_| {
                        Err::<(), _>(io::ErrorKind::WouldBlock.into())
                    });
                    assert!(result.is_pending());
                };
                if peer_first {
                    arm(&mut peer, &other);
                }
                arm(&mut slot, &old);
                if !peer_first {
                    arm(&mut peer, &other);
                }
                let waker = Waker::from(latest.clone());
                let mut cx = Context::from_waker(&waker);
                coop::scoped(|| {
                    for _ in 0..coop::DEFAULT_BUDGET {
                        assert!(coop::poll_checkpoint(&mut cx).is_ready());
                    }
                    let result: Poll<io::Result<()>> =
                        attempt().poll(&mut slot, &mut cx, |_| panic!("no budget"));
                    assert!(result.is_pending());
                });
                assert_eq!(latest.get(), 1);
                if notify_first {
                    source.notify_guarded();
                }
                let ready = attempt().poll(&mut slot, &mut cx, |_| Ok(17));
                assert!(matches!(ready, Poll::Ready(Ok(17))));
                assert!(slot.is_none());
                let replacement = Arc::new(Count::default());
                arm(&mut slot, &replacement);
                source.notify_guarded();
                source.notify_guarded();
                assert_eq!(replacement.get(), 1);
                assert_eq!(latest.get(), 1 + usize::from(notify_first));
                assert_eq!(other.get(), 1);
                assert_eq!(old.get(), 0);
            }
        }
    }

    #[test]
    fn deferred_repoll_replaces_the_previous_socket_waker() {
        for remaining in [0, 1] {
            let (a, _peer) = UnixStream::pair().unwrap();
            let a = Async::new(a).unwrap();
            let mut state = PollState::new();
            let old = Arc::new(Count::default());
            let first = Waker::from(old.clone());
            let mut cx = Context::from_waker(&first);
            assert!(a.poll_read_with(&mut state, &mut cx, blocked).is_pending());

            let current = Arc::new(Count::default());
            let latest = Waker::from(current.clone());
            let mut cx = Context::from_waker(&latest);
            let mut calls = 0;
            coop::scoped(|| {
                for _ in remaining..coop::DEFAULT_BUDGET {
                    assert!(coop::poll_checkpoint(&mut cx).is_ready());
                }
                let result = a.poll_read_with(&mut state, &mut cx, |_| {
                    calls += 1;
                    Err::<(), _>(io::Error::from(io::ErrorKind::Interrupted))
                });
                assert!(result.is_pending());
            });
            assert_eq!(calls, remaining);
            assert_eq!(current.get(), 1);
            a.interest().readers.notify_guarded();
            assert_eq!(old.get(), 0);
            assert_eq!(current.get(), 2);
        }
    }

    #[test]
    fn state_survives_polls_and_replaces_the_waker() {
        let (a, mut b) = UnixStream::pair().unwrap();
        let a = Async::new(a).unwrap();
        let mut state = PollState::new();
        let old = Arc::new(Count::default());
        let waker = Waker::from(old.clone());
        for _ in 0..3 {
            let mut cx = Context::from_waker(&waker);
            assert!(a.poll_read_with(&mut state, &mut cx, byte).is_pending());
        }
        assert_eq!(Arc::strong_count(&old), 3);
        let (sent, woken) = mpsc::channel();
        let current = Waker::from(Arc::new(Signal(sent)));
        let mut cx = Context::from_waker(&current);
        assert!(a.poll_read_with(&mut state, &mut cx, byte).is_pending());
        assert_eq!(Arc::strong_count(&old), 2);
        b.write_all(b"xy").unwrap();
        woken.recv_timeout(LIMIT).unwrap();
        for expected in *b"xy" {
            assert!(matches!(
                a.poll_read_with(&mut state, &mut cx, byte),
                Poll::Ready(Ok(value)) if value == expected
            ));
            // A completed call leaves no registration behind.
            assert!(state.read.is_none());
        }
        assert!(a.poll_read_with(&mut state, &mut cx, byte).is_pending());
        drop(b);
        woken.recv_timeout(LIMIT).unwrap();
        assert!(matches!(
            a.poll_read_with(&mut state, &mut cx, byte),
            Poll::Ready(Err(e)) if e.kind() == io::ErrorKind::UnexpectedEof
        ));
        assert_eq!(old.get(), 0);
    }

    #[test]
    fn idle_stream_repolls_refresh_without_receiving() {
        let (a, _peer) = UnixStream::pair().unwrap();
        let a = Async::new(a).unwrap();
        let mut state = PollState::new();
        let old = Arc::new(Count::default());
        let latest = Arc::new(Count::default());
        let calls = std::cell::Cell::new(0);
        let read = |fd: &UnixStream| {
            calls.set(calls.get() + 1);
            byte(fd)
        };
        let first = Waker::from(old.clone());
        let mut cx = Context::from_waker(&first);
        assert!(a.poll_stream_read(&mut state, &mut cx, read).is_pending());
        assert_eq!(calls.get(), 2);
        let current = Waker::from(latest.clone());
        let mut cx = Context::from_waker(&current);
        for _ in 0..3 {
            assert!(a.poll_stream_read(&mut state, &mut cx, read).is_pending());
            assert_eq!(calls.get(), 2);
        }
        coop::scoped(|| {
            for _ in 0..coop::DEFAULT_BUDGET {
                assert!(coop::poll_checkpoint(&mut cx).is_ready());
            }
            assert!(a.poll_stream_read(&mut state, &mut cx, read).is_pending());
        });
        assert_eq!(latest.get(), 1);
        a.interest().readers.notify_guarded();
        assert_eq!(old.get(), 0);
        assert_eq!(latest.get(), 2);
        assert!(a.poll_stream_read(&mut state, &mut cx, read).is_pending());
        assert_eq!(calls.get(), 4);
        a.interest().fail(Errno::IO);
        let result = a.poll_stream_read(&mut state, &mut cx, read);
        assert!(
            matches!(result, Poll::Ready(Err(e)) if e.raw_os_error() == Some(Errno::IO.raw_os_error()))
        );
        assert!(state.read.is_none());
        assert_eq!(calls.get(), 4);
    }

    #[test]
    fn generic_read_always_attempts_and_invalidates_stream_reuse() {
        let (a, _peer) = UnixStream::pair().unwrap();
        let a = Async::new(a).unwrap();
        let mut state = PollState::new();
        let mut cx = Context::from_waker(Waker::noop());
        assert!(a.poll_stream_read(&mut state, &mut cx, byte).is_pending());
        let mut called = false;
        assert!(a
            .poll_read_with(&mut state, &mut cx, |fd| {
                called = true;
                blocked(fd)
            })
            .is_pending());
        assert!(called);
        assert!(a
            .poll_stream_read(&mut state, &mut cx, |_| Ok(1))
            .is_ready());
    }

    #[test]
    fn interrupted_stream_recheck_is_not_an_idle_wait() {
        let (a, _peer) = UnixStream::pair().unwrap();
        let a = Async::new(a).unwrap();
        let mut state = PollState::new();
        let mut cx = Context::from_waker(Waker::noop());
        coop::scoped(|| {
            for _ in 1..coop::DEFAULT_BUDGET {
                assert!(coop::poll_checkpoint(&mut cx).is_ready());
            }
            let mut calls = 0;
            let result = a.poll_stream_read(&mut state, &mut cx, |fd| {
                calls += 1;
                if calls == 1 {
                    blocked(fd)
                } else {
                    Err(io::ErrorKind::Interrupted.into())
                }
            });
            assert!(result.is_pending());
            assert_eq!(calls, 2);
        });
        assert!(a
            .poll_stream_read(&mut state, &mut cx, |_| Ok(1))
            .is_ready());
    }

    #[test]
    fn async_idle_repolls_already_wait_without_receiving() {
        let (a, _peer) = UnixStream::pair().unwrap();
        let a = Async::new(a).unwrap();
        let calls = std::cell::Cell::new(0);
        let mut read = std::pin::pin!(a.read_with(|fd| {
            calls.set(calls.get() + 1);
            byte(fd)
        }));
        let mut cx = Context::from_waker(Waker::noop());
        for _ in 0..4 {
            assert!(read.as_mut().poll(&mut cx).is_pending());
            assert_eq!(
                calls.get(),
                if cfg!(feature = "retained-readiness") {
                    1
                } else {
                    2
                }
            );
        }
    }

    // An idle check of ritsu-http tells the two apart by the wake.
    #[test]
    fn unconstrained_reads_wake_in_their_poll_only_if_interrupted() {
        for polled in [false, true] {
            // Only the async read retains a miss.
            let idle = if cfg!(feature = "retained-readiness") && !polled {
                1
            } else {
                2
            };
            for (interruptions, ready) in [(0, false), (0, true), (1, true), (2, true), (1, false)]
            {
                let (a, mut peer) = UnixStream::pair().unwrap();
                let a = Async::new(a).unwrap();
                if ready {
                    peer.write_all(b"x").unwrap();
                }
                let calls = std::cell::Cell::new(0);
                let read = |fd: &UnixStream| {
                    calls.set(calls.get() + 1);
                    if calls.get() <= interruptions {
                        return Err(io::ErrorKind::Interrupted.into());
                    }
                    byte(fd)
                };
                let mut state = PollState::new();
                let mut read = std::pin::pin!(coop::unconstrained(async {
                    if polled {
                        poll_fn(|cx| a.poll_stream_read(&mut state, cx, read)).await
                    } else {
                        a.read_with(read).await
                    }
                }));
                let count = Arc::new(Count::default());
                let waker = Waker::from(count.clone());
                let mut cx = Context::from_waker(&waker);
                for done in 1..=interruptions {
                    assert!(read.as_mut().poll(&mut cx).is_pending());
                    assert_eq!((calls.get(), count.get()), (done, done));
                }
                assert_eq!(read.as_mut().poll(&mut cx).is_ready(), ready);
                let last = if ready { 1 } else { idle };
                assert_eq!(calls.get(), interruptions + last);
                assert_eq!(count.get(), interruptions);
            }
        }
    }

    #[cfg(feature = "retained-readiness")]
    #[test]
    fn the_report_is_visible_to_a_woken_future() {
        struct Observe(Arc<Direction>, AtomicUsize);
        impl Wake for Observe {
            fn wake(self: Arc<Self>) {
                self.1.store(self.0.generation(false), Ordering::Relaxed);
            }
        }
        let direction = Arc::new(Direction::default());
        let observer = Arc::new(Observe(direction.clone(), AtomicUsize::new(0)));
        let waker = Waker::from(observer.clone());
        let mut wait = std::pin::pin!(direction.futures.listen());
        assert!(wait
            .as_mut()
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        direction.notify_guarded();
        assert_eq!(observer.1.load(Ordering::Relaxed), 1);
    }

    #[cfg(feature = "retained-readiness")]
    #[test]
    fn peer_wait_and_cancellation_cannot_hide_a_report() {
        let (a, _peer) = UnixStream::pair().unwrap();
        let a = Async::new(a).unwrap();
        let source = &a.interest().readers;
        let mut calls = 0;
        let mut read = std::pin::pin!(a.read_with(|fd| {
            calls += 1;
            if calls == 1 {
                let miss = blocked(fd);
                source.notify_guarded();
                let mut peer = std::pin::pin!(a.read_with(blocked));
                assert!(peer
                    .as_mut()
                    .poll(&mut Context::from_waker(Waker::noop()))
                    .is_pending());
                return miss;
            }
            Ok(())
        }));
        assert!(matches!(
            read.as_mut().poll(&mut Context::from_waker(Waker::noop())),
            Poll::Ready(Ok(()))
        ));
    }

    #[cfg(feature = "retained-readiness")]
    #[test]
    fn exhausted_reports_force_a_real_recheck() {
        let (a, _peer) = UnixStream::pair().unwrap();
        let a = Async::new(a).unwrap();
        let source = &a.interest().readers;
        source.reports.store(usize::MAX - 1, Ordering::Release);
        source.notify_guarded();
        source.notify_guarded();
        let calls = std::cell::Cell::new(0);
        let mut read = std::pin::pin!(a.read_with(|fd| {
            calls.set(calls.get() + 1);
            blocked(fd)
        }));
        assert!(read
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending());
        assert_eq!(calls.get(), 2);
    }

    #[test]
    fn data_before_or_after_subscription_is_never_lost() {
        let (a, mut b) = UnixStream::pair().unwrap();
        let a = Async::new(a).unwrap();
        let mut cx = Context::from_waker(Waker::noop());
        let mut state = PollState::new();
        // Data arrives between the first attempt and the subscription.
        let mut attempts = 0;
        let result = a.poll_read_with(&mut state, &mut cx, |fd| {
            attempts += 1;
            if attempts == 1 {
                b.write_all(b"e")?;
                return Err(io::ErrorKind::WouldBlock.into());
            }
            byte(fd)
        });
        assert!(matches!(result, Poll::Ready(Ok(b'e'))));
        assert_eq!(attempts, 2);
        // An edge between two polls is remembered by the stored listener. The
        // next poll must retry instead of trusting a wait on a consumed edge.
        assert!(a.poll_read_with(&mut state, &mut cx, blocked).is_pending());
        a.interest().readers.notify_guarded();
        attempts = 0;
        let result = a.poll_read_with(&mut state, &mut cx, |fd| {
            attempts += 1;
            blocked(fd)
        });
        assert!(result.is_pending());
        assert_eq!(attempts, 3);
    }

    #[test]
    fn directions_and_tasks_have_independent_wakeups() {
        let (a, mut b) = UnixStream::pair().unwrap();
        let a = Async::new(a).unwrap();
        let counts: [Arc<Count>; 4] = std::array::from_fn(|_| Arc::default());
        let wakers = counts.each_ref().map(|count| Waker::from(count.clone()));
        let mut contexts = wakers.each_ref().map(Context::from_waker);
        let [first, second, writer, cancelled] = &mut contexts;
        // Two readers and one writer. The writer shares a state with a reader.
        let mut shared = PollState::new();
        let mut other = PollState::new();
        let mut dropped = PollState::new();
        assert!(a.poll_read_with(&mut shared, first, blocked).is_pending());
        assert!(a.poll_read_with(&mut other, second, blocked).is_pending());
        assert!(a
            .poll_read_with(&mut dropped, cancelled, blocked)
            .is_pending());
        assert!(a.poll_write_with(&mut shared, writer, blocked).is_pending());
        drop(dropped);
        assert_eq!(Arc::strong_count(&counts[3]), 2);
        b.write_all(b"z").unwrap();
        let deadline = std::time::Instant::now() + LIMIT;
        while counts[0].get() == 0 || counts[1].get() == 0 {
            assert!(std::time::Instant::now() < deadline, "lost a reader");
            std::thread::yield_now();
        }
        assert_eq!(counts[3].get(), 0);
        // The initial write edge may already have settled this listener.
        a.interest().writers.notify_guarded();
        assert!(counts[2].get() > 0);
        assert!(a.poll_read_with(&mut shared, first, byte).is_ready());
    }

    #[test]
    fn concurrent_reader_and_writer_make_progress() {
        const TOTAL: usize = 1 << 20;
        let (a, b) = UnixStream::pair().unwrap();
        let a = Arc::new(Async::new(a).unwrap());
        // The peer echoes and can block in either direction.
        let echo = std::thread::spawn(move || {
            let mut bytes = [0; 4096];
            loop {
                let n = (&b).read(&mut bytes).unwrap();
                if n == 0 {
                    return;
                }
                (&b).write_all(&bytes[..n]).unwrap();
            }
        });
        let ex = LocalExecutor::new();
        let sender = a.clone();
        let writer = ex.spawn_local(async move {
            let mut state = PollState::new();
            let mut left = TOTAL;
            while left > 0 {
                let bytes = [7; 4096];
                let size = left.min(bytes.len());
                left -= poll_fn(|cx| {
                    sender.poll_write_with(&mut state, cx, |mut s| s.write(&bytes[..size]))
                })
                .await
                .unwrap();
            }
        });
        ex.run_until(timeout(LIMIT, async {
            let mut state = PollState::new();
            let mut left = TOTAL;
            while left > 0 {
                let mut bytes = [0; 1000];
                let n = poll_fn(|cx| a.poll_read_with(&mut state, cx, |mut s| s.read(&mut bytes)))
                    .await
                    .unwrap();
                assert!(n > 0 && bytes[..n].iter().all(|&b| b == 7));
                left -= n;
            }
            writer.await.unwrap();
        }))
        .expect("a wakeup was lost");
        drop(a);
        echo.join().unwrap();
    }

    include!("descriptor_tests.rs");
}
