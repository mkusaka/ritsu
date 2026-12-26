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

struct Live {
    waker: Waker,
    cancelled: bool,
}

#[derive(Default)]
struct Registry {
    jobs: Vec<Option<Live>>,
    free: Vec<usize>,
    active: usize,
}

// Captured before the first poll, including for never-started tasks.
struct Lease(Rc<RefCell<Registry>>, usize);

impl Drop for Lease {
    fn drop(&mut self) {
        let mut registry = self.0.borrow_mut();
        let job = registry.jobs[self.1].take();
        registry.free.push(self.1);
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
    identity: Waker,
}

impl<T> Task<T> {
    pub fn abort(&self) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        let mut registry = owner.borrow_mut();
        if let Some(job) = &mut registry.jobs[self.index] {
            if self.identity.will_wake(&job.waker) && !job.cancelled {
                job.cancelled = true;
                drop(registry);
                self.identity.wake_by_ref();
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
        ex.schedule.ready.lock().unwrap().queue.reserve(n);
        ex.registry.borrow_mut().jobs.reserve(n);
        ex.registry.borrow_mut().free.reserve(n);
        ex
    }

    pub fn spawn_local<T: 'static>(&self, future: impl Future<Output = T> + 'static) -> Task<T> {
        let mut registry = self.registry.borrow_mut();
        let index = registry.free.pop().unwrap_or_else(|| {
            registry.jobs.push(None);
            registry.jobs.len() - 1
        });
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
        let identity = runnable.waker();
        self.registry.borrow_mut().jobs[index] = Some(Live {
            waker: identity.clone(),
            cancelled: false,
        });
        self.schedule.push(runnable);
        Task {
            inner: handle.fallible(),
            owner: Rc::downgrade(&self.registry),
            index,
            identity,
        }
    }

    pub fn tick(&self) -> bool {
        let next = self.schedule.ready.lock().unwrap().queue.pop_front();
        let Some(job) = next else { return false };
        let cancelled = self.registry.borrow().jobs[*job.metadata()]
            .as_ref()
            .is_none_or(|entry| entry.cancelled);
        if !cancelled {
            job.run();
        }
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
        waker.wake_by_ref();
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
        for job in self.registry.borrow().jobs.iter().flatten() {
            job.waker.wake_by_ref();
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
