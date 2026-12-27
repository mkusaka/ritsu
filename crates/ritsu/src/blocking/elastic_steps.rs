// All transitions run under the selected pool's mutex. Taking an entry
// transfers both the job and its permit before the lock is released.
use std::collections::VecDeque;
#[cfg(verus_only)]
use vstd::prelude::*;

#[derive(Clone, Copy)]
#[cfg_attr(verus_only, verus_verify)]
pub(crate) enum Class {
    General,
    File,
    Resolver,
}

// The worker limit and queue capacity travel with the chosen pool slot.
#[inline]
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        class == Class::General ==> out == general,
        class == Class::File ==> out == file,
        class == Class::Resolver ==> out == resolver,
))]
pub(crate) fn route<T: Copy>(class: Class, general: T, file: T, resolver: T) -> T {
    match class {
        Class::General => general,
        Class::File => file,
        Class::Resolver => resolver,
    }
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures out == (queued >= idle && threads < limit),
))]
pub(crate) fn needs_worker(queued: usize, idle: usize, threads: usize, limit: usize) -> bool {
    queued >= idle && threads < limit
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires idle <= threads < usize::MAX,
    ensures out.0 == threads + 1, out.1 == idle + 1,
))]
pub(crate) fn started_counts(threads: usize, idle: usize) -> (usize, usize) {
    (threads + 1, idle + 1)
}

#[cfg_attr(verus_only, verus_spec(out =>
    requires 0 < idle <= threads,
    ensures out.0 + 1 == threads, out.1 + 1 == idle,
))]
pub(crate) fn retired_counts(threads: usize, idle: usize) -> (usize, usize) {
    (threads - 1, idle - 1)
}

#[cfg_attr(verus_only, verus_spec(
    ensures final(queue)@ == old(queue)@.push(job),
))]
pub(crate) fn offer_job<J>(queue: &mut VecDeque<J>, job: J) {
    queue.push_back(job);
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures if old(queue)@.len() > 0 {
        out == Some(old(queue)@[0]) && final(queue)@ == old(queue)@.drop_first()
    } else { out.is_none() && final(queue)@ == old(queue)@ },
))]
pub(crate) fn take_job<J>(queue: &mut VecDeque<J>) -> Option<J> {
    queue.pop_front()
}

#[cfg_attr(verus_only, verus_spec(out =>
    ensures out == (expired && empty),
))]
pub(crate) fn timeout_exit(expired: bool, empty: bool) -> bool {
    expired && empty
}

// An increase can unblock an existing backlog even if no new job arrives.
// Workers still starting count as idle until they take a job.
#[cfg_attr(verus_only, verus_spec(out =>
    ensures
        (out > 0) == (queued > idle && threads < limit),
        out > 0 ==> threads + out <= limit && idle + out <= queued,
        threads + out >= limit || idle + out >= queued,
))]
pub(crate) fn backlog(queued: usize, idle: usize, threads: usize, limit: usize) -> usize {
    queued
        .saturating_sub(idle)
        .min(limit.saturating_sub(threads))
}
