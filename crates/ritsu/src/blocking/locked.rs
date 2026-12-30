//! The elastic mutex protects all fields together. A starting worker counts
//! as idle; a running worker remains counted until it returns to this lock.
use super::steps::*;
use std::collections::VecDeque;
#[cfg(verus_only)]
use vstd::prelude::*;

#[cfg_attr(verus_only, verus_verify)]
pub(super) struct State<J> {
    pub(super) queue: VecDeque<J>,
    pub(super) idle: usize,
    pub(super) threads: usize,
    pub(super) limit: usize,
    pub(super) started: usize,
}

#[cfg_attr(verus_only, verus_verify)]
pub(super) enum Next<J> {
    Run(J),
    Wait,
    Exit,
}

#[cfg(verus_only)]
verus! {
impl<J> State<J> {
    pub(super) open spec fn valid(&self) -> bool {
        &&& self.limit > 0
        &&& self.idle <= self.threads
        &&& self.queue@.len() > 0 ==> self.threads > 0
    }

    pub(super) open spec fn busy(&self) -> int { self.threads - self.idle }
}
}

#[cfg_attr(verus_only, verus_verify)]
impl<J> State<J> {
    #[cfg_attr(verus_only, verus_spec(out =>
        requires limit > 0,
        ensures out.valid(), out.threads == 0, out.limit == limit, out.queue@.len() == 0,
    ))]
    pub(super) fn new(limit: usize) -> Self {
        Self {
            queue: VecDeque::new(),
            idle: 0,
            threads: 0,
            limit,
            started: 0,
        }
    }

    #[cfg_attr(verus_only, verus_spec(out =>
        requires old(self).valid(), old(self).threads < old(self).limit,
            spawn.requires((old(self).started,)),
        ensures final(self).valid(), final(self).busy() == old(self).busy(),
            final(self).queue@ == old(self).queue@, final(self).limit == old(self).limit,
            final(self).threads == old(self).threads + if out.is_ok() { 1int } else { 0int },
            spawn.ensures((old(self).started,), out),
    ))]
    fn start<E>(&mut self, spawn: impl Fn(usize) -> Result<(), E>) -> Result<(), E> {
        spawn(self.started)?;
        self.started = self.started.wrapping_add(1);
        (self.threads, self.idle) = started_counts(self.threads, self.idle);
        Ok(())
    }

    // Return the whole entry on refusal so neither destructor runs under the lock.
    #[cfg_attr(verus_only, verus_spec(out =>
        requires old(self).valid(), forall|n:usize| #[trigger] spawn.requires((n,)),
        ensures final(self).valid(), final(self).busy() == old(self).busy(),
            final(self).limit == old(self).limit,
            final(self).threads == old(self).threads ||
                (final(self).threads == old(self).threads + 1 && final(self).threads <= old(self).limit),
            match out {
                Err((e,j)) => j == entry && old(self).threads == 0 && final(self).threads == 0
                    && final(self).queue@ == old(self).queue@ && spawn.ensures((old(self).started,), Err(e)),
                Ok(()) => final(self).threads > 0 && final(self).queue@ == old(self).queue@.push(entry),
            },
    ))]
    pub(super) fn admit<E>(
        &mut self,
        entry: J,
        spawn: impl Fn(usize) -> Result<(), E>,
    ) -> Result<(), (E, J)> {
        if needs_worker(self.queue.len(), self.idle, self.threads, self.limit) {
            if let Err(error) = self.start(spawn) {
                if self.threads == 0 {
                    return Err((error, entry));
                }
            }
        }
        offer_job(&mut self.queue, entry);
        Ok(())
    }

    #[cfg_attr(verus_only, verus_spec(out =>
        requires old(self).valid(), old(self).idle > 0,
        ensures final(self).valid(), final(self).limit == old(self).limit,
            match out {
                Next::Run(j) => old(self).queue@.len() > 0 && j == old(self).queue@[0]
                    && final(self).queue@ == old(self).queue@.drop_first()
                    && final(self).threads == old(self).threads && final(self).busy() == old(self).busy() + 1,
                Next::Wait => old(self).queue@.len() == 0 && !expired && old(self).threads <= old(self).limit
                    && final(self).queue@ == old(self).queue@ && final(self).threads == old(self).threads
                    && final(self).idle == old(self).idle && final(self).started == old(self).started,
                Next::Exit => old(self).queue@.len() == 0 && final(self).queue@ == old(self).queue@
                    && (expired || old(self).threads > old(self).limit)
                    && final(self).threads + 1 == old(self).threads && final(self).busy() == old(self).busy(),
            },
    ))]
    #[allow(
        clippy::len_zero,
        reason = "vstd specifies VecDeque::len, not is_empty"
    )]
    pub(super) fn next(&mut self, expired: bool) -> Next<J> {
        if !timeout_exit(expired, self.queue.len() == 0) {
            if let Some(entry) = take_job(&mut self.queue) {
                self.idle -= 1;
                return Next::Run(entry);
            }
            if self.threads <= self.limit {
                return Next::Wait;
            }
        }
        (self.threads, self.idle) = retired_counts(self.threads, self.idle);
        Next::Exit
    }

    #[cfg_attr(verus_only, verus_spec(
        requires old(self).valid(), old(self).busy() > 0,
        ensures final(self).valid(), final(self).busy() + 1 == old(self).busy(),
            final(self).limit == old(self).limit, final(self).threads == old(self).threads,
            final(self).queue@ == old(self).queue@,
    ))]
    pub(super) fn returned(&mut self) {
        self.idle += 1;
    }

    #[cfg_attr(verus_only, verus_spec(
        requires old(self).valid(), limit > 0, forall|n:usize| #[trigger] spawn.requires((n,)),
        ensures final(self).valid(), final(self).limit == limit, final(self).busy() == old(self).busy(),
            final(self).queue@ == old(self).queue@, old(self).threads <= final(self).threads,
            final(self).threads == old(self).threads || final(self).threads <= limit,
            final(self).idle == old(self).idle || final(self).idle <= old(self).queue@.len(),
    ))]
    pub(super) fn resize<E>(
        &mut self,
        limit: usize,
        spawn: impl Fn(usize) -> Result<(), E> + Copy,
    ) {
        self.limit = limit;
        let mut left = backlog(self.queue.len(), self.idle, self.threads, limit);
        #[cfg_attr(verus_only, verus_spec(
            invariant self.valid(), self.limit == limit, self.busy() == old(self).busy(),
                self.queue@ == old(self).queue@, old(self).threads <= self.threads,
                (self.threads == old(self).threads && left == 0) ||
                    (self.threads + left <= limit && self.idle + left <= self.queue@.len()),
                forall|n:usize| #[trigger] spawn.requires((n,)),
            decreases left,
        ))]
        while left > 0 {
            if self.start(spawn).is_err() {
                break;
            }
            left -= 1;
        }
    }
}
