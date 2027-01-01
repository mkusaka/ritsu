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
//! **Spare work and sleepers do not miss each other**, without a look into every queue:
//!
//! | A worker that goes to sleep | Whoever makes work in a queue spare |
//! | --- | --- |
//! | sets its bit in `asleep` | sets the bit of the queue in `offered`, if it is not set |
//! | reads `offered`, and looks into the queues whose bit is set | looks at the sleepers |
//!
//! A worker that calls the wakers of a delivery sets the bit at once and looks at the sleepers once,
//! before its next turn, see [`Duty::hold`].
//!
//! A looker that finds such a queue empty clears its bit under the lock of the queue. Then the
//! queue is empty at that moment, so whoever saw the bit before it has nothing left to show.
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
//! **Events are noticed.** One worker at a time has the role to wait in the event queue. If
//! there are sources or timers and nobody has the role, then somebody will still look:
//!
//! | A worker that parks | A thread that adds a source or a timer |
//! | --- | --- |
//! | sets its bit | counts it in `used` |
//! | reads `used`, and takes the role if it is free | reads the role, and calls a sleeper if it is free |
//!
//! If the holder is about to give the role up, then the thread tells nobody. The holder is not
//! parked, and before it parks again it reads `used` once more.
//!
//! **A set token reaches its worker.** The worker writes down where it will wait before its token
//! says that it is parked. Whoever sets the token of a parked worker looks there and rings.
//!
//! Each number or bit is written before the other side is read, so that one of two workers
//! in a race sees the other. `proofs/watch.rs` proves the claim for any number of workers.
//! It reads this file as it is compiled. A step in a wrong order does not verify.
use super::marks::{Attend, Busy, Empty, Marks, Me, Pile, Queued, RingAt, Use, Wake};
#[cfg(verus_only)]
use super::*;
#[cfg(verus_only)]
use vstd::prelude::*;

/// For the measurements.
#[cfg_attr(verus_only, verus_verify)]
pub(crate) enum Note {
    Parks,
    /// A worker that leaves wakes a sleeper, so that it takes a limit.
    Relieves,
}

/// What the runtime does in one step of a sleep. The steps and their order are below.
#[cfg_attr(verus_only, verus_verify)]
pub(crate) trait Sleeper {
    /// Whether the runtime ends.
    fn ends(&mut self) -> bool;
    /// Whether there is a task in the queue of this worker. Looks under its lock.
    #[cfg_attr(verus_only, verus_spec(out =>
        ensures final(me).stays(old(me)), final(me).seen() == (if out { old(me).seen() } else { Seen { queue: true, ..old(me).seen() } }),
    ))]
    fn has_work(&mut self, me: &mut Me) -> bool;
    /// Whether there is a movable task in the queue of another worker. Looks under its lock, and
    /// withdraws the offer if not.
    #[cfg_attr(verus_only, verus_spec(out =>
        ensures final(me).same_but(old(me)), final(me).saw() == (if out { old(me).saw() } else { old(me).saw().insert(peer as nat) }),
    ))]
    fn waits_at(&mut self, me: &mut Me, peer: usize) -> bool;
    /// Wait in the event queue, or else for the bell, until this worker is rung, an event comes
    /// or, if it is limited, the next look at the others is due. It may return for no reason.
    #[cfg_attr(verus_only, verus_spec(
        requires old(me).bed() is Waits, old(me).at() == if in_queue { Place::Queue } else { Place::Bell },
        ensures final(me).same(old(me)),
    ))]
    fn wait(&mut self, me: &mut Me, in_queue: bool, limited: bool);
    /// Whether the wait has brought an event, or a timer is due.
    fn has_events(&mut self) -> bool;
    /// Keep the events for `deliver`, which comes when this worker has left its sleep.
    fn keep(&mut self, waited: bool);
    /// What was kept, once.
    fn kept(&mut self) -> Option<bool>;
    /// The role is free and others may have to take it. Then call the wakers of the events, if the
    /// worker has waited. They can add tasks to its own queue. **They are code of the program and
    /// can block**, so only [`Duty::deliver`] calls this.
    #[cfg_attr(verus_only, verus_spec(
        // Without a watcher the last step of leaving is not taken.
        requires old(me).pc() is Awake || old(me).pc() is Exit3, !old(me).seen().queue, old(me).seen().quiet,
        ensures final(me).same(old(me)),
    ))]
    fn deliver(&mut self, me: &mut Me, waited: bool);
    /// Look at the others and take a task that waits. It comes to the own queue.
    #[cfg_attr(verus_only, verus_spec(
        ensures final(me).stays(old(me)), final(me).seen() == (Seen { queue: false, ..old(me).seen() }),
    ))]
    fn patrol(&mut self, me: &mut Me);
    /// Ring the bell of a worker, or in the event queue.
    fn ring(&mut self, ring: RingAt);
    fn note(&mut self, what: Note);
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

#[cfg(all(test, not(ritsu_model), not(target_os = "linux")))]
impl Duty {
    pub(crate) fn park_for_test(&self, me: &mut Me) {
        assert!(self.take_role(me));
        self.marks.make_bed(me, true);
        assert!(self.marks.try_park(me));
    }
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
    pub closed spec fn is_awake(&self, me: &Me) -> bool { (me.pc() is Awake || me.pc() is Exit3 && !self.watched) && !me.seen().bit && !me.seen().queue }
    pub closed spec fn records(&self) -> &Marks { &self.marks }
    pub open spec fn must_tell(&self, queued: &Queued) -> bool { self.records().is_owed(queued.worker, queued.debt@, Owed::Tell(queued.worker as nat)) }
    pub closed spec fn is_use(&self, one: &Use) -> bool { self.marks.is_use(one) }
    pub closed spec fn attends(&self, by: Option<Attend>) -> bool { self.marks.attends(by) }
    pub closed spec fn knows(&self, me: &Me) -> bool { self.is_sound() && self.marks.knows(me) }
    pub closed spec fn may_look(&self, me: &Me) -> bool { self.is_sound() && self.marks.may_look(me) }
    pub closed spec fn saw_all(&self, me: &Me) -> bool { forall|v: nat| v < self.workers() && v != me.worker() ==> #[trigger] me.saw().contains(v) }
    pub closed spec fn needs(&self, by: Option<Attend>) -> bool { self.marks.needs(by) }
    // It stands for spare work in this queue.
    pub closed spec fn shows(&self, by: &Attend, worker: nat) -> bool { self.marks.shows(by, worker) }
    pub closed spec fn must_offer(&self, pile: &Pile) -> bool { self.marks.is_piled(pile) }
    pub closed spec fn must_wake(&self, wake: &Wake) -> bool { self.marks.is_owed(wake.worker, wake.debt@, Owed::Wake(wake.worker as nat)) }
    pub open spec fn must_ring(&self, ring: &RingAt) -> bool { self.records().is_owed(ring.worker, ring.debt@, Owed::RingAt(ring.worker as nat, ring.in_queue)) }
}
}

impl Duty {
    /// The dedicated queue is also this seat's bell; there is no event role to claim.
    pub(crate) fn sleep_owned<S: Sleeper>(&self, me: &mut Me, sleeper: &mut S, ending: bool) {
        debug_assert!(!self.watched);
        self.enter(me);
        if (ending || !sleeper.ends())
            && !sleeper.has_work(me)
            && (ending || !self.others_wait(me, sleeper))
        {
            sleeper.note(Note::Parks);
            self.marks.make_bed(me, false);
            let parked = self.marks.try_park(me);
            if parked {
                sleeper.wait(me, false, false);
            }
            self.marks.take_token(me);
            sleeper.keep(parked);
        }
        // Only the shared worker patrol can set a resting watcher or a limit.
        self.marks.clear_asleep(me);
        self.deliver(me, sleeper);
    }
}

#[cfg_attr(verus_only, verus_verify)]
impl Duty {
    /// Also returns the place of each worker in the rules.
    #[cfg_attr(verus_only, verus_spec(out =>
        with Tracked(free): Tracked<marks::Capacity>
        requires 1 <= workers <= 64, free@.dom().len() <= usize::MAX,
        ensures
            out.0.records().k().capacity == free.id(), out.0.is_sound(), out.0.workers() == workers, out.1.len() == workers,
            forall|w: int| 0 <= w < workers ==> #[trigger] out.1[w].worker() == w && out.0.has(&out.1[w]) && out.0.is_awake(&out.1[w]),
    ))]
    pub(crate) fn new(workers: usize, watched: bool) -> (Self, Vec<Me>) {
        assert!((1..=MOST).contains(&workers), "1 to {MOST} workers");
        #[cfg(verus_only)]
        proof_with! { Ghost(watched), Tracked(free) }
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
        if !sleeper.ends() && !sleeper.has_work(me) && !self.others_wait(me, sleeper) {
            self.rest(me, sleeper);
        }
        // Also after finding work at once.
        self.leave(me, sleeper);
        self.deliver(me, sleeper);
    }

    /// Call the wakers of the events of the last sleep. One that blocks keeps this worker for any time,
    /// so by then nobody may wait for something that only this worker can do: it has left its sleep and
    /// handed on the limit and the watch, the role is free, and it does not count as searching.
    #[cfg_attr(verus_only, verus_spec(
        requires self.has(old(me)), self.is_awake(old(me)),
        ensures self.has(final(me)), self.is_awake(final(me)),
    ))]
    fn deliver<S: Sleeper>(&self, me: &mut Me, sleeper: &mut S) {
        if let Some(waited) = sleeper.kept() {
            // While one searches, nobody else is called for spare work.
            self.found(me);
            sleeper.deliver(me, waited);
        }
    }

    /// Sleep after a look at the own queue and at the offers of all others.
    #[cfg_attr(verus_only, verus_spec(
        requires self.has(old(me)), old(me).pc() is Entering, old(me).is_ready(), self.saw_all(old(me)),
        ensures self.has(final(me)), final(me).pc() is Exit1 || final(me).pc() is Woken,
    ))]
    fn rest<S: Sleeper>(&self, me: &mut Me, sleeper: &mut S) {
        if self.watched {
            self.watch(me, sleeper);
        } else {
            self.park(me, sleeper, false);
        }
    }

    /// Whether spare work waits at another worker.
    #[cfg_attr(verus_only, verifier::exec_allows_no_decreases_clause)]
    #[cfg_attr(verus_only, verus_spec(out =>
        requires self.has(old(me)), old(me).pc() is Entering, old(me).seen().bit,
        ensures final(me).same_but(old(me)), !out ==> self.saw_all(final(me)),
    ))]
    fn others_wait<S: Sleeper>(&self, me: &mut Me, sleeper: &mut S) -> bool {
        let mut offers = self.marks.offers(me);
        #[cfg_attr(verus_only, verus_spec(invariant
            self.has(me), me.same_but(old(me)),
            forall|v: nat| v < self.workers() && v != me.worker() && !#[trigger] bit(offers, v) ==> me.saw().contains(v),
            forall|v: nat| #[trigger] bit(offers, v) ==> v < self.workers(),
        ))]
        while offers != 0 {
            #[cfg(verus_only)]
            proof! { lowest(offers); lowest_cleared(offers); }
            let peer = offers.trailing_zeros() as usize;
            offers &= offers - 1;
            if sleeper.waits_at(me, peer) {
                return true;
            }
        }
        #[cfg(verus_only)]
        proof! {
            no_bits();
            assert forall|v: nat| v < self.workers() && v != me.worker() implies #[trigger] me.saw().contains(v) by { assert(!bit(offers, v)); }
        }
        false
    }

    /// The same for a worker that ends. It waits for its own tasks only, and nobody watches.
    #[cfg_attr(verus_only, verus_spec(
        requires self.has(old(me)), self.is_awake(old(me)),
        ensures self.has(final(me)), self.is_awake(final(me)),
    ))]
    pub(crate) fn sleep_at_end<S: Sleeper>(&self, me: &mut Me, sleeper: &mut S) {
        self.enter(me);
        if !sleeper.has_work(me) {
            self.park(me, sleeper, false);
        }
        self.leave(me, sleeper);
        self.deliver(me, sleeper);
    }

    /// From now on whoever queues a task wakes this worker.
    #[cfg_attr(verus_only, verus_spec(
        requires self.has(old(me)), self.is_awake(old(me)),
        ensures self.has(final(me)), final(me).pc() is Entering, final(me).seen().bit, final(me).seen().quiet,
    ))]
    fn enter(&self, me: &mut Me) {
        self.marks.set_asleep(me);
        self.found(me);
    }

    /// Sleep until there is a reason to leave, as the watcher or while another one watches.
    #[cfg_attr(verus_only, verifier::exec_allows_no_decreases_clause)]
    #[cfg_attr(verus_only, verus_spec(
        requires self.has(old(me)), old(me).pc() is Entering, old(me).is_ready(), self.watched,
        ensures self.has(final(me)), final(me).pc() is Exit1 || final(me).pc() is Woken,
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
        ensures self.has(final(me)), final(me).pc() is Entering || final(me).pc() is Woken, out ==> final(me).pc() is Woken, !out ==> final(me).is_ready(),
    ))]
    fn sleep_deep<S: Sleeper>(&self, me: &mut Me, sleeper: &mut S) -> bool {
        // Neither counted nor the watcher here.
        #[cfg_attr(verus_only, verus_spec(invariant self.has(me), self.watched, me.pc() is Entering || me.pc() is Woken, me.is_ready()))]
        while self.marks.is_watched(me) {
            self.marks.set_deep(me);
            // A watcher that leaves clears its number and then looks at the bits.
            let watched = self.marks.is_watched(me);
            if watched {
                self.park(me, sleeper, false);
            }
            self.marks.clear_deep(me);
            if watched && self.is_over(me, sleeper) {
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
        ensures self.has(final(me)), final(me).pc() is Exit1 || final(me).pc() is Woken, !out ==> final(me).pc() is Woken, !out ==> final(me).is_ready(),
    ))]
    fn sleep_limited<S: Sleeper>(&self, me: &mut Me, sleeper: &mut S) -> bool {
        #[cfg_attr(verus_only, verus_spec(invariant self.has(me), self.watched, me.pc() is Limited, me.is_ready()))]
        loop {
            if self.sleep_and_look(me, sleeper) {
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
                self.park(me, sleeper, false);
            }
            self.marks.clear_deep(me);
            if left {
                return self.is_over(me, sleeper);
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
                    self.park(me, sleeper, false);
                }
                self.marks.clear_resting(me);
                quiet = false;
                if self.is_over(me, sleeper) {
                    return;
                }
            }
            if self.sleep_and_look(me, sleeper) {
                return;
            }
        }
    }

    /// Sleep until the next look at the others is due, and take it. Returns whether there is a
    /// reason to leave.
    #[cfg_attr(verus_only, verus_spec(out =>
        requires self.has(old(me)), old(me).pc() is Limited || old(me).pc() is Watch, old(me).is_ready(),
        ensures self.has(final(me)), final(me).pc() == old(me).pc(), !out ==> final(me).is_ready(),
    ))]
    fn sleep_and_look<S: Sleeper>(&self, me: &mut Me, sleeper: &mut S) -> bool {
        if self.park(me, sleeper, true) || sleeper.has_work(me) || !self.marks.sees_bit(me) {
            return true;
        }
        sleeper.patrol(me);
        sleeper.has_work(me)
    }

    /// Whether there is a reason to leave: work, a call or the end. Being woken to look is none.
    #[cfg_attr(verus_only, verus_spec(out =>
        requires self.has(old(me)), old(me).pc() is Woken || old(me).pc() is Watch, old(me).seen().quiet,
        ensures self.has(final(me)), final(me).pc() == old(me).pc(), !out ==> final(me).is_ready(),
    ))]
    fn is_over<S: Sleeper>(&self, me: &mut Me, sleeper: &mut S) -> bool {
        sleeper.has_work(me) || !self.marks.sees_bit(me) || sleeper.ends()
    }

    /// Sleep once, in the event queue if nobody else is there. Returns whether the token was set.
    #[cfg_attr(verus_only, verus_spec(
        requires self.has(old(me)), sleeps(on_way(old(me).pc())), old(me).is_ready(),
        ensures self.has(final(me)), final(me).pc() == over(on_way(old(me).pc())), final(me).seen() == old(me).seen().forgotten(),
    ))]
    fn park<S: Sleeper>(&self, me: &mut Me, sleeper: &mut S, limited: bool) -> bool {
        sleeper.note(Note::Parks);
        let in_queue = self.take_role(me);
        self.marks.make_bed(me, in_queue);
        let waited = self.marks.try_park(me);
        if waited {
            sleeper.wait(me, in_queue, limited);
        }
        let woken = self.marks.take_token(me);
        if in_queue {
            self.marks.end_role(me);
            // After the limit alone the worker still counts as asleep.
            if woken || sleeper.has_events() {
                // Without its bit it leaves the sleep, and the wakers are called after that.
                self.marks.stay_awake(me);
                sleeper.keep(waited);
            }
        }
        woken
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
        requires self.has(old(me)), old(me).pc() is Exit1 || old(me).pc() is Entering || old(me).pc() is Woken,
        ensures self.has(final(me)), self.is_awake(final(me)),
    ))]
    fn leave<S: Sleeper>(&self, me: &mut Me, sleeper: &mut S) {
        self.marks.clear_asleep(me);
        if self.marks.is_resting(me) {
            if let Some(resting) = self.marks.take_resting(me) {
                if let Some(ring) = self.marks.relieve(me, resting) {
                    sleeper.ring(self.marks.find(ring));
                }
            }
        }
        if self.watched && self.marks.counted(me) == 0 {
            let deep = self.marks.deep(me);
            if deep != 0 {
                sleeper.note(Note::Relieves);
                if let Some(ring) = self.marks.relieve(me, deep.trailing_zeros() as usize) {
                    sleeper.ring(self.marks.find(ring));
                }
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

    /// Wake a worker whose bit was taken. The caller has to ring if this says where.
    #[cfg_attr(verus_only, verus_spec(out =>
        requires self.is_sound(), self.must_wake(&wake),
        ensures out is Some ==> out->0.worker == wake.worker && self.must_ring(&out->0),
    ))]
    #[allow(clippy::manual_map, reason = "the proof does not look into closures")]
    pub(crate) fn wake(&self, wake: Wake) -> Option<RingAt> {
        match self.marks.wake(wake) {
            Some(ring) => Some(self.marks.find(ring)),
            None => None,
        }
    }

    /// End the sleep of a worker for another reason, or the next one if it does not sleep.
    #[cfg_attr(verus_only, verus_spec(requires self.is_sound(), worker < self.workers()))]
    #[allow(clippy::manual_map, reason = "the proof does not look into closures")]
    pub(crate) fn notify(&self, worker: usize) -> Option<RingAt> {
        match self.marks.notify(worker) {
            Some(ring) => Some(self.marks.find(ring)),
            None => None,
        }
    }

    /// Whether a worker that waits for its bell goes on waiting.
    #[cfg_attr(verus_only, verus_spec(requires self.is_sound(), worker < self.workers()))]
    pub(crate) fn is_parked(&self, worker: usize) -> bool {
        self.marks.is_parked(worker)
    }

    #[cfg_attr(verus_only, verus_spec(requires self.is_sound(), worker < self.workers()))]
    pub(crate) fn is_asleep(&self, worker: usize) -> bool {
        self.marks.asleep() & (1 << worker) != 0
    }

    /// One bit for each worker that sleeps by the rules. A hint, out of date at once.
    #[cfg_attr(verus_only, verus_spec(requires self.is_sound()))]
    pub(crate) fn sleepers(&self) -> u64 {
        self.marks.asleep()
    }

    /// Show spare work to workers that go to sleep. Then the caller calls a sleeper for what this
    /// returns.
    #[cfg_attr(verus_only, verus_spec(out =>
        requires self.is_sound(), self.must_offer(&pile),
        ensures self.needs(out), out is Some == pile.spare, out is Some ==> self.shows(&out->0, pile.worker as nat),
    ))]
    pub(crate) fn offer(&self, pile: Pile) -> Option<Attend> {
        if !pile.is_spare() {
            return None;
        }
        match self.marks.see_offer(pile) {
            Ok(need) => Some(need),
            Err(pile) => Some(self.marks.offer(pile)),
        }
    }

    /// From a delivery until its next turn a worker keeps what [`Duty::offer`] returns for its own queue.
    /// The bit of the queue is set at once, and one [`Duty::call`] stands for all of them.
    #[cfg_attr(verus_only, verus_spec(
        requires
            self.is_sound(), self.needs(*old(held)), self.needs(more),
            (*old(held)) is Some && more is Some ==> more->0.debt@.value() is Offered && self.shows(&more->0, more->0.queue())
                && self.shows(&(*old(held))->0, more->0.queue()),
        ensures
            self.needs(*final(held)), (*final(held)) is Some <==> (*old(held)) is Some || more is Some,
            more is Some ==> (*final(held))->0.debt@.value() == more->0.debt@.value(),
            more is None ==> *final(held) == *old(held),
    ))]
    pub(crate) fn hold(&self, held: &mut Option<Attend>, more: Option<Attend>) {
        if let Some(more) = more {
            *held = match held.take() {
                Some(held) => Some(self.marks.join(held, more)),
                None => Some(more),
            };
        }
    }

    /// A looker has found this queue empty.
    #[cfg_attr(verus_only, verus_spec(
        requires self.is_sound(), empty.worker < self.workers(),
    ))]
    pub(crate) fn withdraw(&self, empty: Empty<'_>) {
        if self.marks.is_offered(&empty) {
            self.marks.withdraw(empty);
        }
    }

    /// The queues with offers, except the own one.
    #[cfg_attr(verus_only, verus_spec(
        requires self.has(old(me)),
    ))]
    pub(crate) fn offers(&self, me: &mut Me) -> u64 {
        self.marks.offers(me)
    }

    /// Choose a sleeper for what `by` stands for: spare work, or a source that was added. While one searches, no other is called.
    #[cfg_attr(verus_only, verifier::exec_allows_no_decreases_clause)]
    #[cfg_attr(verus_only, verus_spec(out =>
        requires self.is_sound(), self.needs(*old(by)),
        ensures *final(by) is None, out is Some ==> self.must_wake(&out->0),
    ))]
    pub(crate) fn call(&self, by: &mut Option<Attend>) -> Option<Wake> {
        if self.marks.is_searched(by) {
            return None;
        }
        #[cfg_attr(verus_only, verus_spec(invariant self.is_sound(), self.needs(*by)))]
        loop {
            let asleep = self.marks.sleepers(by);
            if asleep == 0 {
                return None;
            }
            #[cfg(verus_only)]
            proof! { lowest(asleep); }
            // It counts as searching before its bit is taken. The other way round it could wake
            // up by itself in between and sleep again. Then it would count although it sleeps,
            // and nobody would be called any more.
            let aim = self.marks.aim(asleep.trailing_zeros() as usize);
            match self.marks.hit(aim, by) {
                Ok(wake) => return Some(wake),
                Err(missed) => self.marks.stop_search(missed.worker),
            }
        }
    }

    /// The worker found work, or gives up and sleeps.
    #[cfg_attr(verus_only, verus_spec(
        requires self.has(old(me)),
        ensures self.has(final(me)), final(me).pc() == old(me).pc(),
            final(me).seen() == (Seen { quiet: true, ..old(me).seen() }),
    ))]
    pub(crate) fn found(&self, me: &mut Me) {
        if self.marks.is_searching(me) {
            self.marks.clear_searching(me);
        }
    }

    /// Whether there are sources or timers.
    #[cfg_attr(verus_only, verus_spec(requires self.is_sound()))]
    pub(crate) fn is_used(&self) -> bool {
        self.marks.is_used(&mut None)
    }

    /// Before a source or a timer is added. The caller looks after the role when it is there.
    #[cfg_attr(verus_only, verus_spec(out =>
        with Tracked(credit): Tracked<marks::Credit>
        requires self.is_sound(), credit.id() == self.records().k().capacity,
        ensures self.is_use(&out.0), self.attends(Some(out.1)),
    ))]
    pub(crate) fn add(&self) -> (Use, Attend) {
        #[cfg(verus_only)]
        proof_with! { Tracked(credit) }
        self.marks.add()
    }

    #[cfg_attr(verus_only, verus_spec(
        with Tracked(r): Tracked<&mut marks::Refund>
        requires self.is_sound(), self.is_use(&one), old(r).slot is None,
        ensures final(r).slot is Some, final(r).slot->0.id() == self.records().k().capacity,
    ))]
    pub(crate) fn remove(&self, one: Use) {
        #[cfg(verus_only)]
        proof_with! { Tracked(r) }
        self.marks.remove(one);
    }

    /// Whether there can be events and nobody waits for them. Then the caller calls a sleeper.
    #[cfg_attr(verus_only, verus_spec(out =>
        requires self.is_sound(), self.attends(*old(by)),
        ensures self.attends(*final(by)), !out ==> *final(by) is None,
    ))]
    pub(crate) fn needs_waiter(&self, by: &mut Option<Attend>) -> bool {
        self.marks.is_used(by) && !self.marks.is_waited_for(by)
    }

    /// Before a sleep, or before a look without one: take the role to wait for events, if there
    /// can be some and nobody has it.
    #[cfg_attr(verus_only, verus_spec(out =>
        requires self.may_look(old(me)),
        ensures
            self.knows(final(me)), final(me).seen() == old(me).seen(), final(me).pc() == on_way(old(me).pc()), final(me).bed() is Unset,
            final(me).at() == (if final(me).pc() is Awake { if out { Place::Looking } else { Place::Out } } else if out { Place::Queue } else { Place::Bell }),
    ))]
    pub(crate) fn take_role(&self, me: &mut Me) -> bool {
        self.marks.has_use(me) && !self.marks.is_taken(me) && self.marks.try_role(me)
    }

    #[cfg_attr(verus_only, verus_spec(
        requires self.knows(old(me)), old(me).at() == Place::Leaving || old(me).at() == Place::Looking, old(me).bed() is Unset,
        ensures self.has(final(me)), final(me).pc() == old(me).pc(), final(me).seen() == old(me).seen(),
    ))]
    pub(crate) fn end_role(&self, me: &mut Me) {
        self.marks.end_role(me);
    }

    /// Who has the role. It may be gone at once.
    #[cfg_attr(verus_only, verus_spec(out =>
        with Tracked(held): Tracked<Option<&Me>>
        requires self.is_sound(), held.is_some() ==> self.knows(held.unwrap()) && held.unwrap().at() == Place::Queue,
        ensures held.is_some() ==> out.is_some() && out.unwrap() == held.unwrap().worker(),
    ))]
    pub(crate) fn waiter(&self) -> Option<usize> {
        #[cfg(verus_only)]
        proof_with! { Tracked(held) }
        let role = self.marks.waiter();
        role.checked_sub(1)
    }

    #[cfg(any(ritsu_model, feature = "diagnostics"))]
    pub(crate) fn describe_seat(&self, worker: usize) -> String {
        self.marks.describe_seat(worker)
    }

    /// Each value is read on its own, so they do not belong to one moment.
    #[cfg(any(ritsu_model, feature = "diagnostics"))]
    pub(crate) fn describe(&self) -> String {
        self.marks.describe()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owned_sleep_clears_the_sleeping_bit_before_callback() {
        struct Nap<'a> {
            duty: &'a Duty,
            kept: Option<bool>,
            delivered: bool,
        }
        impl Sleeper for Nap<'_> {
            fn ends(&mut self) -> bool {
                false
            }
            fn has_work(&mut self, _: &mut Me) -> bool {
                false
            }
            fn waits_at(&mut self, _: &mut Me, _: usize) -> bool {
                unreachable!("no peers")
            }
            fn wait(&mut self, me: &mut Me, _: bool, _: bool) {
                assert!(self.duty.is_asleep(me.worker()));
            }
            fn has_events(&mut self) -> bool {
                unreachable!("no shared watcher")
            }
            fn keep(&mut self, waited: bool) {
                self.kept = Some(waited);
            }
            fn kept(&mut self) -> Option<bool> {
                self.kept.take()
            }
            fn deliver(&mut self, me: &mut Me, waited: bool) {
                assert!(waited);
                assert!(!self.duty.is_asleep(me.worker()));
                self.delivered = true;
            }
            fn patrol(&mut self, _: &mut Me) {
                unreachable!("no shared watcher")
            }
            fn ring(&mut self, _: RingAt) {
                unreachable!("no peers")
            }
            fn note(&mut self, _: Note) {}
        }
        let (duty, mut places) = Duty::new(1, false);
        let mut nap = Nap {
            duty: &duty,
            kept: None,
            delivered: false,
        };
        duty.sleep_owned(&mut places[0], &mut nap, false);
        assert!(nap.delivered);
    }
}
