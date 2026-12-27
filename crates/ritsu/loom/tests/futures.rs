//! FutureSet and Shared under Loom. Both files are the production sources,
//! compiled against the `sync` module below, so there is no separate model
//! to keep in step. Mutexes and the queued flag are Loom's. Arc and Weak are
//! from std because Waker requires them, so Loom does not interleave inside
//! reference count changes. The helpers in `primitives` and `coop` replace
//! callback isolation and the budget, which are not part of the protocol.
#![forbid(unsafe_code)]
#![allow(dead_code)]
use loom::{
    sync::{atomic::AtomicUsize, Notify},
    thread,
};
use std::{
    cell::Cell,
    future::{poll_fn, Future},
    mem::ManuallyDrop,
    ops::Deref,
    panic::{catch_unwind, AssertUnwindSafe},
    pin::Pin,
    sync::{atomic::Ordering, Arc},
    task::{Context, Poll, Wake, Waker},
};

#[path = "../../src/future/set.rs"]
mod set;
#[path = "../../src/future/shared.rs"]
mod shared;
use set::FutureSet;
use shared::shared;

thread_local! {
    // Loom runs its threads on one system thread, so they share this.
    static PLAIN_CLEAR: Cell<bool> = const { Cell::new(false) };
}
mod sync {
    pub use loom::sync::Mutex;
    use std::sync::atomic::Ordering;

    /// Loom's flag, with an optional fault for the negative control.
    pub struct AtomicBool(loom::sync::atomic::AtomicBool);
    impl AtomicBool {
        pub fn new(value: bool) -> Self {
            Self(loom::sync::atomic::AtomicBool::new(value))
        }
        pub fn swap(&self, value: bool, order: Ordering) -> bool {
            if !value && super::PLAIN_CLEAR.get() {
                self.0.store(value, Ordering::Release);
                return true;
            }
            self.0.swap(value, order)
        }
    }
}
mod primitives {
    use std::task::Waker;
    pub fn retire_observer(waker: Option<Waker>) {
        drop(waker);
    }
    pub fn retire_committed(waker: Option<Waker>) {
        drop(waker);
    }
    pub fn wake_selected(waker: Waker) {
        waker.wake();
    }
    pub fn run_batch<T>(items: impl IntoIterator<Item = T>, run: impl FnMut(T)) {
        items.into_iter().for_each(run);
    }
}
mod blocking {
    pub fn isolated<T>(work: impl FnOnce() -> T) -> Result<T, ()> {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).map_err(drop)
    }
}
mod coop {
    use std::task::{Context, Poll};
    pub fn poll_checkpoint(_: &mut Context<'_>) -> Poll<()> {
        Poll::Ready(())
    }
}

struct Unpark(Notify);
impl Wake for Unpark {
    fn wake(self: Arc<Self>) {
        self.0.notify();
    }
}
/// Poll once per wake. Loom reports a lost wake as a deadlock.
fn block_on<F: Future>(future: F) -> F::Output {
    let mut future = std::pin::pin!(future);
    let unpark = Arc::new(Unpark(Notify::new()));
    let waker = Waker::from(unpark.clone());
    loop {
        if let Poll::Ready(output) = future.as_mut().poll(&mut Context::from_waker(&waker)) {
            return output;
        }
        unpark.0.wait();
    }
}
fn poll_once<F: Future + Unpin>(future: &mut F, waker: &Waker) -> Poll<F::Output> {
    Pin::new(future).poll(&mut Context::from_waker(waker))
}
/// Counts wakes with a Loom atomic.
struct Count(AtomicUsize);
impl Wake for Count {
    fn wake(self: Arc<Self>) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

type Child = Pin<Box<dyn Future<Output = ()> + Send>>;
type WakerSlot = Arc<std::sync::Mutex<Option<Waker>>>;
/// Completes when `needed` bits are set. All accesses are relaxed. Only the
/// wake protocol can make the bits visible to the poll that follows a wake.
/// The first poll leaves the waker in the slot before any thread starts.
fn bits(needed: usize, seen: Arc<AtomicUsize>, slot: WakerSlot) -> impl Future<Output = ()> {
    poll_fn(move |cx| {
        let mut slot = slot.lock().unwrap();
        if slot.is_none() {
            *slot = Some(cx.waker().clone());
            return Poll::Pending;
        }
        if seen.load(Ordering::Relaxed) == needed {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    })
}
fn taken(slot: &WakerSlot) -> Waker {
    slot.lock().unwrap().clone().unwrap()
}
/// Unwinding needs more than the default stack of a Loom thread.
fn with_unwind_stack<T: Send + 'static>(
    body: impl FnOnce() -> T + Send + 'static,
) -> thread::JoinHandle<T> {
    let builder = thread::Builder::new().stack_size(0x20000);
    builder.spawn(body).unwrap()
}
fn model(preemptions: usize, body: impl Fn() + Sync + Send + 'static) {
    let mut builder = loom::model::Builder::new();
    builder.preemption_bound = Some(preemptions);
    builder.check(body);
}

fn two_wakers_race_polls_of_one_child() {
    model(3, || {
        let (seen, slot) = (Arc::new(AtomicUsize::new(0)), WakerSlot::default());
        let mut set = FutureSet::new();
        set.push(bits(3, seen.clone(), slot.clone()));
        assert!(set
            .poll_next(&mut Context::from_waker(Waker::noop()))
            .is_pending());
        let threads = [1, 2].map(|bit| {
            let (seen, waker) = (seen.clone(), taken(&slot));
            thread::spawn(move || {
                seen.fetch_add(bit, Ordering::Relaxed);
                waker.wake();
            })
        });
        // Exercise the polling protocol directly. The negative control unwinds
        // from Loom's deadlock detector, where acquiring another Loom lock in
        // the async adapter's cancellation guard would abort the process.
        assert_eq!(block_on(poll_fn(|cx| set.poll_next(cx))), Some(()));
        assert!(set.is_empty());
        for thread in threads {
            thread.join().unwrap();
        }
    });
}

#[test]
fn a_wake_during_a_poll_is_delivered_with_its_data() {
    two_wakers_race_polls_of_one_child();
}

#[test]
#[should_panic(expected = "deadlock")]
fn clearing_the_flag_without_reading_it_loses_data() {
    PLAIN_CLEAR.set(true);
    two_wakers_race_polls_of_one_child();
}

#[test]
fn a_wake_racing_removal_never_polls_the_replacement() {
    model(3, || {
        let (seen, slot) = (Arc::new(AtomicUsize::new(0)), WakerSlot::default());
        let polls = Arc::new(std::sync::Mutex::new(0));
        let mut set: FutureSet<Child> = FutureSet::new();
        let old = set.push(Box::pin(bits(1, seen, slot.clone())));
        let mut cx = Context::from_waker(Waker::noop());
        assert!(set.poll_next(&mut cx).is_pending());
        let waker = taken(&slot);
        let thread = thread::spawn(move || waker.wake());
        assert!(set.remove(old).is_some());
        let counted = polls.clone();
        let new = set.push(Box::pin(poll_fn(move |_| {
            *counted.lock().unwrap() += 1;
            Poll::Pending
        })));
        assert_ne!(old, new);
        assert!(set.poll_next(&mut cx).is_pending());
        thread.join().unwrap();
        assert!(set.poll_next(&mut cx).is_pending());
        assert_eq!(
            *polls.lock().unwrap(),
            1,
            "only its own insertion polls the new child"
        );
        assert!(set.remove(old).is_none());
    });
}

#[test]
fn dropping_a_set_racing_a_wake_frees_everything() {
    model(3, || {
        let (seen, slot) = (Arc::new(AtomicUsize::new(0)), WakerSlot::default());
        let mut set = FutureSet::new();
        set.push(bits(1, seen.clone(), slot.clone()));
        let parent = Arc::new(Count(AtomicUsize::new(0)));
        let waker = Waker::from(parent.clone());
        assert!(set.poll_next(&mut Context::from_waker(&waker)).is_pending());
        drop(waker);
        let child = slot.lock().unwrap().take().unwrap();
        let thread = thread::spawn(move || child.wake());
        drop(set);
        thread.join().unwrap();
        // A cycle between queue and child would keep the parent waker.
        assert_eq!(Arc::strong_count(&parent), 1);
        assert_eq!(Arc::strong_count(&seen), 1);
        assert!(parent.0.load(Ordering::SeqCst) <= 1);
    });
}

#[test]
fn a_panicking_child_racing_its_own_wake_leaves_siblings() {
    model(3, || {
        let (seen, slot) = (Arc::new(AtomicUsize::new(0)), WakerSlot::default());
        let mut set: FutureSet<Child> = FutureSet::new();
        let child = bits(0, Arc::new(AtomicUsize::new(0)), slot.clone());
        set.push(Box::pin(async move {
            child.await;
            std::panic::resume_unwind(Box::new("child"));
        }));
        let sibling = WakerSlot::default();
        set.push(Box::pin(bits(1, seen.clone(), sibling.clone())));
        assert!(set
            .poll_next(&mut Context::from_waker(Waker::noop()))
            .is_pending());
        let (bad, good) = (taken(&slot), taken(&sibling));
        let thread = thread::spawn(move || {
            bad.wake_by_ref();
            seen.store(1, Ordering::Relaxed);
            good.wake();
            bad.wake();
        });
        // The panic can arrive before or after the output of the sibling.
        let poller = with_unwind_stack(move || {
            let (mut panics, mut outputs) = (0, 0);
            while panics + outputs < 2 {
                match catch_unwind(AssertUnwindSafe(|| block_on(set.next()))) {
                    Ok(Some(())) => outputs += 1,
                    Ok(None) => panic!("lost a child"),
                    Err(_) => panics += 1,
                }
            }
            assert!(set.is_empty());
            (panics, outputs)
        });
        assert_eq!(poller.join().unwrap(), (1, 1));
        thread.join().unwrap();
    });
}

/// Two clones on two threads and a waker on a third.
#[test]
fn shared_wakes_reach_whichever_clone_can_poll() {
    model(2, || {
        let (seen, slot) = (Arc::new(AtomicUsize::new(0)), WakerSlot::default());
        let mut first = shared(bits(1, seen.clone(), slot.clone()));
        assert!(poll_once(&mut first, Waker::noop()).is_pending());
        let second = first.clone();
        let peer = thread::spawn(move || block_on(second));
        let waker = taken(&slot);
        let notifier = thread::spawn(move || {
            seen.store(1, Ordering::Relaxed);
            waker.wake();
        });
        block_on(first);
        peer.join().unwrap();
        notifier.join().unwrap();
    });
}

#[test]
fn dropping_the_driver_racing_a_wake_passes_the_turn_on() {
    model(3, || {
        let (seen, slot) = (Arc::new(AtomicUsize::new(0)), WakerSlot::default());
        let mut driver = shared(bits(1, seen.clone(), slot.clone()));
        let waiting = driver.clone();
        assert!(poll_once(&mut driver, Waker::noop()).is_pending());
        let waker = taken(&slot);
        let notifier = thread::spawn(move || {
            seen.store(1, Ordering::Relaxed);
            waker.wake();
        });
        let dropper = thread::spawn(move || drop(driver));
        block_on(waiting);
        notifier.join().unwrap();
        dropper.join().unwrap();
    });
}

/// The documented limit. A woken clone that is neither polled nor dropped
/// keeps its turn.
#[test]
#[should_panic(expected = "deadlock")]
fn an_idle_driver_keeps_its_turn() {
    // Clones are never dropped. Loom cannot run their destructors while the
    // expected deadlock unwinds.
    model(2, || {
        let (seen, slot) = (Arc::new(AtomicUsize::new(0)), WakerSlot::default());
        let mut driver = ManuallyDrop::new(shared(bits(1, seen.clone(), slot.clone())));
        let mut waiting = ManuallyDrop::new(driver.deref().clone());
        assert!(poll_once(&mut *driver, Waker::noop()).is_pending());
        let waker = taken(&slot);
        let notifier = thread::spawn(move || {
            seen.store(1, Ordering::Relaxed);
            waker.wake();
        });
        block_on(&mut *waiting);
        notifier.join().unwrap();
    });
}

#[test]
fn dropping_the_last_clone_racing_a_wake_drops_the_future_once() {
    struct Dropped(Arc<Count>);
    impl Drop for Dropped {
        fn drop(&mut self) {
            self.0 .0.fetch_add(1, Ordering::SeqCst);
        }
    }
    model(3, || {
        let (seen, slot) = (Arc::new(AtomicUsize::new(0)), WakerSlot::default());
        let drops = Arc::new(Count(AtomicUsize::new(0)));
        let guard = Dropped(drops.clone());
        let inner = bits(1, seen, slot.clone());
        let mut first = shared(async move {
            let _guard = guard;
            inner.await
        });
        let task = Arc::new(Count(AtomicUsize::new(0)));
        let waker = Waker::from(task.clone());
        assert!(poll_once(&mut first, &waker).is_pending());
        drop(waker);
        let second = first.clone();
        let inner = slot.lock().unwrap().take().unwrap();
        let threads = [
            thread::spawn(move || inner.wake()),
            thread::spawn(move || drop(second)),
        ];
        drop(first);
        for thread in threads {
            thread.join().unwrap();
        }
        assert_eq!(drops.0.load(Ordering::SeqCst), 1);
        assert_eq!(Arc::strong_count(&task), 1, "no registration is left");
    });
}

#[test]
fn a_shared_panic_reaches_every_clone() {
    model(2, || {
        let (seen, slot) = (Arc::new(AtomicUsize::new(0)), WakerSlot::default());
        let inner = bits(1, seen.clone(), slot.clone());
        let mut first = shared(async move {
            inner.await;
            if true {
                std::panic::resume_unwind(Box::new("original"));
            }
        });
        assert!(poll_once(&mut first, Waker::noop()).is_pending());
        let second = first.clone();
        // The clone outlives the unwind. Loom cannot switch threads inside
        // one, which releasing a clone would require.
        let original = |mut clone: shared::Shared<_>| {
            let run = AssertUnwindSafe(|| block_on(&mut clone));
            let payload = catch_unwind(run).unwrap_err();
            payload.downcast_ref::<&str>() == Some(&"original")
        };
        let peer = with_unwind_stack(move || original(second));
        let waker = taken(&slot);
        let notifier = thread::spawn(move || {
            seen.store(1, Ordering::Relaxed);
            waker.wake();
        });
        let here = with_unwind_stack(move || original(first));
        assert_ne!(
            here.join().unwrap(),
            peer.join().unwrap(),
            "one clone sees the payload"
        );
        notifier.join().unwrap();
    });
}

#[test]
fn terminal_wake_racing_withdrawal_notifies_every_surviving_peer_once() {
    model(2, || {
        let (seen, slot) = (Arc::new(AtomicUsize::new(0)), WakerSlot::default());
        let mut driver = shared(bits(1, seen.clone(), slot.clone()));
        let mut survivor = driver.clone();
        let mut departing = driver.clone();
        let kept = Arc::new(Count(AtomicUsize::new(0)));
        let removed = Arc::new(Count(AtomicUsize::new(0)));
        assert!(poll_once(&mut driver, Waker::noop()).is_pending());
        assert!(poll_once(&mut survivor, &Waker::from(kept.clone())).is_pending());
        assert!(poll_once(&mut departing, &Waker::from(removed.clone())).is_pending());

        let waker = taken(&slot);
        seen.store(1, Ordering::Relaxed);
        waker.wake_by_ref();
        let late = thread::spawn(move || waker.wake());
        let leave = thread::spawn(move || drop(departing));
        assert!(poll_once(&mut driver, Waker::noop()).is_ready());
        late.join().unwrap();
        leave.join().unwrap();
        assert_eq!(kept.0.load(Ordering::SeqCst), 1);
        assert!(removed.0.load(Ordering::SeqCst) <= 1);
        assert!(poll_once(&mut survivor, Waker::noop()).is_ready());
    });
}

#[test]
fn final_removal_racing_publication_does_not_retain_the_parent() {
    model(2, || {
        let slot = WakerSlot::default();
        let mut set = FutureSet::new();
        let key = set.push(bits(1, Arc::new(AtomicUsize::new(0)), slot.clone()));
        let parent = Arc::new(Count(AtomicUsize::new(0)));
        let waker = Waker::from(parent.clone());
        let mut cx = Context::from_waker(&waker);
        assert!(set.poll_next(&mut cx).is_pending());

        let child = taken(&slot);
        let late = child.clone();
        let sender = thread::spawn(move || child.wake());
        drop(set.remove(key).unwrap());
        sender.join().unwrap();
        drop(waker);
        assert_eq!(Arc::strong_count(&parent), 1);
        let fired = parent.0.load(Ordering::SeqCst);
        assert!(fired <= 1);
        late.wake();
        assert_eq!(parent.0.load(Ordering::SeqCst), fired);
        assert!(set.is_empty());
    });
}

#[test]
fn cancelling_a_wait_racing_publication_keeps_the_child_ready() {
    model(2, || {
        let (seen, slot) = (Arc::new(AtomicUsize::new(0)), WakerSlot::default());
        let mut set = FutureSet::new();
        let key = set.push(bits(1, seen.clone(), slot.clone()));
        let parent = Arc::new(Count(AtomicUsize::new(0)));
        let waker = Waker::from(parent.clone());
        let sender = {
            let mut wait = std::pin::pin!(set.next());
            let mut cx = Context::from_waker(&waker);
            assert!(wait.as_mut().poll(&mut cx).is_pending());
            let child = taken(&slot);
            thread::spawn(move || {
                seen.store(1, Ordering::Relaxed);
                child.wake();
            })
        };
        sender.join().unwrap();
        drop(waker);
        assert_eq!(Arc::strong_count(&parent), 1);
        assert!(parent.0.load(Ordering::SeqCst) <= 1);
        assert_eq!(block_on(set.next_with_key()), Some((key, ())));
    });
}
