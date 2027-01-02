//! Every order of a few operations on one task, with weak memory.
//!
//! The thread that gains the execution right runs the task at once. So no lock of a
//! queue adds an order that the word of the task has to provide itself. The cells of
//! the task and `data` are those of Loom, which reports unordered accesses.
#![cfg(not(miri))]
#![deny(clippy::undocumented_unsafe_blocks)]
use loom::{
    cell::UnsafeCell,
    sync::atomic::{
        AtomicBool, AtomicUsize,
        Ordering::{Acquire, Relaxed, Release},
    },
    thread,
};
use ritsu_core_loom::task::{self, Handle, JoinError, Reference, Runnable, Schedule};
use std::{
    future::Future,
    pin::Pin,
    sync::Arc,
    task::{Context, Poll, Wake, Waker},
};

#[derive(Default)]
struct Shared {
    ready: AtomicBool,
    // A poll that runs too early reads this as well. After the wake it must be true, and
    // only the word of the task can guarantee that.
    data: UnsafeCell<u32>,
    drops: AtomicUsize,
    outputs: AtomicUsize,
    rung: AtomicUsize,
}

// SAFETY: Loom reports unordered accesses to the only cell.
unsafe impl Sync for Shared {}

struct Direct;
impl Schedule for Direct {
    fn schedule(task: Runnable<Self>) {
        let mut next = Some(task);
        while let Some(task) = next {
            next = task.run();
        }
    }
}

struct Job {
    shared: Arc<Shared>,
    waker: Arc<std::sync::Mutex<Option<Waker>>>,
    // Every poll and the drop write here without synchronization of their own.
    own: UnsafeCell<u32>,
}
struct Output(Arc<Shared>, UnsafeCell<u32>);
impl Drop for Output {
    fn drop(&mut self) {
        self.1.with(|own| {
            // SAFETY: the exclusive drop borrow owns the initialized output cell.
            assert_eq!(unsafe { *own }, 5);
        });
        self.0.outputs.fetch_add(1, Relaxed);
    }
}
impl Future for Job {
    type Output = Output;
    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Output> {
        self.own.with_mut(|own| {
            // SAFETY: the task's execution right grants exclusive access for this poll.
            unsafe { *own += 1 }
        });
        // Only the first poll, which is before all threads.
        self.waker
            .lock()
            .unwrap()
            .get_or_insert_with(|| context.waker().clone());
        if !self.shared.ready.load(Acquire) {
            return Poll::Pending;
        }
        self.shared.data.with(|data| {
            // SAFETY: acquire of ready observes the sole publisher's completed write.
            assert_eq!(unsafe { *data }, 7);
        });
        Poll::Ready(Output(self.shared.clone(), UnsafeCell::new(5)))
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        self.own.with_mut(|own| {
            // SAFETY: the exclusive drop borrow owns the initialized job cell.
            unsafe { *own += 1 }
        });
        self.shared.drops.fetch_add(1, Relaxed);
    }
}

struct Bell(Arc<Shared>);
impl Wake for Bell {
    fn wake(self: Arc<Self>) {
        self.0.rung.fetch_add(1, Relaxed);
    }
}

struct Setup {
    shared: Arc<Shared>,
    waker: Waker,
    reference: Reference<Direct>,
    handle: Handle<Output>,
}

// A task that was polled once and waits.
fn waiting() -> Setup {
    let shared = Arc::<Shared>::default();
    let slot = Arc::default();
    let job = Job {
        shared: shared.clone(),
        waker: Arc::clone(&slot),
        own: UnsafeCell::new(0),
    };
    let (task, handle) = task::new(job, Direct);
    let reference = task.reference();
    Direct::schedule(task);
    let waker = slot.lock().unwrap().take().unwrap();
    Setup {
        shared,
        waker,
        reference,
        handle,
    }
}

impl Shared {
    fn publish(&self, waker: Waker) {
        self.data.with_mut(|data| {
            // SAFETY: this is the only publisher, and readers require its release below.
            unsafe { *data = 7 }
        });
        self.ready.store(true, Release);
        waker.wake();
    }
}

fn poll(handle: &mut Handle<Output>, shared: &Arc<Shared>) -> Poll<Result<Output, JoinError>> {
    let waker = Waker::from(Arc::new(Bell(shared.clone())));
    Pin::new(handle).poll(&mut Context::from_waker(&waker))
}

fn model(test: impl Fn() + Send + Sync + 'static) {
    bounded(4, test);
}

fn bounded(preemptions: usize, test: impl Fn() + Send + Sync + 'static) {
    let mut builder = loom::model::Builder::new();
    builder.preemption_bound = Some(preemptions);
    builder.check(test);
}

#[test]
fn a_wake_makes_its_data_visible_and_the_handle_gets_the_output() {
    model(|| {
        let mut it = waiting();
        let shared = it.shared.clone();
        let waker = it.waker;
        let thread = thread::spawn(move || shared.publish(waker));
        let first = poll(&mut it.handle, &it.shared);
        let second = if first.is_pending() {
            poll(&mut it.handle, &it.shared)
        } else {
            first
        };
        thread.join().unwrap();
        let rung = it.shared.rung.load(Relaxed);
        if second.is_pending() {
            assert_eq!(rung, 1, "the end rings the last waker");
            assert!(poll(&mut it.handle, &it.shared).is_ready());
        }
        assert_eq!(it.shared.drops.load(Relaxed), 1);
        drop(second);
        assert_eq!(it.shared.outputs.load(Relaxed), 1);
    });
}

#[test]
fn a_spurious_wake_does_not_hide_the_real_one() {
    model(|| {
        let mut it = waiting();
        let spurious = it.waker.clone();
        let other = thread::spawn(move || spurious.wake());
        it.shared.publish(it.waker);
        other.join().unwrap();
        assert!(matches!(
            poll(&mut it.handle, &it.shared),
            Poll::Ready(Ok(_))
        ));
        assert_eq!(it.shared.drops.load(Relaxed), 1);
    });
}

#[test]
fn abort_races_with_the_last_wake() {
    model(|| {
        let mut it = waiting();
        let reference = it.reference;
        let other = thread::spawn(move || reference.abort());
        it.shared.publish(it.waker);
        other.join().unwrap();
        assert!(poll(&mut it.handle, &it.shared).is_ready());
        assert_eq!(it.shared.drops.load(Relaxed), 1);
    });
}

// What an abandoned wait of a `TaskGroup` does.
#[test]
fn forgetting_the_waker_races_with_the_end() {
    model(|| {
        let mut it = waiting();
        let shared = it.shared.clone();
        let old = Arc::new(Bell(shared.clone()));
        let waker = Waker::from(old.clone());
        let first = Pin::new(&mut it.handle).poll(&mut Context::from_waker(&waker));
        assert!(first.is_pending());
        drop(waker);
        let waker = it.waker;
        let thread = thread::spawn(move || shared.publish(waker));
        it.handle.unregister();
        // A second time finds nothing to do.
        it.handle.unregister();
        let early = it.shared.rung.load(Relaxed);
        let second = poll(&mut it.handle, &it.shared);
        thread.join().unwrap();
        assert_eq!(Arc::strong_count(&old), 1, "the old waker is gone");
        let output = if second.is_pending() {
            assert_eq!(early, 0);
            assert_eq!(it.shared.rung.load(Relaxed), 1, "the new waker");
            poll(&mut it.handle, &it.shared)
        } else {
            second
        };
        assert!(matches!(&output, Poll::Ready(Ok(_))));
        drop(output);
        assert_eq!(it.shared.outputs.load(Relaxed), 1);
        assert_eq!(it.shared.drops.load(Relaxed), 1);
    });
}

// An abort handle that is used while the handle takes the output and the memory goes.
#[test]
fn a_late_abort_handle_does_nothing() {
    model(|| {
        let mut it = waiting();
        let abort = it.handle.abort_handle();
        drop(it.reference);
        let other = thread::spawn(move || abort.abort());
        it.shared.publish(it.waker);
        let end = poll(&mut it.handle, &it.shared);
        drop(it.handle);
        other.join().unwrap();
        let output = matches!(&end, Poll::Ready(Ok(_)));
        drop(end);
        assert_eq!(it.shared.drops.load(Relaxed), 1);
        assert_eq!(it.shared.outputs.load(Relaxed), usize::from(output));
    });
}

#[test]
fn dropping_or_detaching_the_handle_races_with_the_end() {
    for detach in [false, true] {
        for wait in [false, true] {
            model(move || {
                let mut it = waiting();
                if wait {
                    assert!(poll(&mut it.handle, &it.shared).is_pending());
                }
                let (handle, shared) = (it.handle, it.shared.clone());
                let other = thread::spawn(move || {
                    if detach {
                        handle.detach();
                    } else {
                        drop(handle);
                    }
                });
                shared.publish(it.waker);
                other.join().unwrap();
                drop(it.reference);
                assert_eq!(shared.drops.load(Relaxed), 1);
                let finished = shared.outputs.load(Relaxed);
                assert!(finished == 1 || !detach && finished == 0);
                // Everything is freed, also the waker of the handle.
                assert_eq!(Arc::strong_count(&shared), 2);
            });
        }
    }
}

#[test]
fn three_threads_wake_abort_and_join() {
    model(|| {
        let it = waiting();
        let (shared, waker) = (it.shared.clone(), it.waker);
        let reference = it.reference;
        let one = thread::spawn(move || shared.publish(waker));
        let two = thread::spawn(move || reference.abort());
        let mut handle = it.handle;
        let early = poll(&mut handle, &it.shared).is_ready();
        if !early {
            drop(handle);
        }
        one.join().unwrap();
        two.join().unwrap();
        assert_eq!(it.shared.drops.load(Relaxed), 1);
    });
}

// The word changes under `begin`: by an abort and the handle, and by a wake from the poll
// itself. None of them may stop the run or be lost.
#[test]
fn an_abort_and_a_join_meet_the_begin() {
    // All three at once with more than one preemption take minutes.
    for (abort, join, preemptions) in [(true, false, 4), (false, true, 4), (true, true, 1)] {
        bounded(preemptions, move || {
            let shared = Arc::<Shared>::default();
            let job = Job {
                shared: shared.clone(),
                waker: Arc::default(),
                own: UnsafeCell::new(0),
            };
            let (task, mut handle) = task::new(job, Direct);
            let reference = task.reference();
            let aborting = abort.then(|| {
                let reference = reference.clone();
                thread::spawn(move || reference.abort())
            });
            let joined = shared.clone();
            let joining = join.then(|| {
                thread::spawn(move || {
                    let ready = poll(&mut handle, &joined).is_ready();
                    (handle, ready)
                })
            });
            Direct::schedule(task);
            if let Some(aborting) = aborting {
                aborting.join().unwrap();
            } else {
                reference.abort();
            }
            // The abort ends it in every order, and the handle learns that once.
            assert_eq!(shared.drops.load(Relaxed), 1);
            let Some(joining) = joining else { return };
            let (mut handle, ready) = joining.join().unwrap();
            if !ready {
                assert_eq!(shared.rung.load(Relaxed), 1);
                let end = poll(&mut handle, &shared);
                assert!(matches!(end, Poll::Ready(Err(JoinError::Cancelled))));
            }
        });
    }
}
