use super::*;
use crate::{readiness::Signs, LocalExecutor};
use std::{
    future::Future,
    io::Read,
    os::unix::net::UnixStream,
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

fn blocked(mut source: &UnixStream) -> io::Result<usize> {
    source.read(&mut [0])
}

fn compete(io: &Io<UnixStream>) {
    let mut other = io.read_with(blocked);
    assert!(std::pin::Pin::new(&mut other)
        .poll(&mut Context::from_waker(Waker::noop()))
        .is_pending());
    assert!(io.place().unwrap().readiness.may_try(Side::Read).is_none());
}

#[test]
#[should_panic(expected = "no cold retry or current wake")]
fn cold_attempt() {
    let (fd, _peer) = UnixStream::pair().unwrap();
    fd.set_nonblocking(true).unwrap();
    let io = Io::new(fd);
    let current = Arc::<Target>::default();
    let waker = Waker::from(current.clone());
    let mut calls = 0;
    LocalExecutor::new().run_until(async {
        let mut op = io.read_with(|source| {
            calls += 1;
            let result = blocked(source);
            if calls == 1 {
                // Concurrent first use publishes the place before this call returns.
                let at = &io.place().unwrap().readiness;
                at.edge(Side::Read, Signs::default()).wake(Waker::wake);
                compete(&io);
            }
            result
        });
        assert!(std::pin::Pin::new(&mut op)
            .poll(&mut Context::from_waker(&waker))
            .is_pending());
        let covered = current.0.load(Relaxed);
        io.place()
            .unwrap()
            .readiness
            .edge(Side::Read, Signs::default())
            .wake(Waker::wake);
        assert!(current.0.load(Relaxed));
        drop(op);
        assert!(calls > 1 || covered, "no cold retry or current wake");
    });
}

// Stop just after the syscall, before its WouldBlock reaches the poll loop.
// A report need not imply data is still present when another reader runs.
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
                    at.edge(Side::Read, Signs::default()).wake(Waker::wake);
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
    let covered = current.0.load(Relaxed);
    // A subsequent report reaches the current registration, not retroactively.
    at.edge(Side::Read, Signs::default()).wake(Waker::wake);
    assert!(current.0.load(Relaxed));
    assert!(calls > 1 || covered, "no retry or current wake");
}

#[test]
fn report_controls() {
    replay(false, true, false);
    replay(true, false, false);
}

#[test]
#[should_panic(expected = "no retry or current wake")]
fn report_after_refresh() {
    replay(true, true, false);
}

#[test]
#[should_panic(expected = "no retry or current wake")]
fn report_across_promotion() {
    replay(true, true, true);
}
