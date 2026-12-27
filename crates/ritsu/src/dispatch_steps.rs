//! Queue and slot operations of a local executor.
//!
//! The caller holds the queue lock and has checked that the task in a slot is the
//! one it dequeued.
use super::{choose, Effect, Turn};
use std::collections::VecDeque;
#[cfg(verus_only)]
use vstd::prelude::*;

/// Queue a task that was woken.
#[cfg_attr(verus_only, verus_spec(ensures final(tasks)@ == old(tasks)@.push(signal)))]
pub fn enqueue_task<T>(tasks: &mut VecDeque<T>, signal: T) {
    tasks.push_back(signal);
}

/// Decide on the next action and dequeue the oldest task if that is one.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        (out.0 == Turn::Root) <==> root,
        (out.0 == Turn::Task) <==> (!root && old(tasks)@.len() > 0),
        out.0 == Turn::Task ==> {
            &&& out.1 == Some(old(tasks)@[0])
            &&& final(tasks)@ == old(tasks)@.subrange(1, old(tasks)@.len() as int)
        },
        out.0 != Turn::Task ==> out.1 == None::<T> && final(tasks)@ == old(tasks)@,
))]
pub fn next_turn<T>(root: bool, tasks: &mut VecDeque<T>) -> (Turn, Option<T>) {
    let turn = self::choose(root, !matches!(tasks.len(), 0));
    let signal = match turn {
        Turn::Task => tasks.pop_front(),
        _ => None,
    };
    (turn, signal)
}

/// Take the future out of its slot for polling, unless the slot was reused.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        same ==> out == *old(slot) && *final(slot) == None::<T>,
        !same ==> out == None::<T> && *final(slot) == *old(slot),
))]
pub fn take_job<T>(slot: &mut Option<T>, same: bool) -> Option<T> {
    if same {
        slot.take()
    } else {
        None
    }
}

/// Put a future back after it returned Pending, or give it back for destruction.
#[cfg_attr(verus_only, verus_spec(out =>
    requires
        *old(slot) == None::<T>,
    ensures
        effect == Effect::Drop ==> out == Some(job) && *final(slot) == None::<T>,
        effect != Effect::Drop ==> out == None::<T> && *final(slot) == Some(job),
))]
pub fn finish_pending<T>(slot: &mut Option<T>, job: T, effect: Effect) -> Option<T> {
    match effect {
        Effect::Drop => Some(job),
        _ => {
            *slot = Some(job);
            None
        }
    }
}

/// Make a slot available again once it is empty.
#[cfg_attr(verus_only, verus_spec(
    ensures
        *slot == None::<T> ==> final(free)@ == old(free)@.push(id),
        *slot != None::<T> ==> final(free)@ == old(free)@,
))]
pub fn release_index<T>(slot: &Option<T>, free: &mut Vec<usize>, id: usize) {
    if slot.is_none() {
        free.push(id);
    }
}

/// Reuse the last free index, or append one empty slot.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        old(free)@.len() == 0 ==> {
            &&& final(slots)@ == old(slots)@.push(None::<T>)
            &&& final(free)@ == old(free)@
            &&& out == old(slots)@.len()
        },
        old(free)@.len() > 0 ==> {
            &&& final(slots)@ == old(slots)@
            &&& final(free)@ == old(free)@.drop_last()
            &&& out == old(free)@.last()
        },
))]
pub fn reserve_index<T>(slots: &mut Vec<Option<T>>, free: &mut Vec<usize>) -> usize {
    match free.pop() {
        Some(id) => id,
        None => {
            slots.push(None);
            slots.len() - 1
        }
    }
}

/// Install a newly admitted job in its reserved slot.
#[cfg_attr(verus_only, verus_spec(
    requires *old(slot) == None::<T>,
    ensures *final(slot) == Some(resident),
))]
pub fn install_job<T>(slot: &mut Option<T>, resident: T) {
    *slot = Some(resident);
}
