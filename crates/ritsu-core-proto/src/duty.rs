//! Who sleeps, who is woken for a task, and who looks after a worker with a long turn.
//!
//! **No wake is lost.** That follows from the order of two steps on each side, with the lock
//! of a queue in between:
//!
//! | A worker that goes to sleep | A thread that queues a task |
//! | --- | --- |
//! | sets its bit | adds the task under the lock |
//! | looks into the queue under the lock | takes the bit, and wakes the worker if it was set, see [`Duty::tell`] |
//!
//! Whoever has the lock second sees what the other did before it.
//!
//! **While a worker is awake, at least one sleeper has a limit, or somebody is about to give
//! one a limit:**
//!
//! 1. One sleeper is the watcher. It looks at the others whenever its limit ends and keeps
//!    that duty until it finds work. All others sleep without a limit.
//! 2. Without a watcher a sleeper has a limit. If nothing came until then, it becomes the
//!    watcher, unless somebody else has.
//! 3. Whoever leaves its sleep and finds that nobody has a limit wakes a sleeper, which
//!    starts at 2. That includes a worker that was woken for this and found work.
//! 4. The watcher needs no limit while all sleep. The first one to leave wakes it.
//!
//! Each number or bit is written before the other side is read, so that one of two workers
//! in a race sees the other. `proofs/watch.rs` proves the claim for any number of workers.
//! It reads this file as it is compiled. A step in a wrong order does not verify.
use super::marks::{Busy, Marks, Me, Queued, Wake};
#[cfg(verus_only)]
use super::*;
#[cfg(verus_only)]
use vstd::prelude::*;

/// What a worker does between the steps.
#[cfg_attr(verus_only, verus_verify)]
pub(crate) trait Sleeper {
    /// Look once after the bit is set. Returns whether there is a reason not to sleep.
    #[cfg_attr(verus_only, verus_spec(out =>
        requires old(me).pc() is Entering, old(me).seen().bit,
        ensures final(me).went(old(me), if out { Pc::Exit1 } else { Pc::Entering }), !out ==> final(me).is_ready(),
    ))]
    fn look(&mut self, me: &mut Me) -> bool;
    /// Sleep without a limit, until somebody wakes this worker or an event comes.
    #[cfg_attr(verus_only, verus_spec(
        requires old(me).may_sleep(), old(me).is_ready(),
        ensures final(me).went(old(me), old(me).after_sleep()),
    ))]
    fn sleep(&mut self, me: &mut Me);
    /// Sleep until the next look at the others is due, and take it. Returns whether there
    /// is a reason to leave.
    #[cfg_attr(verus_only, verus_spec(out =>
        requires old(me).pc() is Limited || old(me).pc() is Watch, old(me).is_ready(),
        ensures final(me).went(old(me), old(me).pc()), !out ==> final(me).is_ready(),
    ))]
    fn sleep_and_look(&mut self, me: &mut Me) -> bool;
    /// Whether there is one after a sleep. Being woken to look is none.
    #[cfg_attr(verus_only, verus_spec(out =>
        requires old(me).pc() is Woken || old(me).pc() is Watch,
        ensures final(me).went(old(me), if out && old(me).pc() is Woken { Pc::Exit1 } else { old(me).pc() }), !out ==> final(me).is_ready(),
    ))]
    fn is_over(&mut self, me: &mut Me) -> bool;
    /// Wake the watcher that rests.
    #[cfg_attr(verus_only, verus_spec(
        requires old(me).pc() == Pc::Poke(resting as nat),
        ensures final(me).moved(old(me), Pc::Exit3),
    ))]
    fn end_rest(&mut self, me: &mut Me, resting: usize);
    /// Wake a sleeper so that it takes a limit.
    #[cfg_attr(verus_only, verus_spec(
        requires old(me).pc() == Pc::Wake(sleeper as nat),
        ensures final(me).moved(old(me), Pc::Awake),
    ))]
    fn relieve(&mut self, me: &mut Me, sleeper: usize);
}

/// One bit for each worker.
#[cfg_attr(verus_only, verus_verify)]
const MOST: usize = 64;

#[cfg_attr(verus_only, verus_verify)]
pub(crate) struct Duty {
    all: u64,
    /// Somebody looks after long turns. Off in tests that have to find a lost wake.
    watched: bool,
    marks: Marks,
}

#[cfg(verus_only)]
verus! {
impl Duty {
    pub closed spec fn is_sound(&self) -> bool {
        &&& self.marks.is_sound()
        &&& self.watched == self.marks.watched()
        &&& forall|w: nat| #[trigger] bit(self.all, w) <==> w < self.marks.workers()
    }
    pub closed spec fn has(&self, me: &Me) -> bool { self.is_sound() && self.marks.has(me) }
    pub closed spec fn workers(&self) -> nat { self.marks.workers() }
    // Outside of the rules. Without a watcher the last step is not taken.
    pub closed spec fn is_awake(&self, me: &Me) -> bool { (me.pc() is Awake || me.pc() is Exit3 && !self.watched) && me.seen() == unseen() }
    pub closed spec fn must_tell(&self, queued: &Queued) -> bool { self.marks.is_owed(queued.worker, queued.debt@, Owed::Tell(queued.worker as nat)) }
    pub closed spec fn must_wake(&self, wake: &Wake) -> bool { self.marks.is_owed(wake.worker, wake.debt@, Owed::Wake(wake.worker as nat)) }
}
}

#[cfg_attr(verus_only, verus_verify)]
impl Duty {
    /// Also returns the place of each worker in the rules.
    #[cfg_attr(verus_only, verus_spec(out =>
        requires 1 <= workers <= 64,
        ensures
            out.0.is_sound(), out.0.workers() == workers, out.1.len() == workers,
            forall|w: int| 0 <= w < workers ==> #[trigger] out.1[w].worker() == w && out.0.has(&out.1[w]) && out.0.is_awake(&out.1[w]),
    ))]
    pub(crate) fn new(workers: usize, watched: bool) -> (Self, Vec<Me>) {
        assert!((1..=MOST).contains(&workers), "1 to {MOST} workers");
        #[cfg(verus_only)]
        proof_with! { Ghost(watched) }
        let (marks, places) = Marks::new(workers);
        let all = u64::MAX >> (MOST - workers);
        #[cfg(verus_only)]
        proof! { all_bits(workers); }
        (
            Self {
                all,
                watched,
                marks,
            },
            places,
        )
    }

    /// Sleep until there may be something to do.
    #[cfg_attr(verus_only, verus_spec(
        requires self.has(old(me)), self.is_awake(old(me)),
        ensures self.has(final(me)), self.is_awake(final(me)),
    ))]
    pub(crate) fn sleep<S: Sleeper>(&self, me: &mut Me, sleeper: &mut S) {
        self.enter(me);
        // Everything queued before the bit was visible is seen here.
        if !sleeper.look(me) {
            if self.watched {
                self.watch(me, sleeper);
            } else {
                sleeper.sleep(me);
            }
        }
        // Also after finding work at once.
        self.leave(me, sleeper);
    }

    /// The same for a worker that ends. It waits for its own tasks only, and nobody watches.
    #[cfg_attr(verus_only, verus_spec(
        requires self.has(old(me)), self.is_awake(old(me)),
        ensures self.has(final(me)), self.is_awake(final(me)),
    ))]
    pub(crate) fn sleep_at_end<S: Sleeper>(&self, me: &mut Me, sleeper: &mut S) {
        self.enter(me);
        if !sleeper.look(me) {
            sleeper.sleep(me);
        }
        self.leave(me, sleeper);
    }

    /// From now on whoever queues a task wakes this worker.
    #[cfg_attr(verus_only, verus_spec(
        requires self.has(old(me)), self.is_awake(old(me)),
        ensures self.has(final(me)), final(me).pc() is Entering, final(me).seen().bit,
    ))]
    fn enter(&self, me: &mut Me) {
        self.marks.set_asleep(me);
        self.marks.found(me);
    }

    /// Sleep until there is a reason to leave, as the watcher or while another one watches.
    #[cfg_attr(verus_only, verifier::exec_allows_no_decreases_clause)]
    #[cfg_attr(verus_only, verus_spec(
        requires self.has(old(me)), old(me).pc() is Entering, old(me).is_ready(), self.watched,
        ensures self.has(final(me)), final(me).pc() is Exit1,
    ))]
    fn watch<S: Sleeper>(&self, me: &mut Me, sleeper: &mut S) {
        #[cfg_attr(verus_only, verus_spec(invariant self.has(me), self.watched, me.pc() is Entering || me.pc() is Woken, me.is_ready()))]
        while !self.sleep_deep(me, sleeper) {
            self.marks.count(me);
            if self.sleep_limited(me, sleeper) {
                return;
            }
        }
    }

    /// Sleep without a limit as long as somebody watches. Returns whether to leave.
    #[cfg_attr(verus_only, verifier::exec_allows_no_decreases_clause)]
    #[cfg_attr(verus_only, verus_spec(out =>
        requires self.has(old(me)), old(me).pc() is Entering || old(me).pc() is Woken, old(me).is_ready(), self.watched,
        ensures self.has(final(me)), if out { final(me).pc() is Exit1 } else { final(me).pc() is Entering || final(me).pc() is Woken }, !out ==> final(me).is_ready(),
    ))]
    fn sleep_deep<S: Sleeper>(&self, me: &mut Me, sleeper: &mut S) -> bool {
        // Neither counted nor the watcher here.
        #[cfg_attr(verus_only, verus_spec(invariant self.has(me), self.watched, me.pc() is Entering || me.pc() is Woken, me.is_ready()))]
        while self.marks.is_watched(me) {
            self.marks.set_deep(me);
            // A watcher that leaves clears its number and then looks at the bits.
            let watched = self.marks.is_watched(me);
            if watched {
                sleeper.sleep(me);
            }
            self.marks.clear_deep(me);
            if watched && sleeper.is_over(me) {
                return true;
            }
        }
        false
    }

    /// Sleep with a limit, which is counted already. Returns false after a sleep without
    /// one, if there is no reason to leave.
    #[cfg_attr(verus_only, verifier::exec_allows_no_decreases_clause)]
    #[cfg_attr(verus_only, verus_spec(out =>
        requires self.has(old(me)), old(me).pc() is Limited, old(me).is_ready(), self.watched,
        ensures self.has(final(me)), if out { final(me).pc() is Exit1 } else { final(me).pc() is Woken }, !out ==> final(me).is_ready(),
    ))]
    fn sleep_limited<S: Sleeper>(&self, me: &mut Me, sleeper: &mut S) -> bool {
        #[cfg_attr(verus_only, verus_spec(invariant self.has(me), self.watched, me.pc() is Limited, me.is_ready()))]
        loop {
            if sleeper.sleep_and_look(me) {
                self.marks.uncount(me);
                return true;
            }
            if self.marks.try_watch(me) {
                self.keep_watch(me, sleeper);
                self.marks.end_watch(me);
                self.marks.uncount(me);
                return true;
            }
            self.marks.set_deep(me);
            let left = self.leave_unless_last(me);
            if left {
                sleeper.sleep(me);
            }
            self.marks.clear_deep(me);
            if left {
                return sleeper.is_over(me);
            }
        }
    }

    /// Be the watcher until there is a reason to leave.
    #[cfg_attr(verus_only, verifier::exec_allows_no_decreases_clause)]
    #[cfg_attr(verus_only, verus_spec(
        requires self.has(old(me)), old(me).pc() is Watch, old(me).is_ready(),
        ensures self.has(final(me)), final(me).pc() is Watch,
    ))]
    fn keep_watch<S: Sleeper>(&self, me: &mut Me, sleeper: &mut S) {
        // Two looks in a row, so that rare requests do not wake the watcher each time.
        let mut quiet = false;
        #[cfg_attr(verus_only, verus_spec(invariant self.has(me), me.pc() is Watch, me.is_ready()))]
        loop {
            let before = quiet;
            quiet = self.marks.are_asleep(self.all, me);
            if before && quiet {
                self.marks.set_resting(me);
                // Whoever wakes up after this look sees that we rest.
                if self.marks.are_asleep(self.all, me) {
                    sleeper.sleep(me);
                }
                self.marks.clear_resting(me);
                quiet = false;
                if sleeper.is_over(me) {
                    return;
                }
            }
            if sleeper.sleep_and_look(me) {
                return;
            }
        }
    }

    /// Give up the limit unless nobody else has one. This has to be one step: if the count
    /// were too low for a moment, two sleepers could both take themselves for the last.
    #[cfg_attr(verus_only, verifier::exec_allows_no_decreases_clause)]
    #[cfg_attr(verus_only, verus_spec(out =>
        requires self.has(old(me)), old(me).pc() is DeepSet,
        ensures self.has(final(me)), final(me).pc() == if out { Pc::Deep } else { Pc::DeepSet }, final(me).seen() == old(me).seen(),
    ))]
    fn leave_unless_last(&self, me: &mut Me) -> bool {
        let mut seen = self.marks.counted(me);
        #[cfg_attr(verus_only, verus_spec(invariant self.has(me), me.pc() is DeepSet, me.seen() == old(me).seen()))]
        while seen > 1 {
            match self.marks.try_uncount(seen, me) {
                Ok(_) => return true,
                Err(now) => seen = now,
            }
        }
        false
    }

    /// The worker sleeps no more. It hands on what the others need.
    #[cfg_attr(verus_only, verus_spec(
        requires self.has(old(me)), old(me).pc() is Exit1,
        ensures self.has(final(me)), self.is_awake(final(me)),
    ))]
    fn leave<S: Sleeper>(&self, me: &mut Me, sleeper: &mut S) {
        self.marks.clear_asleep(me);
        if self.marks.is_resting(me) {
            if let Some(resting) = self.marks.take_resting(me) {
                sleeper.end_rest(me, resting);
            }
        }
        if self.watched && self.marks.counted(me) == 0 {
            let deep = self.marks.deep(me);
            if deep != 0 {
                sleeper.relieve(me, deep.trailing_zeros() as usize);
            }
        }
    }

    /// Tell a worker about a task that somebody else added to its queue. If it sleeps, the
    /// caller has to wake it.
    #[cfg_attr(verus_only, verus_spec(out =>
        requires self.is_sound(), self.must_tell(&queued),
        ensures out is Ok ==> self.must_wake(&out->Ok_0) && out->Ok_0.worker == queued.worker,
    ))]
    pub(crate) fn tell(&self, queued: Queued) -> Result<Wake, Busy> {
        self.marks.tell(queued)
    }

    /// Right after its sleep a worker says that it needs no wake.
    #[cfg_attr(verus_only, verus_spec(
        requires self.has(old(me)), !old(me).seen().bit,
        ensures final(me).moved(old(me), old(me).pc()),
    ))]
    pub(crate) fn stay_awake(&self, me: &mut Me) {
        self.marks.stay_awake(me);
    }

    #[cfg_attr(verus_only, verus_spec(requires self.is_sound(), worker < self.workers()))]
    pub(crate) fn is_asleep(&self, worker: usize) -> bool {
        self.marks.asleep() & (1 << worker) != 0
    }

    /// Choose a sleeper to look for spare work. While one searches, no other is called.
    #[cfg_attr(verus_only, verifier::exec_allows_no_decreases_clause)]
    #[cfg_attr(verus_only, verus_spec(out => requires self.is_sound(), ensures out is Some ==> self.must_wake(&out->0)))]
    pub(crate) fn call(&self) -> Option<Wake> {
        if self.marks.is_searched() {
            return None;
        }
        #[cfg_attr(verus_only, verus_spec(invariant self.is_sound()))]
        loop {
            let asleep = self.marks.asleep();
            if asleep == 0 {
                return None;
            }
            let worker = asleep.trailing_zeros() as usize;
            #[cfg(verus_only)]
            proof! { lowest(asleep); }
            // It counts as searching before its bit is taken. The other way round it could wake
            // up by itself in between and sleep again. Then it would count although it sleeps,
            // and nobody would be called any more.
            self.marks.set_searching(worker);
            if let Some(wake) = self.marks.take_asleep(worker) {
                return Some(wake);
            }
            self.marks.clear_searching(worker);
        }
    }

    /// The worker found work, or gives up and sleeps.
    #[cfg_attr(verus_only, verus_spec(requires self.has(me)))]
    pub(crate) fn found(&self, me: &Me) {
        self.marks.found(me);
    }

    #[cfg(ritsu_model)]
    pub(crate) fn describe(&self) -> String {
        self.marks.describe()
    }
}
