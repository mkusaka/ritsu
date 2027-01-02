//! Operations under one worker lock. A batch between locks belongs to the caller.
use super::Queued;
use std::collections::{vec_deque::Drain, VecDeque};
#[cfg(verus_only)]
use vstd::{multiset::Multiset, prelude::*, std_specs::iter::IteratorSpec};

/// How often in a row the slot for the latest wake is served first.
#[cfg(feature = "wake-slot")]
#[cfg_attr(verus_only, verus_verify)]
const STREAK: u8 = 3;

#[cfg_attr(verus_only, verus_verify)]
pub(super) struct Queue<T, R> {
    pub(super) movable: VecDeque<T>,
    pub(super) pinned: VecDeque<T>,
    #[cfg(feature = "wake-slot")]
    pub(super) latest: Option<T>,
    #[cfg(feature = "wake-slot")]
    pub(super) streak: u8,
    pub(super) pinned_next: bool,
    /// Every task spawned here that has not ended, wherever it is.
    pub(super) roll: R,
    /// The worker has ended. Nothing can be queued any more.
    pub(super) closed: bool,
}

#[cfg(verus_only)]
verus! {
broadcast use {vstd::multiset::group_multiset_axioms, vstd::seq_lib::lemma_multiset_commutative, vstd::seq_lib::group_to_multiset_ensures};
pub open spec fn one<T>(v:Option<T>) -> Multiset<T> {
    match v { None => Multiset::empty(), Some(t) => Multiset::singleton(t) }
}
impl<T,R> Queue<T,R> {
    #[cfg(feature = "wake-slot")]
    pub closed spec fn slot(&self) -> Option<T> { self.latest }
    #[cfg(not(feature = "wake-slot"))]
    pub closed spec fn slot(&self) -> Option<T> { None }
    pub closed spec fn free(&self) -> Seq<T> { self.movable@ }
    pub closed spec fn fixed(&self) -> Seq<T> { self.pinned@ }
    pub open spec fn bag(&self) -> Multiset<T> {
        self.free().to_multiset().add(self.fixed().to_multiset()).add(one(self.slot()))
    }
    pub open spec fn size(&self) -> int {
        self.free().len() + self.fixed().len() + if self.slot() is Some { 1int } else { 0int }
    }
    pub closed spec fn frame(&self, before:&Self) -> bool {
        self.closed == before.closed && self.roll == before.roll
    }
}
}

#[cfg_attr(verus_only, verus_verify)]
impl<T, R> Queue<T, R> {
    #[cfg_attr(verus_only, verus_spec(out => ensures out.size() == 0,
        out.bag() =~= Multiset::empty(), !out.closed, out.roll == roll))]
    pub(super) fn new(roll: R) -> Self {
        #[cfg(verus_only)]
        proof! { Seq::<T>::empty().to_multiset_ensures(); }
        Self {
            movable: VecDeque::new(),
            pinned: VecDeque::new(),
            #[cfg(feature = "wake-slot")]
            latest: None,
            #[cfg(feature = "wake-slot")]
            streak: 0,
            pinned_next: false,
            roll,
            closed: false,
        }
    }

    #[cfg_attr(verus_only, verus_spec(out => requires self.size() <= usize::MAX, ensures out == self.size()))]
    pub(super) fn len(&self) -> usize {
        self.movable() + self.pinned.len()
    }

    #[cfg_attr(verus_only, verus_spec(out => requires self.size() <= usize::MAX,
        ensures out + self.fixed().len() == self.size()))]
    pub(super) fn movable(&self) -> usize {
        #[cfg(feature = "wake-slot")]
        return self.movable.len() + if self.latest.is_some() { 1 } else { 0 };
        #[cfg(not(feature = "wake-slot"))]
        self.movable.len()
    }

    #[cfg_attr(verus_only, verus_spec(out => ensures
        final(self).frame(old(self)), final(self).closed == old(self).closed,
        final(self).bag().add(one(out)) =~= old(self).bag(),
        out.is_none() == (old(self).size() == 0),
        final(self).size() + (if out is Some { 1int } else { 0int }) == old(self).size()))]
    #[allow(
        clippy::len_zero,
        reason = "vstd specifies VecDeque::len, not is_empty"
    )]
    pub(super) fn pop(&mut self) -> Option<T> {
        #[cfg(feature = "wake-slot")]
        if self.streak < STREAK || self.movable.len() == 0 && self.pinned.len() == 0 {
            if let Some(task) = self.latest.take() {
                self.streak = self.streak.saturating_add(1);
                return Some(task);
            }
        }
        #[cfg(feature = "wake-slot")]
        {
            self.streak = 0;
        }
        let pinned = self.pinned_next;
        self.pinned_next = !pinned;
        if pinned {
            if let Some(task) = pop_front(&mut self.pinned) {
                return Some(task);
            }
        }
        if let Some(task) = pop_front(&mut self.movable) {
            return Some(task);
        }
        if pinned {
            None
        } else {
            pop_front(&mut self.pinned)
        }
    }

    /// Retire a local candidate first. Close only after both sources and all pinned owners are gone.
    #[cfg_attr(verus_only, verus_spec(out => ensures
        final(self).roll == old(self).roll, final(self).closed == out.1,
        out.1 == (local.is_none() && old(self).size() == 0 && live == 0),
        out.0.is_none() == (local.is_none() && old(self).size() == 0),
        local.is_some() ==> out.0 == local && final(self).bag() == old(self).bag(),
        final(self).bag().add(one(out.0)) =~= old(self).bag().add(one(local))))]
    pub(super) fn retire_one(&mut self, local: Option<T>, live: usize) -> (Option<T>, bool) {
        let next = match local {
            Some(task) => Some(task),
            None => self.pop(),
        };
        self.closed = next.is_none() && live == 0;
        (next, self.closed)
    }

    #[cfg_attr(verus_only, verus_spec(out => requires self.size() <= usize::MAX, ensures out <= most))]
    pub(super) fn half(&self, most: usize) -> usize {
        let n = self.movable();
        (n / 2 + n % 2).min(most)
    }

    #[cfg_attr(verus_only, verus_spec(out => ensures
        final(self).frame(old(self)), final(self).fixed() == old(self).fixed(),
        final(self).bag().add(out@.to_multiset()) =~= old(self).bag(),
        final(self).size() + out@.len() == old(self).size(), out@.len() <= count))]
    pub(super) fn take(&mut self, count: usize) -> Vec<T> {
        let mut taken = Vec::new();
        self.take_into(count, &mut taken);
        taken
    }

    #[cfg_attr(verus_only, verus_spec(requires old(taken)@.len() == 0,
        ensures final(self).frame(old(self)), final(self).fixed() == old(self).fixed(),
        final(self).bag().add(final(taken)@.to_multiset()) =~= old(self).bag(),
        final(self).size() + final(taken)@.len() == old(self).size(), final(taken)@.len() <= count))]
    pub(super) fn take_into(&mut self, count: usize, taken: &mut Vec<T>) {
        debug_assert!(taken.is_empty());
        let from_queue = count.min(self.movable.len());
        taken.extend(self.movable.drain(..from_queue));
        #[cfg(verus_only)]
        proof! { assert(old(self).free() =~= taken@ + self.movable@); }
        #[cfg(feature = "wake-slot")]
        if taken.len() < count {
            if let Some(task) = self.latest.take() {
                taken.push(task);
            }
        }
    }

    #[cfg_attr(verus_only, verus_spec(out => ensures out.target() == worker,
        final(self).frame(old(self)), final(self).bag() =~= old(self).bag().insert(task),
        final(self).size() == old(self).size()+1))]
    pub(super) fn enqueue(&mut self, worker: usize, task: T, pinned: bool, woken: bool) -> Queued {
        #[cfg(feature = "wake-slot")]
        if woken && !pinned {
            let displaced = self.latest.take();
            self.latest = Some(task);
            if let Some(before) = displaced {
                self.movable.push_back(before);
            }
            return Queued::at(worker);
        }
        #[cfg(not(feature = "wake-slot"))]
        let _ = woken;
        if pinned {
            self.pinned.push_back(task);
        } else {
            self.movable.push_back(task);
        }
        Queued::at(worker)
    }

    #[cfg_attr(verus_only, verus_spec(out => ensures final(self).frame(old(self)),
        match out {
            Ok(mark) => !old(self).closed && mark.target() == worker && final(self).size() == old(self).size()+1
                && final(self).bag() == old(self).bag().insert(task),
            Err(back) => old(self).closed && *final(self) == *old(self) && back == task,
        }))]
    pub(super) fn give(&mut self, worker: usize, task: T, pinned: bool) -> Result<Queued, T> {
        if self.closed {
            return Err(task);
        }
        Ok(self.enqueue(worker, task, pinned, false))
    }

    #[cfg_attr(verus_only, verus_spec(out => ensures out.target() == worker, final(self).frame(old(self)),
        final(self).free() == old(self).free() + taken@,
        final(self).bag() =~= old(self).bag().add(taken@.to_multiset()),
        final(self).size() == old(self).size()+taken@.len()))]
    pub(super) fn haul(&mut self, worker: usize, taken: Vec<T>) -> Queued {
        self.movable.extend(taken);
        Queued::at(worker)
    }

    #[cfg_attr(verus_only, verus_spec(out => ensures out.target() == worker, final(self).frame(old(self)),
        final(group)@.len() == 0, final(self).bag() =~= old(self).bag().add(old(group)@.to_multiset()),
        final(self).free() == old(self).free() + old(group)@,
        final(self).size() == old(self).size()+old(group)@.len()))]
    pub(super) fn keep(&mut self, worker: usize, group: &mut Vec<T>) -> Queued {
        self.movable.extend(group.drain(..));
        #[cfg(verus_only)]
        proof! { assert(self.movable@ =~= old(self).free() + old(group)@); }
        Queued::at(worker)
    }

    #[cfg_attr(verus_only, verus_spec(out => ensures final(self).frame(old(self)),
        match out {
            Some(mark) => !old(self).closed && mark.target() == worker && final(group)@.len() == 0
                && final(self).bag() == old(self).bag().add(old(group)@.to_multiset())
                && final(self).size() == old(self).size()+old(group)@.len(),
            None => old(self).closed && *final(self) == *old(self) && *final(group) == *old(group),
        }))]
    pub(super) fn hand(&mut self, worker: usize, group: &mut Vec<T>) -> Option<Queued> {
        if self.closed {
            return None;
        }
        Some(self.keep(worker, group))
    }

    #[cfg_attr(verus_only, verus_spec(out => requires kept <= old(self).free().len(),
        ensures final(self).frame(old(self)), out.obeys_prophetic_iter_laws(), out.decrease() is Some,
            final(self).bag().add(out.remaining().to_multiset()) =~= old(self).bag(),
            final(self).free() + out.remaining() == old(self).free()))]
    pub(super) fn drain(&mut self, kept: usize) -> Drain<'_, T> {
        let tail = self.movable.drain(kept..);
        #[cfg(verus_only)]
        proof! {
            let head = old(self).free().take(kept as int);
            assert(old(self).free() =~= head + tail.remaining());
            vstd::seq_lib::lemma_multiset_commutative(head, tail.remaining());
        }
        tail
    }

    #[cfg_attr(verus_only, verus_spec(ensures final(self).frame(old(self)),
        final(self).bag().add(final(group)@.to_multiset()) =~= old(self).bag().add(old(group)@.to_multiset())))]
    pub(super) fn surplus(&mut self, group: &mut Vec<T>, surplus: usize) {
        let kept = self.movable.len().saturating_sub(surplus);
        group.extend(self.drain(kept));
    }

    #[cfg_attr(verus_only, verus_spec(out => ensures out == self.free().len()))]
    pub(super) fn deque_len(&self) -> usize {
        self.movable.len()
    }
}

#[cfg_attr(verus_only, verus_spec(out => ensures
    final(q)@.to_multiset().add(one(out)) =~= old(q)@.to_multiset(), out.is_none() == (old(q)@.len() == 0),
    final(q)@.len() + (if out is Some { 1int } else { 0int }) == old(q)@.len()))]
pub(super) fn pop_front<T>(q: &mut VecDeque<T>) -> Option<T> {
    let task = q.pop_front();
    #[cfg(verus_only)]
    proof! { if task is Some { assert(old(q)@ =~= seq![task->0] + q@); } }
    task
}

#[cfg_attr(verus_only, verus_spec(ensures final(q)@.to_multiset() =~= old(q)@.to_multiset().insert(task)))]
pub(super) fn push_pinned<T>(q: &mut VecDeque<T>, task: T) {
    q.push_back(task);
}

#[cfg(test)]
#[test]
fn a_surplus_moves_the_fifo_suffix_only_to_an_open_queue() {
    let mut donor = Queue::new(());
    let mut receiver = Queue::new(());
    let mut tasks = vec![0];
    donor.pinned.push_back(99);
    donor.movable.extend([1, 2, 3, 4]);
    assert_eq!(donor.deque_len(), 4);
    donor.surplus(&mut tasks, 2);
    assert_eq!(tasks, [0, 3, 4]);
    assert_eq!(donor.movable, [1, 2]);
    assert_eq!(donor.take(8), [1, 2]);
    assert!(donor.movable.is_empty());
    assert_eq!(donor.pinned, [99]);

    assert_eq!(receiver.retire_one(None, 0), (None, true));
    assert!(receiver.hand(0, &mut tasks).is_none());
    assert_eq!(tasks, [0, 3, 4]);
    let mut open = Queue::new(());
    open.movable.push_back(5);
    assert!(open.hand(0, &mut tasks).is_some());
    assert!(tasks.is_empty());
    assert_eq!(open.movable, [5, 0, 3, 4]);
    open.pinned.extend([6, 7]);
    assert_eq!(
        (0..4).map(|_| open.pop().unwrap()).collect::<Vec<_>>(),
        [5, 6, 0, 7]
    );
}
