use super::*;
use crate::moving_core::{readiness::Signs, LocalExecutor};
use std::{
    future::Future,
    io::Read,
    os::unix::net::UnixStream,
    pin::Pin,
    sync::atomic::{AtomicBool, Ordering::Relaxed},
    task::Wake,
};

#[derive(Default)]
struct Target(AtomicBool);

impl Wake for Target {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Relaxed);
    }
}

fn pending(op: &mut (impl Future + Unpin), target: &Arc<Target>) {
    let waker = Waker::from(target.clone());
    assert!(Pin::new(op)
        .poll(&mut Context::from_waker(&waker))
        .is_pending());
    assert!(!target.0.load(Relaxed));
}

fn blocked(mut source: &UnixStream) -> io::Result<usize> {
    let result = source.read(&mut [0]);
    assert_eq!(
        result.as_ref().unwrap_err().kind(),
        io::ErrorKind::WouldBlock
    );
    result
}

fn report(at: &Readiness) {
    at.edge(Side::Read, Signs::default()).wake(Waker::wake);
}

fn compete(io: &Io<UnixStream>) {
    let at = &io.place().unwrap().readiness;
    assert!(at.may_try(Side::Read).is_some());
    let mut observed = false;
    let mut other = io.read_with(|source| {
        let result = blocked(source);
        observed = true;
        result
    });
    pending(&mut other, &Arc::default());
    drop(other);
    assert!(observed);
    assert!(at.may_try(Side::Read).is_none());
}

// A detached batch owns its wakers, not the source. The opposite row stays put.
fn remove_after_edge(side: Side) {
    let (fd, _peer) = UnixStream::pair().unwrap();
    fd.set_nonblocking(true).unwrap();
    LocalExecutor::new().run_until(async {
        let io = Io::new(fd);
        let mut state = PollState::new();
        let target = Arc::<Target>::default();
        let waker = Waker::from(target.clone());
        let mut cx = Context::from_waker(&waker);
        assert!(io.poll_read_with(&mut state, &mut cx, blocked).is_pending());
        let old = Arc::downgrade(&io.place().unwrap().readiness);
        let batch = io.place().unwrap().readiness.edge(side, Signs::default());
        let next = Io::new(io.into_inner().unwrap());
        let other = Arc::<Target>::default();
        let mut reader = next.read_with(blocked);
        pending(&mut reader, &other);
        assert!(old.upgrade().is_some());
        assert_eq!(target.0.load(Relaxed), matches!(side, Side::Write));
        batch.wake(Waker::wake);
        assert!(!other.0.load(Relaxed));
        assert!(
            target.0.load(Relaxed),
            "removal left the read waiter asleep"
        );
        drop(state);
        assert!(old.upgrade().is_none());
        report(&next.place().unwrap().readiness);
        assert!(other.0.load(Relaxed));
    });
}

#[test]
fn removal_after_read_detachment() {
    remove_after_edge(Side::Read);
}

#[test]
fn removal_with_live_registration() {
    remove_after_edge(Side::Write);
}

#[test]
fn cold_attempt() {
    let (fd, _peer) = UnixStream::pair().unwrap();
    fd.set_nonblocking(true).unwrap();
    let io = Io::new(fd);
    let current = Arc::<Target>::default();
    let mut calls = 0;
    LocalExecutor::new().run_until(async {
        let mut op = io.read_with(|source| {
            calls += 1;
            let result = blocked(source);
            if calls == 1 {
                // Concurrent first use publishes the place before this call returns.
                report(&io.place().unwrap().readiness);
                compete(&io);
            }
            result
        });
        pending(&mut op, &current);
        report(&io.place().unwrap().readiness);
        assert!(current.0.load(Relaxed));
        drop(op);
        assert_eq!(calls, 1);
    });
}

#[test]
fn a_marked_cached_miss_attempts_this_poll() {
    let (fd, _peer) = UnixStream::pair().unwrap();
    fd.set_nonblocking(true).unwrap();
    LocalExecutor::new().run_until(async {
        let mut io = Io::new(fd);
        let at = &io.place().unwrap().readiness;
        report(at);
        compete(&io);
        let calls = std::cell::Cell::new(0);
        let mut cx = Context::from_waker(Waker::noop());
        let mut poll = || {
            io.poll_io(&mut cx, Side::Read, None, |fd| {
                calls.set(calls.get() + 1);
                if calls.get() == 1 {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                blocked(fd)
            })
        };
        assert!(poll().is_pending());
        assert_eq!(calls.get(), 0, "the ordinary poll uses the cached miss");
        assert!(crate::moving_core::base::look(&mut poll).is_pending());
        assert_eq!(
            calls.get(),
            2,
            "interruption must not certify an empty read"
        );
        assert!(poll().is_pending());
        assert_eq!(calls.get(), 2, "the mark must not outlive its poll");
    });
}

// Stop just after the syscall, before its WouldBlock reaches the poll loop.
fn replay(registered: bool, drain: bool, migrate: bool) {
    let (fd, _peer) = UnixStream::pair().unwrap();
    fd.set_nonblocking(true).unwrap();
    let io = Io::new(fd);
    let owner = LocalExecutor::new();
    let old = Arc::<Target>::default();
    let current = Arc::<Target>::default();
    let mut state = PollState::new();
    owner.run_until(async {
        io.place().unwrap();
        if registered {
            let waker = Waker::from(old.clone());
            assert!(io
                .poll_read_with(&mut state, &mut Context::from_waker(&waker), blocked)
                .is_pending());
        }
    });
    let at = &io.place().unwrap().readiness;
    let mut calls = 0;
    let mut poll = || {
        let waker = Waker::from(current.clone());
        let mut cx = Context::from_waker(&waker);
        assert!(io
            .poll_read_with(&mut state, &mut cx, |source| {
                calls += 1;
                let result = blocked(source);
                if calls == 1 {
                    report(at);
                    if drain {
                        compete(&io);
                    }
                }
                result
            })
            .is_pending());
    };
    if migrate {
        poll();
    } else {
        owner.run_until(async { poll() });
    }
    assert_eq!(io.promoted.load(Relaxed), migrate);
    assert_eq!(old.0.load(Relaxed), registered);
    assert!(!current.0.load(Relaxed));
    assert_eq!(calls, if registered && drain { 1 } else { 2 });
    assert!(at.may_try(Side::Read).is_none());
    report(at);
    assert!(current.0.load(Relaxed));
}

#[test]
fn report_controls() {
    replay(false, true, false);
    replay(true, false, false);
}

#[test]
fn report_after_refresh() {
    replay(true, true, false);
}

#[test]
fn report_across_promotion() {
    promotion_test(|| replay(true, true, true));
}

fn promotion_test(run: impl FnOnce()) {
    // These tests deliver edges manually; Miri must not inherit the permanent driver thread.
    #[cfg(miri)]
    crate::moving_core::executor::with_manual_fallback(run);
    #[cfg(not(miri))]
    run();
}

#[test]
fn report_between_observation_and_clear_forces_another_read() {
    let (fd, _peer) = UnixStream::pair().unwrap();
    fd.set_nonblocking(true).unwrap();
    let io = Io::new(fd);
    LocalExecutor::new().run_until(async {
        let at = &io.place().unwrap().readiness;
        report(at);
        let mut calls = 0;
        let mut op = io.read_with(|source| {
            calls += 1;
            let result = blocked(source);
            if calls == 1 {
                report(at);
            }
            result
        });
        let target = Arc::<Target>::default();
        pending(&mut op, &target);
        assert!(at.may_try(Side::Read).is_none());
        report(at);
        assert!(target.0.load(Relaxed));
        drop(op);
        assert_eq!(calls, 2);
    });
}

#[test]
fn promotion_keeps_current_waiters_only() {
    promotion_test(check_waiters_after_promotion);
}

fn check_waiters_after_promotion() {
    let (fd, _peer) = UnixStream::pair().unwrap();
    fd.set_nonblocking(true).unwrap();
    let io = Io::new(fd);
    let owner = LocalExecutor::new();
    let [old, current, cancelled, other] = std::array::from_fn(|_| Arc::<Target>::default());
    let mut first = io.read_with(blocked);
    let mut second = io.read_with(blocked);
    let mut third = io.read_with(blocked);
    owner.run_until(async {
        pending(&mut first, &old);
        pending(&mut second, &cancelled);
        pending(&mut third, &other);
    });
    let at = &io.place().unwrap().readiness;
    assert!(!io.promoted.load(Relaxed));
    pending(&mut first, &current);
    assert!(io.promoted.load(Relaxed));
    drop(second);
    report(at);
    assert!(current.0.load(Relaxed) && other.0.load(Relaxed));
    assert!(!old.0.load(Relaxed) && !cancelled.0.load(Relaxed));
}
