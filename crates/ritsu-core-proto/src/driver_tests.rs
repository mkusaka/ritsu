use super::*;
use crate::readiness::Side::Read;
use std::{sync::mpsc, task::Wake, time::Duration};

struct Signal(mpsc::Sender<u8>, u8);
impl Wake for Signal {
    fn wake(self: Arc<Self>) {
        self.0.send(self.1).unwrap();
        assert_ne!(self.1, 0, "panic in timer callback");
    }
}

fn signal(tx: &mpsc::Sender<u8>, id: u8) -> Waker {
    Arc::new(Signal(tx.clone(), id)).into()
}

// Without a movable alarm the waiter needs a token, even before entering the kernel.
#[cfg(not(target_os = "linux"))]
#[test]
fn registration_during_scan() {
    let (duty, mut workers) = Duty::new(2, false);
    let driver = Driver::new(2, duty).unwrap();
    let now = Instant::now();
    let old = driver.alarm(None, now + Duration::from_secs(1), Waker::noop().clone());
    driver.duty.park_for_test(&mut workers[1]);
    assert_eq!(driver.timers.scan_part(0..1), None);
    let due = now + Duration::from_secs(2);
    driver.alarm(Some(0), due, Waker::noop().clone());
    driver.cancel(old);
    assert_eq!(driver.timers.scan_part(1..3), None);
    assert_eq!(driver.timers.first(), Some(due));
    assert!(!driver.duty.is_parked(1));
}

#[cfg(not(target_os = "linux"))]
#[test]
fn a_saturated_first_deadline_still_interrupts_the_waiter() {
    let (duty, mut workers) = Duty::new(2, false);
    let driver = Driver::new(2, duty).unwrap();
    let Some(due) = Instant::now().checked_add(Duration::from_nanos(u64::MAX)) else {
        return;
    };
    let _source = driver.add(Arc::default(), |_, _| Ok(())).unwrap();
    driver.duty.park_for_test(&mut workers[1]);
    driver.alarm(Some(0), due, Waker::noop().clone());
    assert!(driver.timers.first().is_some_and(|at| at < due));
    assert!(!driver.duty.is_parked(1));
}

#[test]
fn equal_targets_still_receive_one_call_per_timer() {
    let driver = Driver::new(1, Duty::new(1, true).0).unwrap();
    let (tx, rx) = mpsc::channel();
    let shared = signal(&tx, 1);
    let now = Instant::now();
    for waker in [shared.clone(), signal(&tx, 2), shared] {
        driver.alarm(Some(0), now, waker);
    }
    let mut scratch = Scratch::new(1);
    driver.deliver(&mut scratch);
    driver.deliver(&mut scratch);
    assert_eq!(rx.try_iter().collect::<Vec<_>>(), [1, 2, 1]);
}

#[test]
fn hostile_wakers_stop_neither_the_owner_nor_other_timers() {
    let driver = Driver::new(1, Duty::new(1, true).0).unwrap();
    let (tx, rx) = mpsc::channel();
    let now = Instant::now();
    for id in [0, 1] {
        driver.alarm(Some(0), now, signal(&tx, id));
    }
    driver.deliver(&mut Scratch::new(1));
    assert_eq!(rx.try_iter().collect::<Vec<_>>(), [0, 1]);
    struct Drops;
    impl Wake for Drops {
        fn wake(self: Arc<Self>) {
            drop(self);
        }
    }
    impl Drop for Drops {
        fn drop(&mut self) {
            panic!("timer observer dropped");
        }
    }
    let alarm = driver.alarm(Some(0), now, Arc::new(Drops).into());
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        driver.renew(alarm, &signal(&tx, 3))
    }))
    .is_err());
    driver.deliver(&mut Scratch::new(1));
    assert_eq!(rx.try_recv(), Ok(3));
    let cancelled = driver.alarm(Some(0), now, Arc::new(Drops).into());
    driver.cancel(cancelled);
    for id in [0, 2] {
        driver.alarm(Some(0), now + Duration::from_secs(3600), signal(&tx, id));
    }
    driver.close().run();
    assert_eq!(rx.try_iter().collect::<Vec<_>>(), [0, 2]);
}

#[test]
fn the_farthest_deadline_neither_fires_nor_delays_others() {
    let driver = Driver::new(1, Duty::new(1, true).0).unwrap();
    let now = Instant::now();
    let mut far = Duration::ZERO;
    for bit in (0..64).rev() {
        let next = far + Duration::from_secs(1 << bit);
        if now.checked_add(next).is_some() {
            far = next;
        }
    }
    let (tx, rx) = mpsc::channel();
    let last = driver.alarm(Some(0), now + far, signal(&tx, 1));
    let never = driver.alarm(
        Some(0),
        crate::time::later(now, Duration::MAX),
        signal(&tx, 2),
    );
    driver.alarm(Some(0), now, signal(&tx, 3));
    driver.deliver(&mut Scratch::new(1));
    assert_eq!(rx.try_iter().collect::<Vec<_>>(), [3]);
    assert_eq!(driver.count_timers(), 2);
    driver.cancel(last);
    driver.cancel(never);
}

fn readable(key: u64) -> Event {
    Event {
        key,
        readable: true,
        writable: false,
        closed: false,
        urgent: false,
    }
}

#[cfg(feature = "runtime-debug")]
#[test]
fn a_second_collect_preserves_only_the_readiness_prefix() {
    let driver = Driver::new(1, Duty::new(1, false).0).unwrap();
    let source = Arc::new(Readiness::default());
    let key = driver.add(source.clone(), |_, _| Ok(())).unwrap();
    let (tx, rx) = mpsc::channel();
    assert!(source.wait(Read, &mut None, signal(&tx, 1)));
    let mut batch = Scratch::new(1);
    batch.events.push(readable(key));
    driver.alarm(Some(0), Instant::now(), signal(&tx, 2));
    // As at the end of a queue wait with a due timer.
    driver.collect(&mut batch, true);
    batch.returned_events = true;
    driver.collect(&mut batch, false);
    assert_eq!(
        batch.readiness_wakes.as_slice(),
        std::slice::from_ref(&(0..1))
    );
    batch.deliver_wakers();
    assert!(batch.readiness_wakes.is_empty());
    assert_eq!(rx.try_iter().collect::<Vec<_>>(), [1, 2]);
    driver.remove(key);
}

#[cfg(feature = "runtime-debug")]
#[test]
fn a_later_readiness_batch_does_not_relabel_earlier_timers() {
    let driver = Driver::new(1, Duty::new(1, false).0).unwrap();
    let source = Arc::new(Readiness::default());
    let key = driver.add(source.clone(), |_, _| Ok(())).unwrap();
    let (tx, rx) = mpsc::channel();
    assert!(source.wait(Read, &mut None, signal(&tx, 2)));
    let mut batch = Scratch::new(1);
    driver.alarm(Some(0), Instant::now(), signal(&tx, 1));
    driver.collect(&mut batch, true);
    batch.events.push(readable(key));
    driver.alarm(Some(0), Instant::now(), signal(&tx, 3));
    driver.collect(&mut batch, true);
    assert_eq!(
        batch.readiness_wakes.as_slice(),
        std::slice::from_ref(&(1..2)),
        "the preceding timer is not readiness"
    );
    driver.deliver(&mut batch);
    assert!(batch.readiness_wakes.is_empty());
    assert_eq!(rx.try_iter().collect::<Vec<_>>(), [1, 2, 3]);
    driver.remove(key);
}

#[cfg(all(unix, not(miri), feature = "replacement-candidate"))]
#[test]
fn regular_rescue_marks_socket_callbacks_before_delivery() {
    use crate::runtime::{nearest, Builder};
    use std::{io::Write, os::unix::net::UnixStream, thread};

    struct Observe(Arc<Driver>, mpsc::Sender<(bool, bool)>);
    impl Wake for Observe {
        fn wake(self: Arc<Self>) {
            let on_lookout = thread::current()
                .name()
                .is_some_and(|name| name.ends_with("-lookout"));
            self.1
                .send((on_lookout, self.0.lookout_calling.load(SeqCst)))
                .unwrap();
        }
    }
    let (fd, mut peer) = UnixStream::pair().unwrap();
    fd.set_nonblocking(true).unwrap();
    let limit = Duration::from_secs(5);
    let (armed, ready) = mpsc::channel();
    let (release, hold) = mpsc::channel::<()>();
    let (send, seen) = mpsc::channel();
    let runtime = Builder::new(1)
        .replacement_candidate(false)
        .build()
        .unwrap();
    let worker = runtime.spawn(async move {
        let (driver, _) = nearest().unwrap();
        let source = Arc::new(Readiness::default());
        let key = driver
            .add(source.clone(), |queue, key| queue.add(&fd, key))
            .unwrap();
        assert!(source.wait(
            Read,
            &mut None,
            Arc::new(Observe(driver.clone(), send)).into()
        ));
        armed.send(()).unwrap();
        let _ = hold.recv_timeout(limit);
        driver.remove_with(key, |queue| queue.delete(&fd));
    });
    ready.recv_timeout(limit).unwrap();
    peer.write_all(b"x").unwrap();
    let observation = seen.recv_timeout(limit);
    drop(release);
    runtime.block_on(worker).unwrap();
    assert_eq!(observation, Ok((true, true)));
}

#[cfg(all(unix, not(miri)))]
fn descriptor_handoff(wrong_queue: bool) {
    use crate::{
        runtime::{block_on, nearest, Builder},
        source::{Io, PollState},
    };
    use std::{
        io::{Read, Write},
        os::unix::net::UnixStream,
        task::Context,
        thread,
    };

    let first = Builder::new(1).watch(None).build().unwrap();
    let second = Builder::new(1).watch(None).build().unwrap();
    let (fd, mut peer) = UnixStream::pair().unwrap();
    fd.set_nonblocking(true).unwrap();
    let limit = Duration::from_secs(5);
    let (tx, rx) = mpsc::channel();
    let a = signal(&tx, 1);
    let (socket, mut state, old, first_worker) = block_on(first.spawn(async move {
        let socket = Io::new(fd);
        let mut state = PollState::new();
        assert!(socket
            .poll_read_with(&mut state, &mut Context::from_waker(&a), |mut fd| fd
                .read(&mut [0]))
            .is_pending());
        (socket, state, nearest().unwrap().0, thread::current().id())
    }))
    .unwrap();
    let first_key = |driver: &Driver| key::encode(driver.sources().live.get(0).unwrap().0, 0);
    let old_key = first_key(&old);
    let mut batch = Scratch::new(1);
    batch.events.push(readable(old_key));
    first.shutdown(limit).unwrap();
    assert_eq!(rx.recv_timeout(limit), Ok(1));

    let b = signal(&tx, 2);
    let (socket, state, next, next_worker) = block_on(second.spawn(async move {
        assert!(socket
            .poll_read_with(&mut state, &mut Context::from_waker(&b), |mut fd| fd
                .read(&mut [0]))
            .is_pending());
        (socket, state, nearest().unwrap().0, thread::current().id())
    }))
    .unwrap();
    assert_ne!(first_worker, next_worker);
    assert_eq!(old_key, first_key(&next), "keys are scoped to a driver");
    let route = if wrong_queue { &next } else { &old };
    route.deliver(&mut batch);
    assert!(
        rx.try_recv().is_err(),
        "old queue woke the successor waiter"
    );
    peer.write_all(b"b").unwrap();
    assert_eq!(rx.recv_timeout(limit), Ok(2));
    drop(state);
    let fd = socket.into_inner().unwrap();
    assert_eq!((old.count_sources(), next.count_sources()), (0, 0));
    let mut byte = [0];
    assert_eq!((&fd).read(&mut byte).unwrap(), 1);
    assert_eq!(&byte, b"b");
    batch.events.push(readable(old_key));
    old.deliver(&mut batch);
    assert!(rx.try_recv().is_err());
    second.shutdown(limit).unwrap();
}

#[cfg(all(unix, not(miri)))]
#[test]
fn system_model_descriptor_handoff() {
    descriptor_handoff(false);
}

#[cfg(all(unix, not(miri)))]
#[test]
#[should_panic(expected = "old queue woke the successor waiter")]
fn system_model_descriptor_handoff_rejects_the_wrong_queue() {
    descriptor_handoff(true);
}

#[cfg(feature = "replacement-candidate")]
#[test]
fn event_wait_detaches_due_timer_and_readiness_before_handoff() {
    let driver = Driver::new(1, Duty::new(1, true).0)
        .unwrap()
        .with_alarm_lookout(Arc::new(crate::runtime::Lookout::new()));
    let source = Arc::new(Readiness::default());
    let key = driver.add(source.clone(), |_, _| Ok(())).unwrap();
    let (tx, rx) = mpsc::channel();
    assert!(source.wait(Read, &mut None, signal(&tx, 1)));
    let due = Instant::now();
    let late = due + Duration::from_secs(60);
    driver.alarm(Some(0), due, signal(&tx, 2));
    let future = driver.alarm(Some(0), late, signal(&tx, 3));
    let mut scratch = Scratch::new(1);
    scratch.events.push(readable(key));

    driver.begin_event_wait();
    driver.end_event_wait(&mut scratch);
    assert!(scratch.returned_events);
    assert_eq!(scratch.wakers.len(), 2);
    assert_eq!(driver.timers.first(), Some(late));
    assert!(rx.try_recv().is_err());
    scratch.deliver_wakers();
    assert_eq!(rx.try_iter().collect::<Vec<_>>(), [1, 2]);

    driver.begin_event_wait();
    driver.end_event_wait(&mut scratch);
    assert!(scratch.wakers.is_empty());
    assert_eq!(driver.timers.first(), Some(late));
    assert_eq!(driver.rescue_alarms(&mut scratch), Some(late));
    driver.cancel(future);
    driver.remove(key);
}

#[cfg(all(feature = "replacement-candidate", feature = "runtime-debug"))]
#[test]
fn trace_preserves_readiness_detached_at_event_wait_return() {
    let driver = Driver::new(1, Duty::new(1, true).0)
        .unwrap()
        .with_alarm_lookout(Arc::new(crate::runtime::Lookout::new()));
    let source = Arc::new(Readiness::default());
    let key = driver.add(source.clone(), |_, _| Ok(())).unwrap();
    let (tx, rx) = mpsc::channel();
    assert!(source.wait(Read, &mut None, signal(&tx, 1)));
    driver.alarm(Some(0), Instant::now(), signal(&tx, 2));
    let mut scratch = Scratch::new(1);
    scratch.events.push(readable(key));
    driver.begin_event_wait();
    driver.end_event_wait(&mut scratch);
    driver.collect(&mut scratch, false);
    assert_eq!(
        scratch.readiness_wakes.as_slice(),
        std::slice::from_ref(&(0..1))
    );
    scratch.deliver_wakers();
    assert!(scratch.readiness_wakes.is_empty());
    assert_eq!(rx.try_iter().collect::<Vec<_>>(), [1, 2]);
    driver.remove(key);
}

#[test]
fn stale_native_batch_cannot_wake_reregistered_readers() {
    let driver = Driver::new(1, Duty::new(1, true).0).unwrap();
    let old = driver.add(Arc::default(), |_, _| Ok(())).unwrap();
    let mut batch = Scratch::new(1);
    batch.events.push(readable(old));
    driver.remove(old);
    let current = Arc::new(Readiness::default());
    let key = driver.add(current.clone(), |_, _| Ok(())).unwrap();
    let (tx, rx) = mpsc::channel();
    let mut first = None;
    assert!(current.wait(Read, &mut first, signal(&tx, 1)));
    assert!(current.wait(Read, &mut first, signal(&tx, 2)));
    assert!(current.wait(Read, &mut None, signal(&tx, 3)));
    driver.deliver(&mut batch);
    assert!(rx.try_recv().is_err());
    batch.events.push(readable(key));
    driver.deliver(&mut batch);
    assert_eq!(rx.try_iter().collect::<Vec<_>>(), [2, 3]);
    driver.remove(key);
}

#[test]
fn delayed_dispatch_cannot_wake_a_reused_descriptor() {
    let driver = Driver::new(1, Duty::new(1, true).0).unwrap();
    let held = Arc::new(Readiness::default());
    let old = driver.add(held.clone(), |_, _| Ok(())).unwrap();
    // Dispatch has the event but no route, so the slot decides when it changes hands meanwhile.
    driver.remove(old);
    let current = Arc::new(Readiness::default());
    let key = driver.add(current.clone(), |_, _| Ok(())).unwrap();
    let (tx, rx) = mpsc::channel();
    assert!(current.wait(Read, &mut None, signal(&tx, 1)));
    let mut batch = Scratch::new(1);
    batch.events.push(readable(old));
    driver.deliver(&mut batch);
    assert!(held.may_try(Read).is_none());
    assert!(rx.try_recv().is_err());
    batch.events.push(readable(key));
    driver.deliver(&mut batch);
    assert_eq!(rx.try_recv(), Ok(1));
    driver.remove(key);
}

#[test]
fn an_evicted_wrapper_cannot_remove_the_next_owner() {
    let driver = Driver::new(1, Duty::new(1, true).0).unwrap();
    let add = || {
        driver
            .add_with_limit(Arc::default(), |_, _| Ok(()), 1)
            .unwrap()
    };
    let old = add();
    driver.remove(old);
    let next = add();
    driver.remove_with(old, |_| panic!("forgot the replacement"));
    assert_eq!(driver.count_sources(), 1);
    driver.remove(next);
    assert_eq!(driver.count_sources(), 0);
}
