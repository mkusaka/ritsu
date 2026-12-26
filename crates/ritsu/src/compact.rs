//! Experimental local FIFO using async-task's combined task allocation.
//! Scheduling, cancellation requests and owner shutdown are managed here.
use crate::Cancelled;
use async_task::{FallibleTask, Runnable};
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    future::Future,
    pin::Pin,
    rc::{Rc, Weak},
    sync::{Arc, Condvar, Mutex},
    task::{Context, Poll, Wake, Waker},
};

#[derive(Default)]
struct Ready {
    queue: VecDeque<Runnable<usize>>,
    root: bool,
}

#[derive(Default)]
struct Schedule {
    ready: Mutex<Ready>,
    available: Condvar,
}

impl Schedule {
    fn push(&self, job: Runnable<usize>) {
        self.ready.lock().unwrap().queue.push_back(job);
        self.available.notify_one();
    }
}

impl Wake for Schedule {
    fn wake(self: Arc<Self>) {
        self.wake_by_ref();
    }
    fn wake_by_ref(self: &Arc<Self>) {
        self.ready.lock().unwrap().root = true;
        self.available.notify_one();
    }
}

include!("compact_steps.rs");
macro_rules! rust_items {
    ($($i:item)*) => { $($i)* };
}
compact_steps!(rust_items);

// The first runnable is already in the FIFO, so only a task that has
// started needs a retained waker. Vacancies link the free list in place.
enum Slot {
    Vacant(Option<usize>),
    Queued(u64),
    Started(u64, Waker),
    Cancelled,
}

#[derive(Default)]
struct Registry {
    jobs: Vec<Slot>,
    free: Option<usize>,
    active: usize,
    generation: u64,
}

// Captured before the first poll, including for never-started tasks.
struct Lease(Rc<RefCell<Registry>>, usize);

impl Drop for Lease {
    fn drop(&mut self) {
        let mut registry = self.0.borrow_mut();
        let free = registry.free.replace(self.1);
        let job = std::mem::replace(&mut registry.jobs[self.1], Slot::Vacant(free));
        registry.active -= 1;
        drop(registry);
        drop(job);
    }
}

/// Dropping an attached handle requests cancellation. Awaiting after abort
/// observes cleanup. Calling detach relinquishes observation.
#[must_use]
pub struct Task<T> {
    inner: FallibleTask<T, usize>,
    owner: Weak<RefCell<Registry>>,
    index: usize,
    generation: u64,
}

impl<T> Task<T> {
    pub fn abort(&self) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let mut registry = owner.borrow_mut();
        let slot = &mut registry.jobs[self.index];
        let active = match slot {
            Slot::Queued(id) | Slot::Started(id, _) => Some(*id),
            _ => None,
        };
        if can_abort(self.generation, active) {
            let old = std::mem::replace(slot, Slot::Cancelled);
            drop(registry);
            if let Slot::Started(_, waker) = old {
                waker.wake();
            }
        }
    }
    pub fn detach(self) {
        self.inner.detach();
    }
}

impl<T> Future for Task<T> {
    type Output = Result<T, Cancelled>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.inner)
            .poll(cx)
            .map(|result| result.ok_or(Cancelled))
    }
}

/// Single owner, cross-thread wakeups and inline task storage. Capacity
/// reserves registry and queue space, and does not impose an admission limit.
#[derive(Default)]
pub struct Executor {
    schedule: Arc<Schedule>,
    registry: Rc<RefCell<Registry>>,
    driving: Cell<bool>,
}

impl Executor {
    pub fn with_capacity(n: usize) -> Self {
        let ex = Self::default();
        ex.schedule.ready.lock().unwrap().queue.reserve_exact(n);
        ex.registry.borrow_mut().jobs.reserve_exact(n);
        ex
    }

    pub fn spawn_local<T: 'static>(&self, future: impl Future<Output = T> + 'static) -> Task<T> {
        let mut registry = self.registry.borrow_mut();
        let generation = next_generation(registry.generation).expect("compact identity exhausted");
        registry.generation = generation;
        let index = if let Some(index) = registry.free {
            let Slot::Vacant(next) = registry.jobs[index] else {
                unreachable!()
            };
            registry.free = next;
            registry.jobs[index] = Slot::Queued(generation);
            index
        } else {
            registry.jobs.push(Slot::Queued(generation));
            registry.jobs.len() - 1
        };
        registry.active += 1;
        drop(registry);
        let lease = Lease(self.registry.clone(), index);
        let schedule = self.schedule.clone();
        let (runnable, handle) = async_task::Builder::new().metadata(index).spawn_local(
            move |_| async move {
                let _lease = lease;
                future.await
            },
            move |r| schedule.push(r),
        );
        // Only the owner can spawn and it cannot be waiting here.
        self.schedule
            .ready
            .lock()
            .unwrap()
            .queue
            .push_back(runnable);
        Task {
            inner: handle.fallible(),
            owner: Rc::downgrade(&self.registry),
            index,
            generation,
        }
    }

    pub fn tick(&self) -> bool {
        let next = self.schedule.ready.lock().unwrap().queue.pop_front();
        let Some(job) = next else { return false };
        let mut registry = self.registry.borrow_mut();
        let slot = &mut registry.jobs[*job.metadata()];
        match slot {
            Slot::Queued(id) => *slot = Slot::Started(*id, job.waker()),
            Slot::Started(..) => {}
            Slot::Cancelled => return true,
            Slot::Vacant(_) => unreachable!("runnable outlived lease"),
        }
        drop(registry);
        job.run();
        true
    }

    pub fn run_until<F: Future>(&self, future: F) -> F::Output {
        assert!(!self.driving.replace(true), "nested run_until");
        struct Reset<'a>(&'a Cell<bool>);
        impl Drop for Reset<'_> {
            fn drop(&mut self) {
                self.0.set(false);
            }
        }
        let _reset = Reset(&self.driving);
        let waker = Waker::from(self.schedule.clone());
        let mut cx = Context::from_waker(&waker);
        let mut future = std::pin::pin!(future);
        if let Poll::Ready(result) = future.as_mut().poll(&mut cx) {
            return result;
        }
        loop {
            let mut ready = self.schedule.ready.lock().unwrap();
            while !ready.root && ready.queue.is_empty() {
                ready = self.schedule.available.wait(ready).unwrap();
            }
            let root = std::mem::take(&mut ready.root);
            drop(ready);
            if root {
                if let Poll::Ready(result) = future.as_mut().poll(&mut cx) {
                    return result;
                }
            }
            self.tick();
        }
    }
}

impl Drop for Executor {
    fn drop(&mut self) {
        // An in-flight remote wake may already own the runnable. Wait for
        // its publication rather than destroying a local future remotely.
        for slot in &self.registry.borrow().jobs {
            if let Slot::Started(_, waker) = slot {
                waker.wake_by_ref();
            }
        }
        while self.registry.borrow().active > 0 {
            let mut ready = self.schedule.ready.lock().unwrap();
            while ready.queue.is_empty() {
                ready = self.schedule.available.wait(ready).unwrap();
            }
            let job = ready.queue.pop_front().unwrap();
            drop(ready);
            drop(job);
        }
        // Root wakers and completed handles can outlive the executor.
        self.schedule.ready.lock().unwrap().queue = VecDeque::new();
    }
}
