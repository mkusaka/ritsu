//! hyper 1.x runtime traits: I/O, timer and executor.
use crate::Compat;
use hyper::rt::{Executor, Read, ReadBufCursor, Sleep, Timer, Write};
use ritsu::{
    io::{PollRead, PollWrite},
    runtime::{RemoteTask, Spawner},
};
use std::{
    collections::HashMap,
    fmt,
    future::Future,
    io::{self, IoSlice},
    pin::Pin,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, Weak,
    },
    task::{ready, Context, Poll},
    time::{Duration, Instant},
};

const SCRATCH: usize = 8 * 1024;

impl<T: PollRead + Unpin> Read for Compat<T> {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        mut dst: ReadBufCursor<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        // Filling the cursor directly needs unsafe code. Copy instead, and
        // never read more than fits, so the scratch buffer holds no data
        // between calls.
        this.scratch.resize(SCRATCH, 0);
        let limit = dst.remaining().min(SCRATCH);
        let free = &mut this.scratch[..limit];
        let n = ready!(this.inner.poll_read(&mut this.state, cx, free))?;
        dst.put_slice(&this.scratch[..n]);
        Poll::Ready(Ok(()))
    }
}

impl<T: PollWrite + Unpin> Write for Compat<T> {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        src: &[u8],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        this.inner.poll_write(&mut this.state, cx, src)
    }
    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        src: &[IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let this = self.get_mut();
        this.inner.poll_write_vectored(&mut this.state, cx, src)
    }
    fn is_write_vectored(&self) -> bool {
        true
    }
    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        this.inner.poll_flush(&mut this.state, cx)
    }
    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        this.inner.poll_close_write(&mut this.state, cx)
    }
}

/// hyper timer backed by [ritsu::io::Timer]. It works on any executor and
/// shares Ritsu's process-wide timer thread. Dropping a sleep cancels it.
#[derive(Clone, Copy, Debug, Default)]
pub struct HyperTimer;

struct TimerSleep {
    timer: ritsu::io::Timer,
    // A Ritsu timer is pending again after it fires. hyper may poll a
    // finished sleep more than once.
    fired: bool,
}
impl Future for TimerSleep {
    type Output = ();
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if !self.fired {
            ready!(Pin::new(&mut self.timer).poll(cx));
            self.fired = true;
        }
        Poll::Ready(())
    }
}
impl Sleep for TimerSleep {}

fn sleep(timer: ritsu::io::Timer) -> Pin<Box<dyn Sleep>> {
    Box::pin(TimerSleep {
        timer,
        fired: false,
    })
}

impl Timer for HyperTimer {
    fn sleep(&self, duration: Duration) -> Pin<Box<dyn Sleep>> {
        sleep(ritsu::io::Timer::after(duration))
    }
    fn sleep_until(&self, deadline: Instant) -> Pin<Box<dyn Sleep>> {
        sleep(ritsu::io::Timer::at(deadline))
    }
    fn reset(&self, current: &mut Pin<Box<dyn Sleep>>, deadline: Instant) {
        if let Some(sleep) = current.as_mut().downcast_mut_pin::<TimerSleep>() {
            let sleep = sleep.get_mut();
            sleep.timer.set_at(deadline);
            sleep.fired = false;
        } else {
            *current = self.sleep_until(deadline);
        }
    }
}

/// hyper executor that runs connection tasks on Ritsu workers.
///
/// The executor owns its tasks. Dropping the last clone cancels the ones
/// still running, so keep a clone while connections are served. A task that
/// holds a clone itself, such as an HTTP/2 connection, keeps the executor and
/// its tasks alive until it finishes or the runtime stops. hyper cannot
/// observe a rejected task. If the runtime is full or closed the future is
/// dropped, which closes its connection or stream, and
/// [rejected](Self::rejected) grows by one.
#[derive(Clone)]
pub struct HyperExecutor {
    spawner: Spawner,
    shared: Arc<Shared>,
}

#[derive(Default)]
struct Shared {
    next: AtomicU64,
    rejected: AtomicU64,
    // The handle is missing while the task is being submitted.
    tasks: Mutex<HashMap<u64, Option<RemoteTask<()>>>>,
}

impl fmt::Debug for HyperExecutor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HyperExecutor")
            .field("active", &self.active())
            .field("rejected", &self.rejected())
            .finish()
    }
}

impl HyperExecutor {
    /// Run tasks through this spawner.
    pub fn new(spawner: Spawner) -> Self {
        Self {
            spawner,
            shared: Arc::default(),
        }
    }

    /// Number of tasks that have not finished yet.
    pub fn active(&self) -> usize {
        self.shared.tasks.lock().unwrap().len()
    }

    /// Number of tasks dropped because the runtime did not admit them.
    pub fn rejected(&self) -> u64 {
        self.shared.rejected.load(Ordering::Relaxed)
    }

    // The only use of the spawner. None means that it refused the future.
    fn spawn(&self, future: impl Future<Output = ()> + Send + 'static) -> Option<RemoteTask<()>> {
        self.spawner.spawn(future).ok()
    }
}

impl<F> Executor<F> for HyperExecutor
where
    F: Future + Send + 'static,
    F::Output: Send,
{
    fn execute(&self, future: F) {
        let id = self.shared.next.fetch_add(1, Ordering::Relaxed);
        self.shared.tasks.lock().unwrap().insert(id, None);
        // The task must not own the executor, or it could never be dropped.
        let entry = Entry {
            id,
            shared: Arc::downgrade(&self.shared),
        };
        let task = self.spawn(async move {
            let _entry = entry;
            future.await;
        });
        let Some(task) = task else {
            self.shared.rejected.fetch_add(1, Ordering::Relaxed);
            return;
        };
        // The task may have finished and removed its entry already.
        let mut tasks = self.shared.tasks.lock().unwrap();
        let finished = match tasks.get_mut(&id) {
            Some(slot) => {
                *slot = Some(task);
                None
            }
            None => Some(task),
        };
        drop(tasks);
        drop(finished);
    }
}

/// Removes a task from the table when its future is dropped for any reason.
struct Entry {
    id: u64,
    shared: Weak<Shared>,
}
impl Drop for Entry {
    fn drop(&mut self) {
        if let Some(shared) = self.shared.upgrade() {
            let task = shared.tasks.lock().unwrap().remove(&self.id);
            // Dropping the handle can call a waker. Do it without the lock.
            drop(task);
        }
    }
}
