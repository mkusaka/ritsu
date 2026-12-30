//! Which queue gets a task whose source has an event.
//!
//! Whoever takes a batch of events places its tasks one after the other. Each goes to the
//! shortest queue, or to the home of its source if that is not much longer. See
//! `docs/task-core-queues.md`.
//!
//! What is known about the others may be out of date. It decides where a task goes, and never
//! whether it runs. `proofs/place.rs` reads this file as it is compiled.
#[cfg(verus_only)]
use super::*;
#[cfg(verus_only)]
use vstd::prelude::*;

/// A queue is too long if it has more than `num / den` times the tasks of the shortest one, and
/// `slack` more.
#[cfg_attr(verus_only, verus_verify)]
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub num: u16,
    pub den: u16,
    pub slack: u16,
}

#[cfg_attr(verus_only, verus_verify)]
impl Limits {
    #[cfg_attr(verus_only, verus_spec(out => ensures out == self.exceeded(length as int, shortest as int)))]
    fn is_too_long(self, length: u32, shortest: u32) -> bool {
        #[cfg(verus_only)]
        proof! { products_fit(self, length, shortest); }
        let (num, den, slack) = (self.num as u64, self.den as u64, self.slack as u64);
        length as u64 * den > num * shortest as u64 + slack * den
    }
}

/// One batch of the worker `me`.
#[cfg_attr(verus_only, verus_verify)]
#[derive(Debug)]
pub struct Batch {
    me: usize,
    /// For a task whose source has a home.
    limits: Limits,
    /// One bit for each worker that slept when the batch began.
    asleep: u64,
    /// One bit for each worker that may get a task that is not at home there.
    candidates: u64,
    /// The first of the shortest queues of the candidates, from `me` upwards.
    shortest: usize,
}

#[cfg(verus_only)]
verus! {
impl Batch {
    pub closed spec fn worker(&self) -> int { self.me as int }
    pub closed spec fn limits(&self) -> Limits { self.limits }
    pub closed spec fn sleeps(&self, w: int) -> bool { bit(self.asleep, w) }
    pub closed spec fn all(&self) -> u64 { self.candidates }
    pub open spec fn may(&self, w: int) -> bool { bit(self.all(), w) }
    pub closed spec fn first(&self) -> int { self.shortest as int }
    pub open spec fn fits(&self, lengths: Seq<u32>) -> bool {
        &&& 0 <= self.worker() < lengths.len() <= 64 && self.may(self.worker())
        &&& is_first(lengths, self.all(), self.worker(), lengths.len() as int, self.first())
    }
}
}

#[cfg_attr(verus_only, verus_verify)]
impl Batch {
    /// `asleep` and `stuck` have a bit for each worker. A stuck one has a long turn. The worker
    /// itself always takes part.
    #[cfg_attr(verus_only, verus_spec(out =>
        requires me < lengths.len() <= 64,
        ensures out.fits(lengths@), out.worker() == me, out.limits() == limits,
            forall|w: int| 0 <= w < 64 ==> #[trigger] out.sleeps(w) == bit(asleep, w),
            forall|w: int| 0 <= w < 64 ==> #[trigger] out.may(w) == (w == me || !bit(asleep, w) && !bit(stuck, w)),
    ))]
    pub fn new(me: usize, limits: Limits, asleep: u64, stuck: u64, lengths: &[u32]) -> Self {
        let candidates = !(asleep | stuck) | (1 << me);
        #[cfg(verus_only)]
        proof! { candidate_bits(asleep, stuck, me as u64); }
        let shortest = shortest(candidates, me, lengths);
        Self {
            me,
            limits,
            asleep,
            candidates,
            shortest,
        }
    }

    /// Move a drained suffix into the groups without an intermediate allocation.
    #[cfg_attr(verus_only, verus_spec(
        requires old(self).fits(old(lengths)@), old(groups).len() == old(lengths).len(),
            tasks.obeys_prophetic_iter_laws(), tasks.decrease() is Some,
            forall|x:&T| #[trigger] home.requires((x,)),
            forall|x:&T,h:Option<usize>| #[trigger] home.ensures((x,),h) && h is Some ==> h->0 < old(lengths).len(),
        ensures final(self).fits(final(lengths)@), final(groups).len() == old(groups).len(),
            contents(final(groups)@) == contents(old(groups)@).add(tasks.remaining().to_multiset()),
    ))]
    pub(crate) fn scatter<T, I: Iterator<Item = T>, F: Fn(&T) -> Option<usize>>(
        &mut self,
        mut tasks: I,
        lengths: &mut [u32],
        groups: &mut [Vec<T>],
        home: F,
    ) {
        #[cfg(verus_only)]
        proof_decl! { let ghost total = contents(groups@).add(tasks.remaining().to_multiset()); }
        #[cfg_attr(verus_only, verus_spec(invariant
            self.fits(lengths@), groups.len() == lengths.len() == old(groups).len(),
            tasks.obeys_prophetic_iter_laws(), tasks.decrease() is Some,
            contents(groups@).add(tasks.remaining().to_multiset()) == total,
            forall|x:&T| #[trigger] home.requires((x,)),
            forall|x:&T,h:Option<usize>| #[trigger] home.ensures((x,),h) && h is Some ==> h->0 < groups.len(),
            ensures tasks.remaining().len() == 0,
            decreases tasks.decrease()->0,
        ))]
        loop {
            #[cfg(verus_only)]
            proof_decl! { let ghost rest = tasks.remaining(); let ghost before = groups@; let ghost b = *self; let ghost sizes = lengths@; }
            let Some(task) = tasks.next() else { break };
            let target = home(&task);
            self.assign(target, lengths, groups, task);
            #[cfg(verus_only)]
            proof! {
                append(before, groups@, chosen(&b, sizes, target), task);
                assert(rest =~= seq![task] + tasks.remaining());
                advance(before, groups@, rest, tasks.remaining(), task);
            }
        }
        #[cfg(verus_only)]
        proof! { finish(groups@,tasks.remaining()); }
    }

    /// Append to exactly one fresh position, even if the length estimate saturates.
    #[cfg_attr(verus_only, verus_spec(
        requires old(self).fits(old(lengths)@), old(groups).len() == old(lengths).len(),
            home is Some ==> home->0 < old(lengths).len(),
        ensures final(self).fits(final(lengths)@), final(self).same(old(self)),
            final(groups).len() == old(groups).len(),
            ({ let i = chosen(old(self), old(lengths)@, home);
                &&& 0 <= i < old(groups).len()
                &&& final(lengths)@ == old(lengths)@.update(i, counted(old(lengths)@[i]))
                &&& final(groups)@[i]@ == old(groups)@[i]@.push(task)
                &&& forall|j: int| 0 <= j < old(groups).len() && j != i ==>
                    #[trigger] final(groups)@[j] == old(groups)@[j]
            }),
    ))]
    pub(crate) fn assign<T>(
        &mut self,
        home: Option<usize>,
        lengths: &mut [u32],
        groups: &mut [Vec<T>],
        task: T,
    ) {
        groups[self.place(home, lengths)].push(task);
    }

    /// Choose the queue for one task and count it there. `home` is the worker of its source.
    /// Without one the shortest queue gets it.
    #[cfg_attr(verus_only, verus_spec(out =>
        requires old(self).fits(old(lengths)@), home is Some ==> home->0 < old(lengths).len(),
        ensures
            final(self).fits(final(lengths)@), final(self).same(old(self)),
            out == chosen(old(self), old(lengths)@, home), out < old(lengths).len(),
            final(self).all() == old(self).all(),
            final(lengths)@ == old(lengths)@.update(out as int, counted(old(lengths)@[out as int])),
    ))]
    pub fn place(&mut self, home: Option<usize>, lengths: &mut [u32]) -> usize {
        let chosen = self.choose(home, lengths);
        lengths[chosen] = lengths[chosen].saturating_add(1);
        // Lengths only grow, so another queue can only be the shortest if this one was.
        if chosen == self.shortest {
            self.shortest = shortest(self.candidates, self.me, lengths);
        }
        chosen
    }

    #[cfg_attr(verus_only, verus_spec(out =>
        requires self.fits(lengths@), home is Some ==> home->0 < lengths.len(),
        ensures out == chosen(self, lengths@, home), out < lengths.len(),
    ))]
    fn choose(&self, home: Option<usize>, lengths: &[u32]) -> usize {
        let Some(home) = home else {
            return self.shortest;
        };
        // Nobody is woken only because a source has its home there.
        let wanted = if has(self.candidates, home) {
            home
        } else if has(self.asleep, home) {
            self.me
        } else {
            return self.shortest;
        };
        if self
            .limits
            .is_too_long(lengths[wanted], lengths[self.shortest])
        {
            self.shortest
        } else {
            wanted
        }
    }
}

#[cfg_attr(verus_only, verus_spec(out => requires worker < 64, ensures out == bit(set, worker as int)))]
fn has(set: u64, worker: usize) -> bool {
    set & (1 << worker) != 0
}

/// The first of the shortest queues, from `me` upwards and then from the start.
#[cfg_attr(verus_only, verus_spec(out =>
    requires me < lengths.len() <= 64, bit(candidates, me as int),
    ensures is_first(lengths@, candidates, me as int, lengths.len() as int, out as int),
))]
fn shortest(candidates: u64, me: usize, lengths: &[u32]) -> usize {
    let mut best = me;
    let mut step = 1;
    #[cfg_attr(verus_only, verus_spec(
        invariant 1 <= step <= lengths.len() <= 64, me < lengths.len(), bit(candidates, me as int),
            is_first(lengths@, candidates, me as int, step as int, best as int),
        decreases lengths.len() - step,
    ))]
    while step < lengths.len() {
        let mut worker = me + step;
        if worker >= lengths.len() {
            worker -= lengths.len();
        }
        if has(candidates, worker) && lengths[worker] < lengths[best] {
            best = worker;
        }
        step += 1;
    }
    best
}
