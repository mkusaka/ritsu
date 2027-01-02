//! Tasks that never leave their worker, for futures that are not `Send`.
//!
//! The future lies in a box in a table of its thread, and the task holds its number. So
//! this needs no unsafe code of ours. The box also takes the output, which makes two
//! allocations for a task.
use crate::moving_core::{
    runtime::start_pinned,
    slab::Slab,
    task::{discard, AbortHandle, Handle, JoinError},
};
use pin_project_lite::pin_project;
use std::{
    any::Any,
    cell::{Cell, RefCell},
    future::Future,
    marker::PhantomData,
    pin::Pin,
    rc::Rc,
    task::{ready, Context, Poll},
};

pin_project! {
    /// A future, and its output once that is there.
    struct Job<F: Future> {
        #[pin]
        future: Option<F>,
        output: Option<F::Output>,
    }
}

trait Run {
    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<()>;
    /// Move the output to an `Option` of its type.
    fn take(self: Pin<&mut Self>, place: &mut dyn Any);
}

impl<F: Future> Run for Job<F>
where
    F::Output: 'static,
{
    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<()> {
        let mut this = self.project();
        let future = this.future.as_mut().as_pin_mut();
        let output = ready!(future.expect("polled after its end").poll(context));
        // First, so that a panic of the destructor does not drop the output while it unwinds.
        *this.output = Some(output);
        // The destructor runs here, on the worker and before the handle is told.
        this.future.set(None);
        Poll::Ready(())
    }

    fn take(self: Pin<&mut Self>, place: &mut dyn Any) {
        let place = place.downcast_mut::<Option<F::Output>>();
        *place.expect("the type of the task") = self.project().output.take();
    }
}

struct Entry {
    /// Never given again on this thread, unlike the number.
    id: u64,
    /// None while it is polled.
    job: Option<Pin<Box<dyn Run>>>,
    ended: bool,
    /// The handle still wants the output.
    wanted: bool,
}

// Not of a model, because a model needs no switch here. All of its threads share the
// table, and each number belongs to one task.
std::thread_local! {
    static JOBS: RefCell<Slab<Entry>> = RefCell::default();
    static LAST_ID: Cell<u64> = const { Cell::new(0) };
}

/// Stands for the future in the task. It can be sent, but its task is pinned.
struct Number(u32);

impl Future for Number {
    type Output = ();

    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<()> {
        // The table is free during the poll, which can start local tasks.
        let job =
            JOBS.with_borrow_mut(|all| all.get_mut(self.0).and_then(|entry| entry.job.take()));
        let mut polled = Polled {
            number: self.0,
            job: Some(job.expect("a local task ran on another thread")),
            ended: false,
        };
        let result = polled.job.as_mut().unwrap().as_mut().poll(context);
        polled.ended = result.is_ready();
        result
    }
}

/// Puts the job back, also after a panic. Then the task destroys it outside of the unwinding,
/// where a second panic does not end the process.
struct Polled {
    number: u32,
    job: Option<Pin<Box<dyn Run>>>,
    ended: bool,
}

impl Drop for Polled {
    fn drop(&mut self) {
        JOBS.with_borrow_mut(|all| {
            if let Some(entry) = all.get_mut(self.number) {
                entry.job = self.job.take();
                entry.ended = self.ended;
            }
        });
    }
}

impl Drop for Number {
    fn drop(&mut self) {
        drop(release(self.0, |entry| !(entry.ended && entry.wanted)));
    }
}

/// Remove an entry if nobody needs it any more. The caller drops it, when the table is free
/// again.
fn release(number: u32, is_over: impl FnOnce(&mut Entry) -> bool) -> Option<Entry> {
    let removed = JOBS.try_with(|all| {
        let mut all = all.borrow_mut();
        match all.get_mut(number).map(is_over) {
            Some(true) => all.remove(number),
            _ => None,
        }
    });
    removed.ok().flatten()
}

/// A task that stays on its worker. Its handle cannot leave the thread either.
#[must_use = "dropping a task cancels it, use detach to let it run"]
pub struct LocalTask<T> {
    handle: Option<Handle<()>>,
    number: u32,
    /// The number belongs to another task once this one was cancelled or has panicked.
    id: u64,
    output: PhantomData<fn() -> T>,
    here: PhantomData<Rc<()>>,
}

/// Start a task that never leaves the current worker. The future need not be `Send`. If
/// the worker is blocked, nobody else can help it.
///
/// # Panics
/// Panics outside of a worker.
#[cfg_attr(feature = "runtime-debug", track_caller)]
pub fn spawn_local<F>(future: F) -> LocalTask<F::Output>
where
    F: Future + 'static,
    F::Output: 'static,
{
    let job = Box::pin(Job {
        future: Some(future),
        output: None,
    });
    let id = LAST_ID.get() + 1;
    LAST_ID.set(id);
    let entry = Entry {
        id,
        job: Some(job),
        ended: false,
        wanted: true,
    };
    let number = JOBS.with_borrow_mut(|all| all.insert(entry));
    LocalTask {
        handle: Some(start_pinned(Number(number))),
        number,
        id,
        output: PhantomData,
        here: PhantomData,
    }
}

impl<T> LocalTask<T> {
    /// Let the task run without a handle.
    pub fn detach(mut self) {
        if let Some(handle) = self.handle.take() {
            self.forget();
            handle.detach();
        }
    }

    /// See [`Handle::abort`].
    pub fn abort(&self) {
        if let Some(handle) = &self.handle {
            handle.abort();
        }
    }

    /// See [`Handle::abort_handle`]. It can go to other threads. The future is still destroyed
    /// on the worker of the task.
    pub fn abort_handle(&self) -> AbortHandle {
        match &self.handle {
            Some(handle) => handle.abort_handle(),
            None => AbortHandle::of_nothing(),
        }
    }

    /// As for every output that nobody takes, a panic of its destructor is reported and stays here.
    fn forget(&self) {
        discard(release(self.number, |entry| {
            if entry.id != self.id {
                return false;
            }
            entry.wanted = false;
            entry.ended
        }));
    }
}

impl<T: 'static> Future for LocalTask<T> {
    type Output = Result<T, JoinError>;

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        let handle = self
            .handle
            .as_mut()
            .expect("a handle was polled after its end");
        let result = ready!(Pin::new(handle).poll(context));
        self.handle = None;
        Poll::Ready(result.map(|()| {
            let mut output = None::<T>;
            let entry = JOBS.with_borrow_mut(|all| all.remove(self.number));
            let mut job = entry
                .and_then(|entry| entry.job)
                .expect("the task has ended");
            job.as_mut().take(&mut output);
            output.expect("the task has ended")
        }))
    }
}

impl<T> Drop for LocalTask<T> {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            self.forget();
            drop(handle);
        }
    }
}
