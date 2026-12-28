//! Dynamic sets of futures. Each child has its own waker, so a wake costs
//! one poll of that child instead of a scan over its siblings.
use super::sync::{AtomicBool, Mutex};
use std::{
    collections::{BTreeMap, VecDeque},
    future::{poll_fn, Future},
    num::NonZeroUsize,
    pin::Pin,
    sync::{atomic::Ordering, Arc, Weak},
    task::{Context, Poll, Wake, Waker},
};

/// Identifies one child of a [FutureSet]. Keys increase in insertion order
/// and are never reused within a set.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Key(pub(super) u64);

include!("registry_steps.rs");
macro_rules! registry_items { ($($item:item)*) => { $($item)* }; }
future_registry_steps!(registry_items);
include!("gate_steps.rs");
gate_steps!(registry_items);

#[derive(Default)]
struct Woken {
    children: VecDeque<Arc<Child>>,
    parent: Option<Waker>,
}

impl Drop for Woken {
    fn drop(&mut self) {
        crate::primitives::retire_committed(take_parent(&mut self.parent));
    }
}

/// Children to poll next. No lock is held while user code runs.
#[derive(Default)]
struct ReadyQueue(Mutex<Woken>);

impl ReadyQueue {
    fn register(&self, waker: &Waker) {
        let current = |old: &Waker| old.will_wake(waker);
        if self.0.lock().unwrap().parent.as_ref().is_some_and(current) {
            return;
        }
        let next = waker.clone();
        let old = register_parent(&mut self.0.lock().unwrap().parent, next);
        crate::primitives::retire_observer(old);
    }
    fn pop(&self) -> Option<Arc<Child>> {
        pop_child(&mut self.0.lock().unwrap().children)
    }
    /// Forget entries of children that are gone.
    fn retain<E>(&self, active: &BTreeMap<u64, E>) {
        let mut woken = self.0.lock().unwrap();
        if active.is_empty() {
            woken.children.clear();
        } else {
            woken
                .children
                .retain(|child| registry_live(active, child.key.0));
        }
    }
    fn unpop(&self, child: Arc<Child>) {
        restore_child(&mut self.0.lock().unwrap().children, child);
    }
}

struct Child {
    key: Key,
    // True while the child is in the queue, so at most one entry exists.
    // Stays true after the child left the set, so late wakes do nothing.
    queued: AtomicBool,
    // Weak because the queue owns children. A late wake must not keep an
    // abandoned set alive.
    queue: Weak<ReadyQueue>,
}

impl Wake for Child {
    fn wake(self: Arc<Self>) {
        Self::wake_by_ref(&self);
    }
    fn wake_by_ref(self: &Arc<Self>) {
        // Read-modify-write on both sides. A wake that finds the flag set
        // still publishes its data to the poll that clears the flag.
        if exchange_gate(&self.queued, true) {
            return;
        }
        let Some(queue) = self.queue.upgrade() else {
            return;
        };
        let parent = {
            let mut woken = queue.0.lock().unwrap();
            queue_child(&mut woken.children, self.clone());
            take_parent(&mut woken.parent)
        };
        if let Some(parent) = parent {
            parent.wake();
        }
    }
}

// During a budget yield the parent callback may unwind. The child still
// has its queued bit set, so another wake cannot restore this entry.
struct Probe<'a> {
    queue: &'a ReadyQueue,
    child: Option<Arc<Child>>,
}
impl Drop for Probe<'_> {
    fn drop(&mut self) {
        if let Some(child) = self.child.take() {
            self.queue.unpop(child);
        }
    }
}

// A poll owns an entry outside the registry. If it unwinds, retire
// before the entry's destructor or an escaped waker can notify a later
// parent. A wake which already won the flag follows normal stale cleanup.
struct InPoll<'a, F> {
    owner: &'a mut FutureSet<F>,
    child: Option<&'a Child>,
}

impl<F> Drop for InPoll<'_, F> {
    fn drop(&mut self) {
        if let Some(child) = self.child {
            self.owner.retire(child);
        }
    }
}

// Own one abandoned value at a time. A panic in a sibling destructor
// cannot interrupt the rest of the set or replace a child's poll panic.
pub(crate) struct Member<T>(pub(crate) Option<T>);
impl<T> Member<T> {
    pub(crate) fn release(mut self) -> T {
        self.0.take().unwrap()
    }
}
impl<T> Drop for Member<T> {
    fn drop(&mut self) {
        if let Some(value) = self.0.take() {
            let _ = crate::blocking::isolated(|| drop(value));
        }
    }
}

struct Entry<F> {
    future: Member<Pin<Box<F>>>,
    child: Arc<Child>,
    waker: Waker,
}

/// A changing set of futures that gives out outputs as they complete.
///
/// If several are complete, their order is not specified. But an output that is ready
/// comes before those of all futures that are added later.
///
/// The futures only make progress while [`next`](Self::next) is awaited. A wake costs
/// one poll of the future that was woken, whatever the size of the set. There is no
/// limit, so check [`len`](Self::len) before you add more.
///
/// If a future panics, it is removed, the panic reaches the caller of `next`, and the
/// set can be used further. Dropping the set drops the remaining futures in the order
/// in which they were added.
///
/// ```
/// use ritsu::{future::FutureSet, time::sleep, LocalExecutor};
/// use std::time::Duration;
///
/// let mut waits = FutureSet::new();
/// for ms in [30, 1] {
///     waits.push(async move {
///         sleep(Duration::from_millis(ms)).await;
///         ms
///     });
/// }
/// LocalExecutor::new().run_until(async {
///     assert_eq!(waits.next().await, Some(1));
///     assert_eq!(waits.next().await, Some(30));
///     assert_eq!(waits.next().await, None);
/// });
/// ```
pub struct FutureSet<F> {
    children: BTreeMap<u64, Entry<F>>,
    next: u64,
    queue: Arc<ReadyQueue>,
    // Queue entries of children that already left the set.
    stale: usize,
}

impl<F> Default for FutureSet<F> {
    fn default() -> Self {
        Self {
            children: BTreeMap::new(),
            next: 0,
            stale: 0,
            queue: Arc::default(),
        }
    }
}

impl<F> FutureSet<F> {
    /// Create an empty set.
    pub fn new() -> Self {
        Self::default()
    }
    /// Count unfinished children.
    pub fn len(&self) -> usize {
        self.children.len()
    }
    /// True if no child is unfinished.
    pub fn is_empty(&self) -> bool {
        self.children.is_empty()
    }
    #[cfg(test)]
    pub(super) fn queued(&self) -> usize {
        self.queue.0.lock().unwrap().children.len()
    }
    pub(super) fn first_key(&self) -> Option<Key> {
        self.children.first_key_value().map(|(key, _)| Key(*key))
    }
    /// Add a child without polling it. The set does not wake its task, so
    /// poll the set again after adding work.
    pub fn push(&mut self, future: F) -> Key {
        let key = Key(registry_next(&mut self.next).expect("child key exhausted"));
        let child = Arc::new(Child {
            key,
            queued: AtomicBool::new(true),
            queue: Arc::downgrade(&self.queue),
        });
        let entry = Entry {
            future: Member(Some(Box::pin(future))),
            waker: Waker::from(child.clone()),
            child: child.clone(),
        };
        registry_put(&mut self.children, key.0, entry);
        queue_child(&mut self.queue.0.lock().unwrap().children, child);
        key
    }
    /// Take an unfinished child out of the set. Drop it to cancel it, or
    /// poll it elsewhere. Returns None if it completed or was removed.
    pub fn remove(&mut self, key: Key) -> Option<Pin<Box<F>>> {
        let Entry { future, child, .. } = registry_pull(&mut self.children, key.0)?;
        self.retire(&child);
        Some(future.release())
    }
    /// Stop wakes of a child that left the set. Stale queue entries are
    /// pruned once they outnumber the children, at constant amortized cost.
    fn retire(&mut self, child: &Child) {
        let queued = exchange_gate(&child.queued, true);
        if self.children.is_empty() {
            // A reusable empty set must not keep its previous task alive.
            // Detach before running the waker destructor, including on unwind.
            let old = {
                let mut woken = self.queue.0.lock().unwrap();
                woken.children.clear();
                take_parent(&mut woken.parent)
            };
            self.stale = 0;
            crate::primitives::retire_committed(old);
        } else if queued {
            self.stale += 1;
            if self.stale > self.children.len() {
                self.queue.retain(&self.children);
                self.stale = 0;
            }
        }
    }
}

// The exclusive borrow covers the whole wait. On cancellation no other
// caller can have installed its parent yet. A concurrent publication may
// have taken that registration already, but its ready entry stays queued.
struct ParentWait<'a, S, Q: Fn(&S) -> &ReadyQueue> {
    owner: Option<&'a mut S>,
    queue: Q,
}

impl<S, Q: Fn(&S) -> &ReadyQueue> Drop for ParentWait<'_, S, Q> {
    fn drop(&mut self) {
        if let Some(owner) = self.owner.take() {
            let old = take_parent(&mut (self.queue)(owner).0.lock().unwrap().parent);
            crate::primitives::retire_committed(old);
        }
    }
}

async fn wait_next<S, T>(
    owner: &mut S,
    queue: impl Fn(&S) -> &ReadyQueue,
    poll: impl Fn(&mut S, &mut Context<'_>) -> Poll<T>,
) -> T {
    let mut wait = ParentWait {
        owner: Some(owner),
        queue,
    };
    let result = poll_fn(|cx| poll(wait.owner.as_deref_mut().unwrap(), cx)).await;
    wait.owner = None;
    result
}

impl<F: Future> FutureSet<F> {
    /// Wait for the next completed child. Returns None if the set is empty.
    /// Dropping this future loses no output and cancels no child.
    pub async fn next(&mut self) -> Option<F::Output> {
        wait_next(self, |set| &set.queue, Self::poll_next).await
    }
    /// Like [next](Self::next), with the key returned by [push](Self::push).
    pub async fn next_with_key(&mut self) -> Option<(Key, F::Output)> {
        wait_next(self, |set| &set.queue, Self::poll_next_with_key).await
    }
    /// Poll form of [next](Self::next).
    pub fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Option<F::Output>> {
        self.poll_next_with_key(cx)
            .map(|next| next.map(|(_, output)| output))
    }
    /// Poll form of [next_with_key](Self::next_with_key).
    ///
    /// Each child poll spends one unit of the cooperative budget. Under any
    /// executor, one call polls at most as many children as the set holds.
    pub fn poll_next_with_key(&mut self, cx: &mut Context<'_>) -> Poll<Option<(Key, F::Output)>> {
        if self.is_empty() {
            // A child that panicked can leave an entry behind.
            self.queue.retain(&self.children);
            self.stale = 0;
            return Poll::Ready(None);
        }
        // Register before looking for work so a concurrent wake is seen.
        self.queue.register(cx.waker());
        let mut quota = self.len();
        while let Some(child) = self.queue.pop() {
            if !registry_live(&self.children, child.key.0) {
                self.stale = self.stale.saturating_sub(1);
                continue; // Removed while queued.
            }
            if quota == 0 {
                self.queue.unpop(child);
                cx.waker().wake_by_ref();
                return Poll::Pending;
            }
            let mut probe = Probe {
                queue: &self.queue,
                child: Some(child),
            };
            if crate::coop::poll_checkpoint(cx).is_pending() {
                return Poll::Pending;
            }
            let child = probe.child.take().unwrap();
            drop(probe);
            quota -= 1;
            // Clear the flag first. A wake during the poll queues it again.
            exchange_gate(&child.queued, false);
            // Own the entry during the poll. Unwinding then drops the child.
            let mut entry = registry_pull(&mut self.children, child.key.0).unwrap();
            let mut guard = InPoll {
                owner: self,
                child: Some(&child),
            };
            let polled = {
                let mut cx = Context::from_waker(&entry.waker);
                entry.future.0.as_mut().unwrap().as_mut().poll(&mut cx)
            };
            guard.child = None;
            drop(guard);
            match polled {
                Poll::Pending => {
                    registry_put(&mut self.children, child.key.0, entry);
                }
                Poll::Ready(output) => {
                    // Account for the child first: its destructor may panic
                    // or wake it again. Preserve an ordinary completion
                    // panic and dispose of the displaced output separately.
                    let ready = Member(Some(output));
                    self.retire(&child);
                    drop(entry.future.release());
                    return Poll::Ready(Some((child.key, ready.release())));
                }
            }
        }
        if self.is_empty() {
            Poll::Ready(None)
        } else {
            Poll::Pending
        }
    }
}

impl<F> Extend<F> for FutureSet<F> {
    fn extend<I: IntoIterator<Item = F>>(&mut self, futures: I) {
        for future in futures {
            self.push(future);
        }
    }
}
impl<F> FromIterator<F> for FutureSet<F> {
    fn from_iter<I: IntoIterator<Item = F>>(futures: I) -> Self {
        let mut set = Self::new();
        set.extend(futures);
        set
    }
}

/// A bounded set that yields outputs in insertion order.
///
/// All admitted children run concurrently. The limit covers unfinished
/// children and outputs waiting for an earlier child, so a slow first child
/// eventually stops admission. Dropping the set drops unfinished children in
/// insertion order, then the waiting outputs. A child that panics is removed
/// and later outputs remain available. Dropping abandoned outputs isolates
/// each destructor separately.
pub struct OrderedSet<F: Future> {
    active: FutureSet<F>,
    done: BTreeMap<Key, Member<F::Output>>,
    limit: NonZeroUsize,
}

impl<F: Future> OrderedSet<F> {
    /// Create an empty set that admits at most `limit` futures.
    pub fn new(limit: NonZeroUsize) -> Self {
        Self {
            active: FutureSet::new(),
            done: BTreeMap::new(),
            limit,
        }
    }
    /// Count unfinished children and undelivered outputs.
    pub fn len(&self) -> usize {
        self.active.len() + self.done.len()
    }
    /// True if there is nothing left to deliver.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// True if [try_push](Self::try_push) would reject a future.
    pub fn is_full(&self) -> bool {
        self.len() >= self.limit.get()
    }
    /// Admit a future without polling it, or return it if the set is full.
    pub fn try_push(&mut self, future: F) -> Result<(), F> {
        if self.is_full() {
            return Err(future);
        }
        self.active.push(future);
        Ok(())
    }
    /// Wait for the oldest undelivered output. Returns None if the set is
    /// empty. Dropping this future loses no output and cancels no child.
    pub async fn next(&mut self) -> Option<F::Output> {
        wait_next(self, |set| &set.active.queue, Self::poll_next).await
    }
    /// Poll form of [next](Self::next).
    pub fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Option<F::Output>> {
        loop {
            if let Some(oldest) = self.done.first_entry() {
                if self.active.first_key().is_none_or(|k| *oldest.key() < k) {
                    return Poll::Ready(Some(oldest.remove().release()));
                }
            }
            match self.active.poll_next_with_key(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(None) => return Poll::Ready(None),
                Poll::Ready(Some((key, output))) => {
                    self.done.insert(key, Member(Some(output)));
                }
            }
        }
    }
}
