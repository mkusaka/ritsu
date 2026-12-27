//! Process-wide counters and optional per-future tracing.
//!
//! Available with the `diagnostics` feature. Counters are relaxed
//! observations, never synchronization signals. Read them after joining
//! workers for stable totals. Concurrent snapshots can mix instants.
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

include!("diagnostic_steps.rs");
macro_rules! diagnostic_items { ($($item:item)*) => { $($item)* }; }
poll_event_steps!(diagnostic_items);

pub(crate) static POLLS: AtomicUsize = AtomicUsize::new(0);
pub(crate) static BUDGET_YIELDS: AtomicUsize = AtomicUsize::new(0);
pub(crate) static EXPLICIT_YIELDS: AtomicUsize = AtomicUsize::new(0);
#[cfg(target_has_atomic = "64")]
pub(crate) static TICKET_POSTS: AtomicUsize = AtomicUsize::new(0);
#[cfg(target_has_atomic = "64")]
pub(crate) static SIGNAL_REUSES: AtomicUsize = AtomicUsize::new(0);
#[cfg(target_has_atomic = "64")]
pub(crate) static TICKET_RETIREMENTS: AtomicUsize = AtomicUsize::new(0);

/// Process totals, wrapping at the platform's pointer width.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Snapshot {
    /// Entries to cooperative poll scopes, including driver and root polls.
    pub polls: usize,
    /// Checkpoints that exhausted the available budget and yielded.
    pub budget_yields: usize,
    /// Explicit yields requested by polling `coop::yield_now`.
    pub explicit_yields: usize,
    /// Successfully published tickets, including initial schedules.
    #[cfg(target_has_atomic = "64")]
    pub ticket_posts: usize,
    /// Previously retired wake signals reused by ticket slots.
    #[cfg(target_has_atomic = "64")]
    pub signal_reuses: usize,
    /// Jobs retired by a ticket dispatch, excluding teardown of idle jobs.
    #[cfg(target_has_atomic = "64")]
    pub ticket_retirements: usize,
}

/// Sample the counters without resetting the totals seen by other readers.
pub fn snapshot() -> Snapshot {
    Snapshot {
        polls: POLLS.load(Relaxed),
        budget_yields: BUDGET_YIELDS.load(Relaxed),
        explicit_yields: EXPLICIT_YIELDS.load(Relaxed),
        #[cfg(target_has_atomic = "64")]
        ticket_posts: TICKET_POSTS.load(Relaxed),
        #[cfg(target_has_atomic = "64")]
        signal_reuses: SIGNAL_REUSES.load(Relaxed),
        #[cfg(target_has_atomic = "64")]
        ticket_retirements: TICKET_RETIREMENTS.load(Relaxed),
    }
}

use std::{
    cell::RefCell,
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll},
};

/// The execution stage of a named future.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// About to call the wrapped future's poll method.
    Poll,
    /// The wrapped poll returned Pending.
    Pending,
    /// The wrapped poll produced its output.
    Ready,
    /// Dropped before Ready, including cancellation or rejected admission.
    Abandoned,
}

/// Trace one future without installing global callbacks.
///
/// The hook runs synchronously on the polling or dropping thread. Keep it
/// brief. A [shutdown](crate::Runtime::shutdown_timeout) that gives up on a
/// worker reports the name. An unwinding hook is disconnected. Abandonment is skipped during
/// unwinding. Ready describes the poll result before cleanup and publication.
///
/// ```
/// use ritsu::{diagnostics::{instrument, Event}, LocalExecutor};
/// let mut events = Vec::new();
/// let job = instrument("lookup", async { 7 }, |name, event| events.push((name, event)));
/// assert_eq!(LocalExecutor::new().run_until(job), 7);
/// assert_eq!(events, [("lookup", Event::Poll), ("lookup", Event::Ready)]);
/// ```
pub fn instrument<F: Future>(
    name: &'static str,
    future: F,
    hook: impl FnMut(&'static str, Event),
) -> impl Future<Output = F::Output> {
    Traced {
        observation: Observation {
            name,
            hook: Some(hook),
            ready: false,
        },
        future,
        label: PopLabel,
    }
}

/// Names of the instrumented futures being polled or destroyed by one
/// thread, innermost last. Another thread may read them.
pub(crate) type Labels = Mutex<Vec<&'static str>>;

thread_local! {
    static LABELS: RefCell<Option<Arc<Labels>>> = const { RefCell::new(None) };
}

/// Publish the names seen on this thread from now on.
pub(crate) fn label_thread(labels: Arc<Labels>) {
    LABELS.set(Some(labels));
}

fn with_labels(change: impl FnOnce(&mut Vec<&'static str>)) {
    let _ = LABELS.try_with(|labels| {
        if let Some(labels) = &*labels.borrow() {
            change(&mut labels.lock().unwrap());
        }
    });
}

fn push_label(name: &'static str) {
    with_labels(|labels| labels.push(name));
}

struct PopLabel;
impl Drop for PopLabel {
    fn drop(&mut self) {
        with_labels(|labels| {
            labels.pop();
        });
    }
}

struct Observation<H: FnMut(&'static str, Event)> {
    name: &'static str,
    hook: Option<H>,
    ready: bool,
}

impl<H: FnMut(&'static str, Event)> Observation<H> {
    fn emit(&mut self, event: Event) {
        if let Some(hook) = &mut self.hook {
            if crate::blocking::isolated(|| hook(self.name, event)).is_err() {
                self.disconnect();
            }
        }
    }
    fn disconnect(&mut self) {
        if let Some(hook) = self.hook.take() {
            let _ = crate::blocking::isolated(|| drop(hook));
        }
    }
}

impl<H: FnMut(&'static str, Event)> Drop for Observation<H> {
    fn drop(&mut self) {
        push_label(self.name);
        if !self.ready && !std::thread::panicking() {
            self.emit(Event::Abandoned);
        }
        self.disconnect();
    }
}

pin_project_lite::pin_project! {
    struct Traced<F, H> where H: FnMut(&'static str, Event) {
        observation: Observation<H>,
        #[pin]
        future: F,
        // Dropped last. Removes the name pushed by dropping observation.
        label: PopLabel,
    }
}

impl<F: Future, H: FnMut(&'static str, Event)> Future for Traced<F, H> {
    type Output = F::Output;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let this = self.project();
        push_label(this.observation.name);
        let _label = PopLabel;
        this.observation.emit(Event::Poll);
        let result = this.future.poll(cx);
        this.observation.ready = result.is_ready();
        this.observation.emit(if result.is_ready() {
            Event::Ready
        } else {
            Event::Pending
        });
        result
    }
}
