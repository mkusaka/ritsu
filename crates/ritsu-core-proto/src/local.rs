//! Tasks that never leave their worker, for futures that are not `Send`.
//!
//! | Variant | Storage | Unsafe code | Allocations |
//! | --- | --- | --- | --- |
//! | Default | In the task, behind a check of the thread | `task::on_thread` | 1 |
//! | `checked-cells` | A box in a table of the thread. The task holds its number | None | 3 |
use crate::task::JoinError;
use std::{
    future::Future,
    marker::PhantomData,
    pin::Pin,
    rc::Rc,
    task::{Context, Poll},
};

/// A task that stays on its worker. Its handle cannot leave the thread either.
#[must_use = "dropping a task cancels it, use detach to let it run"]
pub struct LocalTask<T> {
    stored: stored::Stored<T>,
    here: PhantomData<Rc<()>>,
}

impl<T> LocalTask<T> {
    /// Let the task run without a handle.
    pub fn detach(self) {
        self.stored.detach();
    }
}

impl<T> Future for LocalTask<T> {
    type Output = Result<T, JoinError>;

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        self.stored.poll(context)
    }
}

/// Start a task that never leaves the current worker. The future need not be `Send`. If
/// the worker is blocked, nobody else can help it.
///
/// # Panics
/// Panics outside of a worker.
pub fn spawn_local<F>(future: F) -> LocalTask<F::Output>
where
    F: Future + 'static,
    F::Output: 'static,
{
    LocalTask {
        stored: stored::start(future),
        here: PhantomData,
    }
}

#[cfg(not(feature = "checked-cells"))]
mod stored {
    use super::*;
    use crate::{
        runtime::start_pinned,
        task::{on_thread::OnThread, Handle},
    };

    pub(super) struct Stored<T>(Handle<OnThread<T>>);

    pub(super) fn start<F>(future: F) -> Stored<F::Output>
    where
        F: Future + 'static,
        F::Output: 'static,
    {
        Stored(start_pinned(OnThread::new(future)))
    }

    impl<T> Stored<T> {
        pub(super) fn detach(self) {
            self.0.detach();
        }

        pub(super) fn poll(&mut self, context: &mut Context<'_>) -> Poll<Result<T, JoinError>> {
            let result = Pin::new(&mut self.0).poll(context);
            result.map(|result| result.map(OnThread::into_inner))
        }
    }
}

#[cfg(feature = "checked-cells")]
mod stored {
    use super::*;
    use crate::{runtime::start_pinned, slab::Slab, task::Handle};
    use std::cell::{Cell, RefCell};

    /// None while the future is polled or after it has ended.
    type Slot = Option<Pin<Box<dyn Future<Output = ()>>>>;

    // Not of a model, because a model needs no switch here. All of its threads share
    // it, and each number belongs to one task.
    std::thread_local! {
        static FUTURES: RefCell<Slab<Slot>> = RefCell::default();
    }

    /// Stands for the future in the task. It can be sent, but its task is pinned.
    struct Number(u32);

    impl Future for Number {
        type Output = ();

        fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<()> {
            // The table is free during the poll, which can start local tasks.
            let future = FUTURES.with_borrow_mut(|all| all.get_mut(self.0).and_then(Option::take));
            let mut future = future.expect("a local task ran on another thread");
            let result = future.as_mut().poll(context);
            if result.is_pending() {
                FUTURES.with_borrow_mut(|all| {
                    if let Some(slot) = all.get_mut(self.0) {
                        *slot = Some(future);
                    }
                });
            }
            result
        }
    }

    impl Drop for Number {
        fn drop(&mut self) {
            // The future is dropped after the table is free again.
            let removed = FUTURES.try_with(|all| all.borrow_mut().remove(self.0));
            drop(removed);
        }
    }

    pub(super) struct Stored<T> {
        handle: Handle<()>,
        output: Rc<Cell<Option<T>>>,
    }

    pub(super) fn start<F>(future: F) -> Stored<F::Output>
    where
        F: Future + 'static,
        F::Output: 'static,
    {
        let output = Rc::new(Cell::new(None));
        let place = output.clone();
        let future: Slot = Some(Box::pin(async move { place.set(Some(future.await)) }));
        let number = FUTURES.with_borrow_mut(|all| all.insert(future));
        Stored {
            handle: start_pinned(Number(number)),
            output,
        }
    }

    impl<T> Stored<T> {
        pub(super) fn detach(self) {
            self.handle.detach();
        }

        pub(super) fn poll(&mut self, context: &mut Context<'_>) -> Poll<Result<T, JoinError>> {
            let result = Pin::new(&mut self.handle).poll(context);
            result.map(|result| result.map(|()| self.output.take().expect("the task has ended")))
        }
    }
}
