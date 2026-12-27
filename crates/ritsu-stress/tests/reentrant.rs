//! Wakers that use the object that wakes or drops them. An object that calls
//! foreign code under its own lock deadlocks here. A panicking wake must
//! leave the object usable and may not swallow the wakes of others.

use ritsu::{
    channel::{self, broadcast, priority, rendezvous, watch},
    internal::WaitQueue,
    primitives::{AutoResetEvent, Event, ManualResetEvent, Notify, Semaphore},
    sim,
    sync::{
        Barrier, CancellationToken, Condvar, CountdownLatch, Mutex, OnceCell, Phaser, RwLock,
        VersionedEvent, WaitGroup,
    },
};
use ritsu_stress::harness::{inject, lock, Injected};
use ritsu_stress::{note, stress};
use std::{
    cell::Cell,
    future::Future,
    panic::{catch_unwind, AssertUnwindSafe},
    pin::Pin,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex as Std,
    },
    task::{Context, Wake, Waker},
};

type Wait = Pin<Box<dyn Future<Output = ()>>>;
type Touch = Arc<dyn Fn() + Send + Sync>;

struct Subject {
    name: &'static str,
    /// Take every internal lock for a moment.
    touch: Touch,
    wait: Box<dyn Fn() -> Wait>,
    /// Wake one or more waits.
    fire: Box<dyn Fn()>,
    /// A fire completes every current wait.
    broadcast: bool,
}

fn subject<F: Future<Output = ()> + 'static>(
    name: &'static str,
    broadcast: bool,
    touch: impl Fn() + Send + Sync + 'static,
    wait: impl Fn() -> F + 'static,
    fire: impl Fn() + 'static,
) -> Subject {
    Subject {
        name,
        touch: Arc::new(touch),
        wait: Box::new(move || Box::pin(wait())),
        fire: Box::new(fire),
        broadcast,
    }
}

/// Clone captured handles for a closure.
macro_rules! with {
    ($($name:ident),*; $body:expr) => {{
        $(let $name = $name.clone();)*
        $body
    }};
}

fn subjects() -> Vec<Subject> {
    let mut list = Vec::new();

    let (tx, rx) = channel::bounded::<u8>(1);
    list.push(subject(
        "bounded recv",
        false,
        with!(tx, rx; move || { let _ = (tx.len(), rx.is_closed()); }),
        with!(rx; move || with!(rx; async move { let _ = rx.recv().await; })),
        with!(tx; move || { let _ = tx.try_send(0); }),
    ));
    let (tx, rx) = channel::bounded::<u8>(1);
    tx.try_send(0).unwrap();
    list.push(subject(
        "bounded send",
        false,
        with!(tx, rx; move || { let _ = (tx.len(), rx.is_closed()); }),
        with!(tx; move || with!(tx; async move { let _ = tx.send(1).await; })),
        with!(rx; move || { let _ = rx.try_recv(); }),
    ));
    let (tx, rx) = channel::bounded::<u8>(1);
    list.push(subject(
        "bounded close",
        true,
        with!(tx, rx; move || { let _ = (tx.len(), rx.is_closed()); }),
        with!(rx; move || with!(rx; async move { let _ = rx.recv().await; })),
        with!(tx; move || { tx.close(); }),
    ));
    let (tx, rx) = priority::bounded::<u8>(1);
    list.push(subject(
        "priority recv",
        false,
        with!(tx, rx; move || { let _ = (tx.len(), rx.is_closed()); }),
        with!(rx; move || with!(rx; async move { let _ = rx.recv().await; })),
        with!(tx; move || { let _ = tx.try_send(0, 0); }),
    ));
    let (tx, rx) = rendezvous::channel::<u8>();
    list.push(subject(
        "rendezvous recv",
        false,
        with!(tx, rx; move || { let _ = (tx.is_closed(), rx.is_closed()); }),
        with!(rx; move || with!(rx; async move { let _ = rx.recv().await; })),
        // An offer wakes a receiver as soon as it is made.
        with!(tx; move || {
            let mut offer = std::pin::pin!(tx.send(0));
            let _ = offer.as_mut().poll(&mut Context::from_waker(Waker::noop()));
        }),
    ));
    let (tx, rx) = rendezvous::channel::<u8>();
    list.push(subject(
        "rendezvous send",
        false,
        with!(tx, rx; move || { let _ = (tx.is_closed(), rx.is_closed()); }),
        with!(tx; move || with!(tx; async move { let _ = tx.send(0).await; })),
        with!(rx; move || { let _ = rx.try_recv(); }),
    ));
    #[cfg(target_has_atomic = "64")]
    {
        let (tx, rx) = ritsu::internal::mailbox::channel::<u8>();
        for _ in 0..7 {
            assert!(tx.try_send(0).is_ok());
        }
        let rx = Arc::new(Std::new(rx));
        list.push(subject(
            "mailbox send",
            false,
            // A waker cannot reach the receiver, so it sends.
            with!(tx; move || drop(tx.try_send(9))),
            with!(tx; move || with!(tx; async move { let _ = tx.send(1).await; })),
            move || {
                let _ = lock(&rx).try_recv();
            },
        ));
    }
    let (tx, rx) = broadcast::channel::<u8>(2);
    let keep = rx.clone();
    list.push(subject(
        "broadcast recv",
        true,
        with!(tx; move || { let _ = (tx.receiver_count(), &keep); }),
        with!(tx; move || { let mut rx = tx.subscribe(); async move { let _ = rx.recv().await; } }),
        with!(tx; move || { let _ = tx.send(0); }),
    ));
    let (tx, rx) = watch::channel(0u8);
    list.push(subject(
        "watch changed",
        true,
        with!(tx; move || { let _ = (tx.receiver_count(), rx.latest()); }),
        with!(tx; move || { let mut rx = tx.subscribe(); async move { let _ = rx.changed().await; } }),
        with!(tx; move || { let _ = tx.send(0); }),
    ));

    let one = Semaphore::new(1);
    let held = Std::new(one.try_acquire());
    list.push(subject(
        "semaphore",
        false,
        with!(one; move || drop(one.try_acquire())),
        with!(one; move || with!(one; async move { drop(one.acquire().await); })),
        move || {
            // Return the permit and try to take it again.
            let permit = lock(&held).take();
            let result = catch_unwind(AssertUnwindSafe(|| drop(permit)));
            *lock(&held) = one.try_acquire();
            if let Err(payload) = result {
                std::panic::resume_unwind(payload);
            }
        },
    ));
    let mutex: &'static Mutex<()> = Box::leak(Box::default());
    let guard = Std::new(mutex.try_lock());
    list.push(subject(
        "mutex",
        false,
        || drop(mutex.try_lock()),
        || async { drop(mutex.lock().await) },
        move || {
            let old = lock(&guard).take();
            let result = catch_unwind(AssertUnwindSafe(|| drop(old)));
            *lock(&guard) = mutex.try_lock();
            if let Err(payload) = result {
                std::panic::resume_unwind(payload);
            }
        },
    ));
    let rwlock: &'static RwLock<()> = Box::leak(Box::default());
    let guard = Std::new(rwlock.try_write());
    list.push(subject(
        "rwlock read",
        false,
        || {
            drop(rwlock.try_read());
            drop(rwlock.try_write());
        },
        || async { drop(rwlock.read().await) },
        move || {
            let old = lock(&guard).take();
            let result = catch_unwind(AssertUnwindSafe(|| drop(old)));
            *lock(&guard) = rwlock.try_write();
            if let Err(payload) = result {
                std::panic::resume_unwind(payload);
            }
        },
    ));

    let signal = Notify::new();
    list.push(subject(
        "notify",
        false,
        with!(signal; move || signal.notify_one()),
        with!(signal; move || signal.notified()),
        move || signal.notify_one(),
    ));
    let signal = AutoResetEvent::new(false);
    list.push(subject(
        "auto reset",
        false,
        with!(signal; move || { signal.is_set(); }),
        with!(signal; move || signal.wait()),
        move || signal.set(),
    ));
    let gate = ManualResetEvent::new(false);
    list.push(subject(
        "manual reset",
        true,
        with!(gate; move || { gate.is_set(); }),
        with!(gate; move || gate.wait()),
        move || {
            let result = catch_unwind(AssertUnwindSafe(|| gate.set()));
            gate.reset();
            if let Err(payload) = result {
                std::panic::resume_unwind(payload);
            }
        },
    ));
    let event = Event::new();
    list.push(subject(
        "event",
        true,
        with!(event; move || drop(event.listen())),
        with!(event; move || event.listen()),
        move || {
            event.notify_all();
        },
    ));
    let line = WaitQueue::new();
    list.push(subject(
        "wait queue",
        true,
        with!(line; move || { line.len(); }),
        with!(line; move || line.register()),
        move || {
            line.wake_all();
        },
    ));
    let event = VersionedEvent::new();
    list.push(subject(
        "versioned event",
        true,
        with!(event; move || drop(event.subscribe())),
        with!(event; move || { let mut l = event.subscribe(); async move { l.changed().await; } }),
        move || {
            event.notify();
        },
    ));
    let token = CancellationToken::new();
    list.push(subject(
        "token",
        true,
        with!(token; move || { token.is_cancelled(); }),
        with!(token; move || with!(token; async move { token.cancelled().await })),
        move || {
            token.cancel();
        },
    ));
    let latch = CountdownLatch::new(1);
    list.push(subject(
        "latch",
        true,
        with!(latch; move || { latch.remaining(); }),
        with!(latch; move || with!(latch; async move { latch.wait().await })),
        move || {
            latch.count_down();
        },
    ));
    let group = WaitGroup::new();
    let worker = Std::new(Some(group.worker()));
    list.push(subject(
        "wait group",
        true,
        with!(group; move || { group.remaining(); }),
        with!(group; move || with!(group; async move { group.wait().await })),
        move || drop(lock(&worker).take()),
    ));
    let barrier: &'static Barrier = Box::leak(Box::new(Barrier::new(3)));
    list.push(subject(
        "barrier",
        false,
        || {
            // Arrive and leave again.
            let mut wait = std::pin::pin!(barrier.wait());
            let _ = wait.as_mut().poll(&mut Context::from_waker(Waker::noop()));
        },
        || async {
            barrier.wait().await;
        },
        || {},
    ));
    let phaser = Phaser::new();
    let own = Std::new(phaser.register());
    list.push(subject(
        "phaser",
        // A wait that was not polled yet holds the phase open.
        false,
        with!(phaser; move || { phaser.phase(); }),
        with!(phaser; move || {
            let mut party = phaser.register().unwrap();
            async move { party.arrive_and_wait().await; }
        }),
        move || {
            // Deregister the only party that has not arrived.
            let mut own = lock(&own);
            let party = std::mem::replace(&mut *own, phaser.register());
            drop(own);
            drop(party);
        },
    ));
    let pair: &'static (Mutex<()>, Condvar) = Box::leak(Box::default());
    list.push(subject(
        "condvar",
        false,
        || {
            pair.1.notify_one();
        },
        || async {
            let guard = pair.0.lock().await;
            drop(pair.1.wait(guard).await);
        },
        || {
            pair.1.notify_all();
        },
    ));
    let cell: &'static OnceCell<u8> = Box::leak(Box::new(OnceCell::new()));
    list.push(subject(
        "once cell",
        true,
        || {
            cell.get();
        },
        || async {
            cell.wait().await;
        },
        || {
            let mut set = std::pin::pin!(cell.set(1));
            let _ = set.as_mut().poll(&mut Context::from_waker(Waker::noop()));
        },
    ));
    let clock = sim::Clock::default();
    list.push(subject(
        "virtual clock",
        true,
        with!(clock; move || { clock.now(); }),
        with!(clock; move || with!(clock; async move { clock.sleep(1).await })),
        move || clock.advance(1),
    ));
    list
}

thread_local! {
    static NESTED: Cell<bool> = const { Cell::new(false) };
}

/// Uses the object on a wake and when the last clone is dropped.
struct Hook {
    touch: Touch,
    woken: Arc<AtomicBool>,
    panics: bool,
}
impl Hook {
    fn enter(&self) {
        if !NESTED.replace(true) {
            (self.touch)();
            NESTED.set(false);
        }
    }
}
impl Wake for Hook {
    fn wake(self: Arc<Self>) {
        self.woken.store(true, Ordering::SeqCst);
        self.enter();
        if self.panics && !std::thread::panicking() {
            inject();
        }
    }
}
impl Drop for Hook {
    fn drop(&mut self) {
        self.enter();
    }
}

fn guarded(work: impl FnOnce()) {
    if let Err(payload) = catch_unwind(AssertUnwindSafe(work)) {
        if !payload.is::<Injected>() {
            std::panic::resume_unwind(payload);
        }
    }
}

fn storm(name: &str, panics: bool) {
    stress(name, |rng| {
        for subject in subjects() {
            let mut rng = rng.fork();
            note(|| subject.name.into());
            let mut waits: Vec<(Wait, Arc<AtomicBool>)> = Vec::new();
            for _ in 0..rng.range(5, 40) {
                let index = rng.below(waits.len().max(1));
                match rng.below(10) {
                    0..=3 => {
                        note(|| "wait".into());
                        waits.push(((subject.wait)(), Arc::new(AtomicBool::new(true))));
                    }
                    4..=6 if !waits.is_empty() => {
                        note(|| format!("poll {index}"));
                        // A wait that panicked must not be polled again.
                        let mut ended = true;
                        waits[index].1 = Arc::default();
                        guarded(|| {
                            let waker = Waker::from(Arc::new(Hook {
                                touch: subject.touch.clone(),
                                woken: waits[index].1.clone(),
                                panics: panics && rng.chance(40),
                            }));
                            let mut context = Context::from_waker(&waker);
                            ended = waits[index].0.as_mut().poll(&mut context).is_ready();
                        });
                        if ended {
                            let wait = waits.swap_remove(index);
                            guarded(|| drop(wait));
                        }
                    }
                    7 if !waits.is_empty() => {
                        note(|| format!("drop {index}"));
                        let wait = waits.swap_remove(index);
                        guarded(|| drop(wait));
                    }
                    8 | 9 => {
                        note(|| "fire".into());
                        guarded(|| (subject.fire)());
                        if subject.broadcast {
                            for (index, (_, woken)) in waits.iter().enumerate() {
                                assert!(
                                    woken.load(Ordering::SeqCst),
                                    "{}: wait {index} was not woken",
                                    subject.name
                                );
                            }
                        }
                    }
                    _ => {}
                }
            }
            while let Some(wait) = waits.pop() {
                guarded(|| drop(wait));
            }
            (subject.touch)();
        }
    });
}

#[test]
fn wakers_may_use_the_object() {
    storm("wakers_may_use_the_object", false);
}

#[test]
fn panicking_wakers_are_contained() {
    storm("panicking_wakers_are_contained", true);
}
