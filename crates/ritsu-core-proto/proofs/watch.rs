// Who sleeps, and who looks after a long turn. Verus reads src/duty.rs as it is compiled.
//
// Proved for any number of workers and every interleaving:
//
// 1. If a worker is awake and another one sleeps without a limit by the rules, then somebody
//    has a limit, or a named worker is on its way to give one to a sleeper. Three versions of
//    the rules broke that claim.
// 2. Events are noticed: if there are sources or timers and nobody has the role to wait for
//    them, then a worker is not parked, or is told, or a named thread still has to look. A
//    worker that parks takes the free role. If all who are not parked have a long turn, then a
//    parked one has a limit or will get one by 1, and takes the role after it. This does not
//    need the wake that the eager variant sends.
// 3. No wake is lost: while a worker sleeps and has a task in its queue, its token is set,
//    or a named debt exists. Either somebody took its bit and has to set the token, or the
//    one who added the task has not looked at the bit yet. This holds for every sleep, also
//    for a worker that ends and in a runtime without a watcher.
// 4. A worker counts as searching only while it is awake, or somebody will wake it, or the
//    call that chose it is not over. Otherwise nobody would be called any more. That was a
//    fault, found while this was written.
// 5. A set token reaches its worker: while a worker waits with its token set, it was rung
//    where it waits, or whoever set the token still has to ring there.
//
// 6. Spare work and sleepers do not miss each other: while a worker sleeps and work in a queue is
//    spare, the worker is about to be woken, or whoever made it spare still has to look at the
//    sleepers, or has done so since this one has set its bit. Then it has called one, or found
//    that one searches already.
//
// How the code is connected:
//
// - The rules are a transition system, `State`. Its invariant holds after each step.
// - Every operation in the module `marks` here is one atomic operation on memory that all
//   workers share. It is proved to be one or two steps of the owner. `Me` carries where its
//   worker is in the rules, and an operation accepts only the places that it may follow. So
//   duty.rs does not verify if it takes the steps in a wrong order.
// - scripts/duty-proof.py changes duty.rs to earlier and other wrong rules. All are refused.
//
// This root supplies tracked marks. proofs/token.rs checks the production seat and
// routing steps separately on SC words. Other marks and SeqCst semantics are trusted.
//
// **Assumed, and not proved on the production text:**
//
// - The caller selects the matching guard and seat. `outside` checks the locked observation,
//   publication and debt transfer through duty to the ring endpoint. The order of the steps
//   of `duty::Sleeper` is checked in duty.rs; patrol and the actual system waits are external.
// - `wait` returns after a ring at its place. For the bell this is a condition variable or an
//   event queue, and for the role the event queue of the kernel.
// - Holders eventually pay the debts of 3 and 5. Source checks pin the dispatch calls;
//   a tracked obligation shows what is owed, not that the responsible thread makes progress.
// - Whoever changes the movable tasks of a queue makes a `Pile` of their number, with the rule
//   in marks.rs of when they are spare. An `Empty` exists only while the lock of its queue is
//   held. That the queue is really empty then is not checked.
// - A worker that adds a task to its own queue looks there before it sleeps again
//   (`Queued::by_itself`).
// - driver.rs: `add` and `alarm` look after the role when the source or timer is there. Whoever
//   waits in the queue notices a new source by the kernel, and an earlier timer by `hasten`.
// - The driver supplies a distinct credit for each live or provisional source or timer.
//   Credits bound concurrent uses by usize::MAX, not the lifetime number of additions.
// - A sleep with a limit ends, a worker that is on its way gets the processor, and a token
//   ends the sleep of its owner. So condition variables, the event queue of the kernel, clocks
//   and the fairness of the system are outside.
//
// A worker that ends, or one in a runtime without a watcher, sleeps as `Pc::Plain`. For it 3
// holds, but not 1: nobody looks for a long turn on its behalf.
#![feature(allocator_ext, proc_macro_hygiene)]
#![allow(unused_imports, dead_code, unused_variables)]
use vstd::prelude::*;
use vstd::atomic::*;
use vstd::invariant::*;
use vstd::resource::map::{GhostMapAuth, GhostPointsTo};
use vstd::resource::Loc;
use vstd::std_specs::bits::*;
#[path = "../../verus-memory/proofs/support/std_specs.rs"]
mod std_specs;
#[path = "../src/publication.rs"]
mod publication;
use publication::Queued;
#[path = "../src/runtime/queue.rs"]
mod physical;


verus! {

pub enum Pc {
    // Runs tasks, possibly in a turn that never ends.
    Awake,
    // Has set its bit in the set of sleepers.
    Entering,
    // Sleeps with a limit, or looks at the others after it. Counted.
    Limited,
    // Its limit is over and its bit in deep is set. Counted.
    DeepSet,
    // Sleeps without a limit. Not counted.
    Deep,
    // That sleep is over and its token is taken, but its bit in deep is still set.
    DeepOver,
    // Left that sleep and cleared its bit. Goes on with a limit or leaves.
    Woken,
    // Its bit in deep is set, but it was never counted. Sleeps deep if there is a watcher.
    Direct,
    // The watcher. Counted.
    Watch,
    // The watcher has written its number to resting, and sleeps if all others do.
    RestSet,
    Rest,
    RestClear,
    // Leaves: first the count, then the bit of sleepers, then the duties.
    ExitCounted,
    Exit1,
    Exit2,
    Poke(nat),
    Exit3,
    Exit4,
    Wake(nat),
    // Sleeps outside of the rules: its runtime ends, or has no watcher at all.
    Plain,
}

// What a worker knows since it last took its token.
pub ghost struct Seen {
    // Its bit in asleep was set at some moment.
    pub bit: bool,
    // Its queue was empty at some moment after the bit was set for this sleep.
    pub queue: bool,
    // It has cleared its bit in searching since it set the one in asleep. Kept after a sleep.
    pub quiet: bool,
}
impl Seen {
    pub open spec fn forgotten(self) -> Seen { Seen { bit: false, queue: false, quiet: self.quiet } }
    pub open spec fn is_ready(self) -> bool { self.bit && self.queue && self.quiet }
}

// What a thread owes to a worker.
pub ghost enum Owed {
    // It has added a task to the queue, and has to look at the bit.
    Tell(nat),
    // It has cleared the bit, and has to set the token.
    Wake(nat),
    // It has set the bit in searching, and will take the bit in asleep or clear this one.
    Try(nat),
    // It has added a source or a timer, and has to look whether somebody waits for events.
    Attend,
    // It has made the work in this queue spare, and has to see to its bit in offered.
    Offer(nat),
    // The bit is set, and it has to look for a sleeper.
    Offered(nat),
    // One source or timer.
    Use,
    // It has set the token of a parked worker, and has to ring where that one waits.
    Ring(nat),
    // The same, after it has looked where that is. True for the event queue.
    RingAt(nat, bool),
    Done,
}

// How far a worker is with its sleep at a place.
#[derive(PartialEq, Eq)]
pub enum Bed {
    Unset,
    // It has written down whether it waits in the event queue.
    Set,
    // Its token was empty and says now that it is parked. It waits, or is about to.
    Waits,
}

pub struct State {
    pub n: nat,
    // False in tests that have to find a lost wake.
    pub watched: bool,
    pub pc: Map<nat, Pc>,
    pub token: Map<nat, bool>,
    pub limited: nat,
    pub watcher: Option<nat>,
    pub deep: Set<nat>,
    pub resting: Option<nat>,
    pub asleep: Set<nat>,
    // Where the kernel has the worker. Bell and Queue only in a state that sleeps.
    pub place: Map<nat, Place>,
    pub role: Option<nat>,
    // Called for spare work or for the role, and not yet back.
    pub searching: Set<nat>,
    // Sources and timers.
    pub used: nat,
    // Movable tasks in each queue, and whether the first of them waits behind a turn that has
    // begun. Then others may take it.
    pub movable: Map<nat, nat>,
    pub behind: Map<nat, bool>,
    // The bits that say which queues may have spare work.
    pub offered: Set<nat>,
    // For each sleeper the queues without spare work, seen since it has set its bit in asleep.
    pub saw: Map<nat, Set<nat>>,
    // Pairs of a queue and a worker: since the worker has set its bit, somebody who made work in the
    // queue spare has looked at the sleepers.
    pub asked: Set<(nat, nat)>,
    // The token has three states: empty, parked and set. The last one is `token`.
    pub parked: Map<nat, bool>,
    pub in_queue: Map<nat, bool>,
    pub bed: Map<nat, Bed>,
    // Rung where it waits, since it is there.
    pub rung: Map<nat, bool>,
    // Whether the queue of the worker has a task.
    pub waiting: Map<nat, bool>,
    pub seen: Map<nat, Seen>,
    pub made: nat,
    pub owed: Map<nat, Owed>,
}

#[derive(PartialEq, Eq)]
pub enum Place {
    Out,
    // Has seen that there are sources or timers, and tries to take the role.
    Trying,
    // Waits for its bell, or is about to.
    Bell,
    // Has the role: waits for events, has taken its token after that, or looks without waiting.
    Queue, Leaving, Looking,
}

pub open spec fn sleeps(pc: Pc) -> bool { pc is Limited || pc is Watch || pc is Deep || pc is Rest || pc is Plain }

// Without a watcher these two have a step that production does not see.
pub open spec fn on_way(pc: Pc) -> Pc { match pc { Pc::Entering => Pc::Plain, Pc::Exit3 => Pc::Awake, _ => pc } }

// After it has taken its token.
pub open spec fn over(pc: Pc) -> Pc { match pc { Pc::Deep => Pc::DeepOver, Pc::Rest => Pc::RestClear, Pc::Plain => Pc::Exit1, _ => pc } }

pub enum Step {
    // Before a sleep, and before a look without waiting.
    SeeUsed, SeeUnused, TakeRole, SeeRole,
    // The role is given up.
    EndRole,
    // Write down the place, then try to park.
    MakeBed, TryPark,
    // The queue may have a task again, because the worker itself may add one.
    Forget,
    // The debt of a ring.
    SeeBed(nat), DoRing(nat),
    Enter, FoundWork, Count, LimitOver, SleepDeep, DeepEnds, LimitedEnds, ClearDeep, PlainSleeps, PlainEnds, WokenStays, WokenLeaves,
    StayLimited, GoDirect, DirectSleeps, DirectBack, Establish, WatchEnds, WriteResting, AllAsleep, NotAll, RestEnds,
    ClearResting, Leave, Uncount, ClearBit, SeeResting, SeeNoResting, DoPoke,
    SeeLimited, SeeNoLimited, NoneWatched, SeeDeep(nat), SeeNoDeep, DoWake,
    // Somebody else clears the bit of this worker or sets its token.
    Told,
    // The worker looks into its queue and at its bit, or adds a task itself.
    SeeEmpty, SeeBit, OwnPush, OwnClear, Found,
    // By any thread. The number names the debt.
    Push, Settle(nat), DoCall(nat), Emptied,
    // Call somebody. The first number is the debt of the caller to the role, if it has one.
    Aim, Hit(nat, Option<nat>), Miss(nat), Unsearch,
    // The tasks of a queue change. Behind says that a turn begins, or that the worker is busy.
    Pile(nat), Behind, Taken(nat),
    SeeOffer(nat), Offers(nat), Withdraw,
    // A sleeper looks at the bits, and then at the queues whose bit is set.
    SeeOffers, SeeNone(nat),
    Add, Remove(nat), SeeWaiter(nat), SeeNoUse(nat), SeeSearch(nat), SeeNobody(nat),
    // Two debts for the spare work of one queue become one. The second one stays.
    Join(nat, nat),
}

pub open spec fn counted(pc: Pc) -> bool {
    pc is Limited || pc is DeepSet || pc is Watch || pc is RestSet || pc is Rest || pc is RestClear || pc is ExitCounted
}
pub open spec fn sole(pc: Pc) -> bool {
    pc is Watch || pc is RestSet || pc is Rest || pc is RestClear
}
pub open spec fn members(n: nat, pc: Map<nat, Pc>) -> Set<nat> {
    Set::range(0, n).filter(|w: nat| counted(pc[w]))
}

pub open spec fn has_role(place: Place) -> bool { place == Place::Queue || place == Place::Leaving || place == Place::Looking }
pub open spec fn uses(made: nat, owed: Map<nat, Owed>) -> Set<nat> { Set::range(0, made).filter(|i: nat| owed[i] is Use) }
pub open spec fn attends(made: nat, owed: Map<nat, Owed>) -> Set<nat> { Set::range(0, made).filter(|i: nat| owed[i] is Attend) }

impl State {
    // The token of a worker is set. Whoever finds it parked has to ring.
    pub open spec fn notified(self, w: nat) -> State {
        if self.parked[w] {
            State {
                token: self.token.insert(w, true), parked: self.parked.insert(w, false),
                made: self.made + 1, owed: self.owed.insert(self.made, Owed::Ring(w)), ..self
            }
        } else { State { token: self.token.insert(w, true), ..self } }
    }
    // The worker has taken its token.
    pub open spec fn after(self, w: nat) -> Map<nat, Place> { self.place.insert(w, if self.place[w] == Place::Queue { Place::Leaving } else { Place::Out }) }
    pub open spec fn go(self, w: nat, to: Pc) -> State { State { pc: self.pc.insert(w, to), ..self } }
    pub open spec fn can(self, w: nat, step: Step) -> bool {
        let pc = self.pc[w];
        // In the kernel nothing else happens.
        &&& w < self.n
        &&& self.place[w] == Place::Out || step is Told || step is Push || step is Settle || step is DoCall || step is Emptied
            || step is Aim || step is Hit || step is Miss || step is Unsearch || step is Add || step is Remove || step is SeeWaiter || step is SeeNoUse
            || step is Pile || step is Behind || step is Taken || step is SeeOffer || step is Offers || step is Withdraw
            || step is SeeSearch || step is SeeNobody || step is Join || step is SeeBed || step is DoRing
            || (self.place[w] == Place::Bell || self.place[w] == Place::Queue) && (step is MakeBed || step is TryPark)
            || self.place[w] == Place::Trying && (step is TakeRole || step is SeeRole)
            || self.place[w] != Place::Trying && step is EndRole
            || (self.place[w] == Place::Bell || self.place[w] == Place::Queue)
                && (step is DeepEnds || step is RestEnds || step is PlainEnds || step is LimitedEnds)
        &&& match step {
            Step::SeeUsed => (sleeps(pc) && self.seen[w].is_ready() || pc is Awake) && self.used > 0,
            Step::SeeUnused => sleeps(pc) && self.seen[w].is_ready() && self.used == 0,
            Step::TakeRole => self.place[w] == Place::Trying && self.role is None,
            Step::SeeRole => self.place[w] == Place::Trying && self.role is Some,
            Step::EndRole => self.place[w] == Place::Leaving || self.place[w] == Place::Looking,
            Step::Enter => pc is Awake && !self.seen[w].queue,
            Step::FoundWork => pc is Entering,
            Step::Count => pc is Entering,
            Step::LimitOver => pc is Limited && self.watched,
            Step::SleepDeep => pc is DeepSet && self.limited > 1,
            // Its attempt failed, whatever the count is now.
            Step::StayLimited => pc is DeepSet,
            Step::GoDirect => (pc is Entering || pc is Woken) && self.watched,
            Step::DirectSleeps => pc is Direct && self.watcher is Some,
            Step::DirectBack => pc is Direct,
            Step::Establish => pc is Limited && self.watcher is None,
            Step::WatchEnds => pc is Watch,
            // By a token or an event of its own.
            Step::DeepEnds => pc is Deep && self.place[w] != Place::Out,
            Step::LimitedEnds => (pc is Limited || pc is Watch) && self.place[w] != Place::Out,
            Step::ClearDeep => pc is DeepOver,
            Step::PlainSleeps => pc is Entering,
            Step::PlainEnds => pc is Plain && self.place[w] != Place::Out,
            Step::WokenStays => pc is Woken,
            Step::WokenLeaves => pc is Woken,
            Step::WriteResting => pc is Watch && self.watched,
            Step::AllAsleep => pc is RestSet && forall|v: nat| v < self.n ==> self.asleep.contains(v),
            Step::NotAll => pc is RestSet,
            Step::RestEnds => pc is Rest && self.place[w] != Place::Out,
            Step::ClearResting => pc is RestClear,
            Step::Leave => pc is Limited,
            Step::Uncount => pc is ExitCounted,
            Step::ClearBit => pc is Exit1,
            Step::SeeResting => pc is Exit2 && self.resting is Some,
            Step::SeeNoResting => pc is Exit2 && self.resting is None,
            Step::DoPoke => pc is Poke,
            Step::SeeLimited => pc is Exit3 && self.limited > 0,
            Step::SeeNoLimited => pc is Exit3 && self.limited == 0,
            Step::NoneWatched => pc is Exit3 && !self.watched,
            Step::SeeDeep(d) => pc is Exit4 && self.deep.contains(d),
            Step::SeeNoDeep => pc is Exit4 && self.deep =~= Set::empty(),
            Step::DoWake => pc is Wake,
            Step::MakeBed => (self.place[w] == Place::Bell || self.place[w] == Place::Queue) && !(self.bed[w] is Waits),
            Step::TryPark => (self.place[w] == Place::Bell || self.place[w] == Place::Queue) && self.bed[w] is Set,
            Step::Forget => true,
            Step::SeeBed(i) => i < self.made && self.owed[i] == Owed::Ring(w),
            Step::DoRing(i) => i < self.made && (self.owed[i] == Owed::RingAt(w, true) || self.owed[i] == Owed::RingAt(w, false)),
            Step::Told => true,
            Step::SeeEmpty => !self.waiting[w],
            Step::SeeBit => self.asleep.contains(w),
            Step::OwnPush => !self.seen[w].queue,
            Step::OwnClear => !self.seen[w].bit,
            Step::Push => true,
            Step::Settle(i) => i < self.made && self.owed[i] == Owed::Tell(w),
            Step::Found => true,
            Step::Aim => true,
            Step::Hit(i, a) => i < self.made && self.owed[i] == Owed::Try(w) && self.asleep.contains(w)
                && (a is Some ==> a->0 < self.made && (self.owed[a->0] is Attend || self.owed[a->0] is Offered)),
            Step::Miss(i) => i < self.made && self.owed[i] == Owed::Try(w) && !self.asleep.contains(w),
            Step::Unsearch => true,
            Step::Pile(k) => k >= self.movable[w],
            Step::Behind => true,
            Step::Taken(k) => k <= self.movable[w],
            Step::SeeOffer(i) => i < self.made && self.owed[i] == Owed::Offer(w) && self.offered.contains(w),
            Step::Offers(i) => i < self.made && self.owed[i] == Owed::Offer(w),
            // Under the lock of the queue, so nothing comes in between.
            Step::Withdraw => self.movable[w] == 0,
            Step::SeeOffers => true,
            Step::SeeNone(v) => v < self.n && self.movable[v] == 0,
            Step::Add => true,
            Step::Remove(i) => i < self.made && self.owed[i] is Use && self.used > 0,
            Step::SeeWaiter(i) => i < self.made && self.owed[i] is Attend && self.role is Some,
            Step::SeeNoUse(i) => i < self.made && self.owed[i] is Attend && self.used == 0,
            Step::SeeSearch(i) => i < self.made && (self.owed[i] is Attend || self.owed[i] is Offered) && self.searching.contains(w),
            Step::SeeNobody(i) => i < self.made && (self.owed[i] is Attend || self.owed[i] is Offered) && self.asleep =~= Set::empty(),
            Step::Join(i, j) => i < self.made && j < self.made && i != j && self.owed[i] == Owed::Offered(w) && self.owed[j] == Owed::Offered(w),
            Step::DoCall(i) => i < self.made && self.owed[i] == Owed::Wake(w),
            Step::Emptied => true,
        }
    }
    pub open spec fn next(self, w: nat, step: Step) -> State {
        match step {
            Step::SeeUsed => State { place: self.place.insert(w, Place::Trying), ..self },
            Step::SeeUnused => State { place: self.place.insert(w, Place::Bell), ..self },
            Step::TakeRole => State { role: Some(w), place: self.place.insert(w, if self.pc[w] is Awake { Place::Looking } else { Place::Queue }), ..self },
            Step::SeeRole => State { place: self.place.insert(w, if self.pc[w] is Awake { Place::Out } else { Place::Bell }), ..self },
            Step::MakeBed => State { in_queue: self.in_queue.insert(w, self.place[w] == Place::Queue), bed: self.bed.insert(w, Bed::Set), ..self },
            // It fails if the token is set. Then the worker takes the token without a wait.
            Step::TryPark => if self.token[w] { self } else {
                State { parked: self.parked.insert(w, true), bed: self.bed.insert(w, Bed::Waits), rung: self.rung.insert(w, false), ..self }
            },
            Step::Forget => State { seen: self.seen.insert(w, Seen { queue: false, ..self.seen[w] }), ..self },
            Step::SeeBed(i) => State { owed: self.owed.insert(i, Owed::RingAt(w, self.in_queue[w])), ..self },
            Step::DoRing(i) => State {
                owed: self.owed.insert(i, Owed::Done),
                rung: if self.owed[i] == Owed::RingAt(w, self.in_queue[w]) { self.rung.insert(w, true) } else { self.rung },
                ..self
            },
            Step::EndRole => State { role: None, place: self.place.insert(w, Place::Out), ..self },
            Step::Enter => State { asleep: self.asleep.insert(w), saw: self.saw.insert(w, Set::empty()), asked: self.asked.filter(|p: (nat, nat)| p.1 != w), seen: self.seen.insert(w, Seen { bit: true, queue: false, quiet: false }), ..self.go(w, Pc::Entering) },
            Step::FoundWork => self.go(w, Pc::Exit1),
            Step::Count => State { limited: self.limited + 1, ..self.go(w, Pc::Limited) },
            Step::LimitOver => State { deep: self.deep.insert(w), ..self.go(w, Pc::DeepSet) },
            Step::SleepDeep => State { limited: (self.limited - 1) as nat, ..self.go(w, Pc::Deep) },
            Step::StayLimited => State { deep: self.deep.remove(w), ..self.go(w, Pc::Limited) },
            Step::GoDirect => State { deep: self.deep.insert(w), ..self.go(w, Pc::Direct) },
            Step::DirectSleeps => self.go(w, Pc::Deep),
            Step::DirectBack => State { deep: self.deep.remove(w), ..self.go(w, Pc::Woken) },
            Step::Establish => State { watcher: Some(w), ..self.go(w, Pc::Watch) },
            Step::WatchEnds => State { watcher: None, ..self.go(w, Pc::ExitCounted) },
            Step::DeepEnds => State { token: self.token.insert(w, false), parked: self.parked.insert(w, false), bed: self.bed.insert(w, Bed::Unset), place: self.after(w), seen: self.seen.insert(w, self.seen[w].forgotten()), ..self.go(w, Pc::DeepOver) },
            Step::LimitedEnds => State { token: self.token.insert(w, false), parked: self.parked.insert(w, false), bed: self.bed.insert(w, Bed::Unset), place: self.after(w), seen: self.seen.insert(w, self.seen[w].forgotten()), ..self },
            Step::ClearDeep => State { deep: self.deep.remove(w), ..self.go(w, Pc::Woken) },
            Step::PlainSleeps => self.go(w, Pc::Plain),
            Step::PlainEnds => State { token: self.token.insert(w, false), parked: self.parked.insert(w, false), bed: self.bed.insert(w, Bed::Unset), place: self.after(w), seen: self.seen.insert(w, self.seen[w].forgotten()), ..self.go(w, Pc::Exit1) },
            Step::WokenStays => State { limited: self.limited + 1, ..self.go(w, Pc::Limited) },
            Step::WokenLeaves => self.go(w, Pc::Exit1),
            Step::WriteResting => State { resting: Some(w), ..self.go(w, Pc::RestSet) },
            Step::AllAsleep => self.go(w, Pc::Rest),
            Step::NotAll => self.go(w, Pc::RestClear),
            Step::RestEnds => State { token: self.token.insert(w, false), parked: self.parked.insert(w, false), bed: self.bed.insert(w, Bed::Unset), place: self.after(w), seen: self.seen.insert(w, self.seen[w].forgotten()), ..self.go(w, Pc::RestClear) },
            Step::ClearResting => State { resting: None, ..self.go(w, Pc::Watch) },
            Step::Leave => self.go(w, Pc::ExitCounted),
            Step::Uncount => State { limited: (self.limited - 1) as nat, ..self.go(w, Pc::Exit1) },
            Step::ClearBit => State { asleep: self.asleep.remove(w), seen: self.seen.insert(w, self.seen[w].forgotten()), ..self.go(w, Pc::Exit2) },
            Step::SeeResting => State { resting: None, ..self.go(w, Pc::Poke(self.resting->0)) },
            Step::SeeNoResting => self.go(w, Pc::Exit3),
            Step::DoPoke => self.go(w, Pc::Exit3).notified(self.pc[w]->Poke_0),
            Step::SeeLimited | Step::NoneWatched => self.go(w, Pc::Awake),
            Step::SeeNoLimited => self.go(w, Pc::Exit4),
            Step::SeeDeep(d) => self.go(w, Pc::Wake(d)),
            Step::SeeNoDeep => self.go(w, Pc::Awake),
            Step::DoWake => self.go(w, Pc::Awake).notified(self.pc[w]->Wake_0),
            Step::SeeEmpty => State { seen: self.seen.insert(w, Seen { queue: true, ..self.seen[w] }), ..self },
            Step::SeeBit => State { seen: self.seen.insert(w, Seen { bit: true, ..self.seen[w] }), ..self },
            Step::OwnPush => State { waiting: self.waiting.insert(w, true), ..self },
            Step::OwnClear => State { asleep: self.asleep.remove(w), ..self },
            Step::Push => State { waiting: self.waiting.insert(w, true), made: self.made + 1, owed: self.owed.insert(self.made, Owed::Tell(w)), ..self },
            Step::Settle(i) => State { asleep: self.asleep.remove(w), owed: self.owed.insert(i, if self.asleep.contains(w) { Owed::Wake(w) } else { Owed::Done }), ..self },
            Step::Found => State { searching: self.searching.remove(w), seen: self.seen.insert(w, Seen { quiet: true, ..self.seen[w] }), ..self },
            Step::Aim => State { searching: self.searching.insert(w), made: self.made + 1, owed: self.owed.insert(self.made, Owed::Try(w)), ..self },
            Step::Hit(i, a) => State {
                asked: if a is Some { self.asks(self.owed[a->0]) } else { self.asked },
                asleep: self.asleep.remove(w),
                owed: (if a is Some { self.owed.insert(a->0, Owed::Done) } else { self.owed }).insert(i, Owed::Wake(w)),
                ..self
            },
            Step::Miss(i) => State { owed: self.owed.insert(i, Owed::Done), ..self },
            Step::Unsearch => State { searching: self.searching.remove(w), ..self },
            Step::Add => State { used: self.used + 1, made: self.made + 2, owed: self.owed.insert(self.made, Owed::Attend).insert(self.made + 1, Owed::Use), ..self },
            Step::Remove(i) => State { used: (self.used - 1) as nat, owed: self.owed.insert(i, Owed::Done), ..self },
            Step::SeeWaiter(i) | Step::SeeNoUse(i) | Step::Join(i, _) => State { owed: self.owed.insert(i, Owed::Done), ..self },
            Step::SeeSearch(i) | Step::SeeNobody(i) => State { asked: self.asks(self.owed[i]), owed: self.owed.insert(i, Owed::Done), ..self },
            Step::Pile(k) => if k >= 2 {
                State { movable: self.movable.insert(w, k), made: self.made + 1, owed: self.owed.insert(self.made, Owed::Offer(w)), ..self }
            } else { State { movable: self.movable.insert(w, k), behind: if self.movable[w] == 0 { self.behind.insert(w, false) } else { self.behind }, ..self } },
            Step::Behind => State { behind: self.behind.insert(w, true), made: self.made + 1, owed: self.owed.insert(self.made, Owed::Offer(w)), ..self },
            Step::Taken(k) => State { movable: self.movable.insert(w, k), behind: if k == 0 { self.behind.insert(w, false) } else { self.behind }, ..self },
            Step::SeeOffer(i) => State { owed: self.owed.insert(i, Owed::Offered(w)), ..self },
            Step::Offers(i) => State { offered: self.offered.insert(w), owed: self.owed.insert(i, Owed::Offered(w)), ..self },
            Step::Withdraw => State { offered: self.offered.remove(w), ..self },
            Step::SeeOffers => State { saw: self.saw.insert(w, Set::range(0, self.n).filter(|v: nat| !self.offered.contains(v))), ..self },
            Step::SeeNone(v) => State { saw: self.saw.insert(w, self.saw[w].insert(v)), ..self },
            Step::DoCall(i) => State { owed: self.owed.insert(i, Owed::Done), ..self }.notified(w),
            Step::Emptied => State { waiting: self.waiting.insert(w, false), ..self },
            Step::Told => self.notified(w),
        }
    }

    // A worker that will give somebody a limit, or a sleeper that is told to take one.
    pub open spec fn pending(self, w: nat) -> bool {
        w < self.n && match self.pc[w] {
            Pc::Direct | Pc::DeepOver | Pc::Woken | Pc::Exit1 | Pc::Exit2 | Pc::Poke(_) | Pc::Exit3 | Pc::Exit4 => true,
            Pc::Deep | Pc::Rest => self.token[w],
            Pc::Wake(d) => self.pc[d] is Deep,
            _ => false,
        }
    }
    pub open spec fn somebody_pending(self) -> bool { exists|w: nat| #[trigger] self.pending(w) }

    // Its token is set, or somebody will set it.
    pub open spec fn helped(self, w: nat) -> bool {
        self.token[w] || exists|i: nat| i < self.made && #[trigger] self.owed[i] == Owed::Wake(w)
    }
    pub open spec fn untold(self, w: nat) -> bool { exists|i: nat| i < self.made && #[trigger] self.owed[i] == Owed::Tell(w) }
    // No wake is lost. The bit is set before the look into the queue, and a task is added
    // before the look at the bit.
    pub open spec fn informed(self) -> bool {
        &&& forall|w: nat| w < self.n ==> #[trigger] self.seen.dom().contains(w) && self.waiting.dom().contains(w)
        &&& self.owed.dom() == Set::<nat>::range(0, self.made)
        &&& self.used == uses(self.made, self.owed).len()
        &&& forall|w: nat| #[trigger] self.searching.contains(w) ==> w < self.n
        &&& forall|w: nat| #[trigger] self.asleep.contains(w) ==> w < self.n
        &&& forall|w: nat| #[trigger] self.searching.contains(w) && self.asleep.contains(w) && self.seen[w].quiet ==> self.aimed(w)
        &&& forall|w: nat| w < self.n && #[trigger] self.seen[w].bit && !self.asleep.contains(w) ==> self.helped(w)
        &&& forall|w: nat| w < self.n && (#[trigger] self.seen[w]).queue && self.waiting[w] ==> self.helped(w) || self.untold(w) || !self.asleep.contains(w)
        &&& forall|w: nat| w < self.n && (#[trigger] self.place[w] == Place::Bell || self.place[w] == Place::Queue) ==> self.seen[w].is_ready()
        &&& forall|w: nat| w < self.n && #[trigger] self.place[w] == Place::Trying && !(self.pc[w] is Awake) ==> self.seen[w].is_ready()
    }
    pub open spec fn aimed(self, w: nat) -> bool { exists|i: nat| i < self.made && #[trigger] self.owed[i] == Owed::Try(w) }

    // Free to run a long turn, or past the look at resting.
    pub open spec fn missed_resting(pc: Pc) -> bool {
        pc is Awake || pc is Exit3 || pc is Exit4 || pc is Wake || pc is Poke
    }

    // Who waits in the event queue.
    pub open spec fn served(self) -> bool {
        &&& forall|w: nat| w < self.n ==> #[trigger] self.place.dom().contains(w)
        &&& forall|w: nat| w < self.n && (#[trigger] self.place[w] == Place::Bell || self.place[w] == Place::Queue) ==> sleeps(self.pc[w])
        &&& forall|w: nat| w < self.n && #[trigger] self.place[w] == Place::Trying ==> sleeps(self.pc[w]) || self.pc[w] is Awake
        &&& forall|w: nat| w < self.n && #[trigger] self.place[w] == Place::Looking ==> self.pc[w] is Awake
        &&& forall|w: nat| w < self.n && has_role(#[trigger] self.place[w]) ==> self.role == Some(w)
        &&& self.role is Some ==> self.role->0 < self.n && has_role(self.place[self.role->0])
        &&& self.used > self.attending() && self.role is None && self.n > 0 ==> self.noticed()
    }
    // Threads that have added something, and have to look whether somebody waits for it.
    pub open spec fn attending(self) -> nat { attends(self.made, self.owed).len() }
    // Somebody will still look at used and at the role: a worker that is not parked, one that
    // is told, or one whom a thread is about to tell.
    pub open spec fn notices(self, w: nat) -> bool { self.place[w] == Place::Out || self.place[w] == Place::Trying || self.helped(w) || self.aimed(w) }
    pub open spec fn noticed(self) -> bool {
        exists|w: nat| w < self.n && #[trigger] self.notices(w)
    }
    // Whether others may take a task of this queue.
    pub open spec fn spare(self, w: nat) -> bool { self.movable[w] >= 2 || self.behind[w] && self.movable[w] >= 1 }
    // Whoever owes this has looked at the sleepers.
    pub open spec fn asks(self, what: Owed) -> Set<(nat, nat)> {
        if what is Offered { self.asked + Set::range(0, self.n).map(|z: nat| (what->Offered_0, z)) } else { self.asked }
    }
    pub open spec fn unoffered(self, w: nat) -> bool { exists|i: nat| i < self.made && #[trigger] self.owed[i] == Owed::Offer(w) }
    pub open spec fn unasked(self, w: nat) -> bool { exists|i: nat| i < self.made && #[trigger] self.owed[i] == Owed::Offered(w) }
    // Spare work and sleepers do not miss each other.
    pub open spec fn shown(self) -> bool {
        &&& forall|w: nat| w < self.n ==> #[trigger] self.movable.dom().contains(w) && self.behind.dom().contains(w) && self.saw.dom().contains(w)
        &&& forall|w: nat| #[trigger] self.offered.contains(w) ==> w < self.n
        &&& forall|w: nat| w < self.n && #[trigger] self.spare(w) ==> self.offered.contains(w) || self.unoffered(w)
        &&& forall|z: nat, w: nat| z < self.n && w < self.n && #[trigger] self.saw[z].contains(w) && self.spare(w)
            ==> self.unoffered(w) || self.unasked(w) || self.asked.contains((w, z)) || !self.asleep.contains(z)
    }
    pub open spec fn ringing(self, w: nat) -> bool {
        self.rung[w] || exists|i: nat| i < self.made && (#[trigger] self.owed[i] == Owed::Ring(w) || self.owed[i] == Owed::RingAt(w, self.in_queue[w]))
    }
    // Where each worker waits, and who rings there.
    pub open spec fn bedded(self) -> bool {
        &&& forall|w: nat| w < self.n ==> #[trigger] self.parked.dom().contains(w) && self.bed.dom().contains(w) && self.in_queue.dom().contains(w) && self.rung.dom().contains(w)
        &&& forall|w: nat| w < self.n && #[trigger] self.parked[w] ==> self.bed[w] is Waits && !self.token[w]
        &&& forall|w: nat| w < self.n && !(#[trigger] self.bed[w] is Unset) ==> (self.place[w] == Place::Bell || self.place[w] == Place::Queue) && self.in_queue[w] == (self.place[w] == Place::Queue)
        &&& forall|w: nat| w < self.n && #[trigger] self.bed[w] is Waits ==> self.parked[w] || self.token[w] && self.ringing(w)
    }
    pub open spec fn inv(self) -> bool { self.informed() && self.served() && self.watching() && self.bedded() && self.shown() }
    // Who looks after a long turn.
    pub open spec fn watching(self) -> bool {
        &&& forall|w: nat| w < self.n ==> #[trigger] self.pc.dom().contains(w)
        &&& forall|w: nat| w < self.n ==> #[trigger] self.token.dom().contains(w)
        &&& self.limited == members(self.n, self.pc).len()
        &&& forall|w: nat| w < self.n ==> (#[trigger] self.deep.contains(w) <==> (self.pc[w] is DeepSet || self.pc[w] is Deep || self.pc[w] is DeepOver || self.pc[w] is Direct))
        &&& !self.watched ==> forall|w: nat| !#[trigger] self.deep.contains(w)
        &&& forall|w: nat| #[trigger] self.deep.contains(w) ==> w < self.n
        &&& forall|w: nat| w < self.n && #[trigger] self.pc[w] is Wake ==> self.pc[w]->Wake_0 < self.n
        &&& forall|w: nat| w < self.n && #[trigger] self.pc[w] is Poke ==> self.pc[w]->Poke_0 < self.n
        &&& self.resting is Some ==> self.resting->0 < self.n && self.watched
        &&& forall|w: nat| w < self.n ==> (#[trigger] sole(self.pc[w]) <==> self.watcher == Some(w))
        &&& self.watcher is Some ==> self.watcher->0 < self.n
        &&& forall|w: nat| w < self.n && (Self::missed_resting(#[trigger] self.pc[w]) || self.pc[w] is Exit2) ==> !self.asleep.contains(w)
        &&& forall|r: nat| r < self.n && (#[trigger] self.pc[r] is Rest || self.pc[r] is RestSet) && !self.token[r] ==> self.rest_is_safe(r)
        &&& (exists|s: nat| s < self.n && #[trigger] self.pc[s] is Deep && !self.token[s]) ==> self.limited > 0 || self.somebody_pending()
    }
    pub open spec fn rest_is_safe(self, r: nat) -> bool {
        ||| exists|p: nat| p < self.n && #[trigger] self.pc[p] == Pc::Poke(r)
        ||| self.resting == Some(r) && (self.pc[r] is Rest ==> forall|v: nat| v < self.n ==> !Self::missed_resting(#[trigger] self.pc[v]))
    }
}

proof fn moved(n: nat, pc: Map<nat, Pc>, w: nat, to: Pc)
    requires w < n,
    ensures
        counted(to) && !counted(pc[w]) ==> members(n, pc.insert(w, to)).len() == members(n, pc).len() + 1,
        !counted(to) && counted(pc[w]) ==> members(n, pc.insert(w, to)).len() + 1 == members(n, pc).len(),
        counted(to) == counted(pc[w]) ==> members(n, pc.insert(w, to)) =~= members(n, pc),
{
    let a = members(n, pc);
    let b = members(n, pc.insert(w, to));
    if counted(to) && !counted(pc[w]) { assert(b =~= a.insert(w)); assert(!a.contains(w)); }
    if !counted(to) && counted(pc[w]) { assert(a =~= b.insert(w)); assert(!b.contains(w)); }
    if counted(to) == counted(pc[w]) { assert(a =~= b); }
}

pub proof fn names_in(s: State, w: nat)
    requires s.inv(), w < s.n,
    ensures
        s.pc.dom().contains(w), s.place.dom().contains(w), s.token.dom().contains(w), s.seen.dom().contains(w), s.waiting.dom().contains(w),
        s.parked.dom().contains(w), s.bed.dom().contains(w), s.in_queue.dom().contains(w), s.rung.dom().contains(w), s.saw.dom().contains(w), s.movable.dom().contains(w),
        s.owed.dom() == Set::<nat>::range(0, s.made), s.parked[w] ==> !s.token[w] && s.bed[w] is Waits,
{
    assert(s.pc.dom().contains(w));
    assert(s.place.dom().contains(w));
    assert(s.token.dom().contains(w));
    assert(s.seen.dom().contains(w));
    assert(s.parked.dom().contains(w));
    assert(s.movable.dom().contains(w));
}
// Steps that change no token. Only MakeBed changes where a worker waits.
pub open spec fn keeps_tokens(step: Step) -> bool {
    !(step is TryPark || step is DeepEnds || step is RestEnds || step is PlainEnds || step is LimitedEnds
        || step is DoPoke || step is DoWake || step is Told || step is DoCall)
}
proof fn same_tokens(s: State, w: nat, step: Step)
    ensures ({
        let t = s.next(w, step);
        (keeps_tokens(step) ==> t.token == s.token && t.parked == s.parked) && (!(step is MakeBed) ==> t.in_queue == s.in_queue)
    }),
{
}

pub proof fn preserved(s: State, w: nat, step: Step)
    requires s.inv(), s.can(w, step),
    ensures s.next(w, step).inv(),
        keeps_tokens(step) ==> s.next(w, step).token == s.token && s.next(w, step).parked == s.parked,
        !(step is MakeBed) ==> s.next(w, step).in_queue == s.in_queue,
{
    hide(State::informed);
    hide(State::bedded);
    hide(State::shown);
    hide(State::served);
    hide(State::can);
    hide(State::next);
    queue(s, w, step);
    told_or_seen(s, w, step);
    others_watch(s, w, step);
    rings(s, w, step);
    offers(s, w, step);
    same_tokens(s, w, step);
}

// A set token reaches its worker: whoever set it has to ring, and rings where the worker is.
proof fn rings(s: State, w: nat, step: Step)
    requires s.inv(), s.can(w, step),
    ensures s.next(w, step).bedded(),
{
    hide(State::watching);
    hide(State::informed);
    hide(State::served);
    hide(State::shown);
    beds(s, w, step);
    let t = s.next(w, step);
    others_stay(s, w, step);
    told_ones(s, w, step);
    assert(s.parked.dom().contains(w));
    assert forall|v: nat| v < t.n && #[trigger] t.bed[v] is Waits && !t.parked[v] implies t.token[v] && t.ringing(v) by {
        assert(s.parked.dom().contains(v));
        if s.parked[v] { assert(t.owed[s.made] == Owed::Ring(v)); }
        else { still_ringing(s, w, step, v); }
    }
}
proof fn beds(s: State, w: nat, step: Step)
    requires s.inv(), s.can(w, step),
    ensures ({
        let t = s.next(w, step);
        &&& t.n == s.n
        &&& forall|v: nat| v < t.n ==> #[trigger] t.parked.dom().contains(v) && t.bed.dom().contains(v) && t.in_queue.dom().contains(v) && t.rung.dom().contains(v)
        &&& forall|v: nat| v < t.n && #[trigger] t.parked[v] ==> t.bed[v] is Waits && !t.token[v]
        &&& forall|v: nat| v < t.n && !(#[trigger] t.bed[v] is Unset) ==> (t.place[v] == Place::Bell || t.place[v] == Place::Queue) && t.in_queue[v] == (t.place[v] == Place::Queue)
    }),
{
    hide(State::watching);
    hide(State::informed);
    hide(State::shown);
    let t = s.next(w, step);
    others_stay(s, w, step);
    told_ones(s, w, step);
    assert(s.parked.dom().contains(w));
    assert forall|v: nat| v < t.n implies #[trigger] t.parked.dom().contains(v) && t.bed.dom().contains(v) && t.in_queue.dom().contains(v) && t.rung.dom().contains(v) by { assert(s.parked.dom().contains(v)); }
    assert forall|v: nat| v < t.n && !(#[trigger] t.bed[v] is Unset) implies (t.place[v] == Place::Bell || t.place[v] == Place::Queue) && t.in_queue[v] == (t.place[v] == Place::Queue) by {
        if v != w { assert(t.bed[v] == s.bed[v]); }
    }
}
proof fn still_ringing(s: State, w: nat, step: Step, v: nat)
    requires s.inv(), s.can(w, step), v < s.n, s.bed[v] is Waits, !s.parked[v], s.next(w, step).bed[v] is Waits,
    ensures s.next(w, step).ringing(v), s.next(w, step).token[v],
{
    hide(State::watching);
    let t = s.next(w, step);
    others_stay(s, w, step);
    told_ones(s, w, step);
    assert(s.token[v] && s.ringing(v));
    assert(t.in_queue[v] == s.in_queue[v]);
    if s.rung[v] { return; }
    let i = choose|i: nat| i < s.made && (#[trigger] s.owed[i] == Owed::Ring(v) || s.owed[i] == Owed::RingAt(v, s.in_queue[v]));
    assert(s.owed.dom().contains(i));
    if step == Step::SeeBed(i) { assert(t.owed[i] == Owed::RingAt(v, t.in_queue[v])); }
    else if step == Step::DoRing(i) { assert(t.rung[v]); }
    else { assert(t.owed[i] == s.owed[i]); }
}
// Whose token a step sets.
proof fn told_ones(s: State, w: nat, step: Step)
    requires s.inv(), s.can(w, step),
    ensures step is DoPoke ==> s.pc[w]->Poke_0 < s.n, step is DoWake ==> s.pc[w]->Wake_0 < s.n,
{
}
// Work becomes spare only together with somebody who has to show it.
proof fn offers(s: State, w: nat, step: Step)
    requires s.inv(), s.can(w, step),
    ensures s.next(w, step).shown(),
{
    hide(State::watching);
    hide(State::informed);
    hide(State::served);
    hide(State::bedded);
    let t = s.next(w, step);
    others_stay(s, w, step);
    assert(s.movable.dom().contains(w));
    assert forall|v: nat| v < t.n implies #[trigger] t.movable.dom().contains(v) && t.behind.dom().contains(v) && t.saw.dom().contains(v) by { assert(s.movable.dom().contains(v)); }
    assert forall|v: nat| v < t.n && #[trigger] t.spare(v) implies t.offered.contains(v) || t.unoffered(v) by {
        now_spare(s, w, step, v);
        if s.spare(v) && !s.offered.contains(v) { still_unoffered(s, w, step, v); }
    }
    assert forall|z: nat, v: nat| z < t.n && v < t.n && #[trigger] t.saw[z].contains(v) && t.spare(v)
        implies t.unoffered(v) || t.unasked(v) || t.asked.contains((v, z)) || !t.asleep.contains(z) by {
        now_spare(s, w, step, v);
        assert(s.saw.dom().contains(z)) by { assert(s.movable.dom().contains(z)); }
        if t.unoffered(v) { }
        else if step is SeeOffers && z == w { still_unoffered(s, w, step, v); }
        else if step is Enter && z == w { }
        else if step is SeeNone && z == w && v == step->SeeNone_0 { }
        else { still_shown(s, w, step, z, v); }
    }
}
// What was not spare before has somebody who owes.
proof fn now_spare(s: State, w: nat, step: Step, v: nat)
    requires s.inv(), s.can(w, step), v < s.n, s.next(w, step).spare(v),
    ensures s.spare(v) || s.next(w, step).unoffered(v),
{
    hide(State::watching);
    hide(State::informed);
    hide(State::served);
    hide(State::bedded);
    let t = s.next(w, step);
    assert(s.movable.dom().contains(w) && s.movable.dom().contains(v));
    if step is Pile || step is Behind { if v == w { assert(t.owed[s.made] == Owed::Offer(v) || s.spare(v)); } }
}
proof fn still_unoffered(s: State, w: nat, step: Step, v: nat)
    requires s.inv(), s.can(w, step), v < s.n, s.unoffered(v),
    ensures s.next(w, step).unoffered(v) || v == w && (step is SeeOffer || step is Offers) && s.next(w, step).offered.contains(v) && s.next(w, step).unasked(v),
{
    hide(State::watching);
    hide(State::served);
    hide(State::bedded);
    let t = s.next(w, step);
    let i = choose|i: nat| i < s.made && #[trigger] s.owed[i] == Owed::Offer(v);
    assert(s.owed.dom().contains(i));
    if step == Step::SeeOffer(i) || step == Step::Offers(i) { assert(t.owed[i] == Owed::Offered(v)); } else { assert(t.owed[i] == Owed::Offer(v)); }
}
proof fn still_shown(s: State, w: nat, step: Step, z: nat, v: nat)
    requires
        s.inv(), s.can(w, step), z < s.n, v < s.n, s.spare(v), s.saw[z].contains(v), !(step is Enter && z == w),
    ensures ({ let t = s.next(w, step); t.unoffered(v) || t.unasked(v) || t.asked.contains((v, z)) || !t.asleep.contains(z) }),
{
    hide(State::watching);
    hide(State::served);
    hide(State::bedded);
    let t = s.next(w, step);
    if s.unoffered(v) { still_unoffered(s, w, step, v); }
    else if s.unasked(v) {
        let i = choose|i: nat| i < s.made && #[trigger] s.owed[i] == Owed::Offered(v);
        assert(s.owed.dom().contains(i));
        let paid = step == Step::SeeSearch(i) || step == Step::SeeNobody(i) || step is Hit && step->Hit_1 == Some(i);
        if paid {
            assert(Set::range(0, s.n).contains(z));
            assert(Set::range(0, s.n).map(|z: nat| (v, z)).contains((v, z)));
            assert(t.asked.contains((v, z)));
        } else if step is Join && step->Join_0 == i {
            assert(t.owed[step->Join_1] == Owed::Offered(v));
        } else { assert(t.owed[i] == Owed::Offered(v)); }
    }
}
// Spare work and a worker that sleeps by the rules: the work is announced after the look of the
// worker, and whoever announces it looks at the sleepers after that. So it sees this one, unless
// somebody has called it already.
pub proof fn spare_work_is_shown(s: State, z: nat, w: nat)
    requires s.inv(), z < s.n, w < s.n, s.place[z] == Place::Bell || s.place[z] == Place::Queue, s.saw[z].contains(w), s.spare(w),
    ensures s.helped(z) || s.unoffered(w) || s.unasked(w) || s.asked.contains((w, z)),
{
    assert(s.seen[z].is_ready());
    if !s.asleep.contains(z) { assert(s.helped(z)); }
}

// While the token of a worker is set and it waits, it was rung there, or somebody will ring.
pub proof fn no_ring_is_lost(s: State, w: nat)
    requires s.inv(), w < s.n, s.bed[w] is Waits, s.token[w],
    ensures s.ringing(w), s.in_queue[w] == (s.place[w] == Place::Queue),
{
    assert(!s.parked[w]);
}

proof fn others_watch(s: State, w: nat, step: Step)
    requires s.inv(), s.can(w, step),
    ensures s.next(w, step).watching(),
{
    hide(State::informed);
    hide(State::bedded);
    hide(State::shown);
    hide(State::served);
    hide(State::can);
    hide(State::next);
    let t = s.next(w, step);
    limits(s, w, step);
    one_watcher(s, w, step);
    assert forall|r: nat| r < t.n && (#[trigger] t.pc[r] is Rest || t.pc[r] is RestSet) && !t.token[r] implies t.rest_is_safe(r) by {
        rest(s, w, step, r);
    }
    if exists|d: nat| d < t.n && #[trigger] t.pc[d] is Deep && !t.token[d] { deep(s, w, step); }
}
// Who counts, and whose bits are set.
proof fn limits(s: State, w: nat, step: Step)
    requires s.inv(), s.can(w, step),
    ensures ({
        let t = s.next(w, step);
        &&& t.n == s.n
        &&& forall|v: nat| v < t.n ==> #[trigger] t.pc.dom().contains(v)
        &&& forall|v: nat| v < t.n ==> #[trigger] t.token.dom().contains(v)
        &&& t.limited == members(t.n, t.pc).len()
        &&& forall|v: nat| v < t.n ==> (#[trigger] t.deep.contains(v) <==> (t.pc[v] is DeepSet || t.pc[v] is Deep || t.pc[v] is DeepOver || t.pc[v] is Direct))
        &&& !t.watched ==> forall|v: nat| !#[trigger] t.deep.contains(v)
        &&& forall|v: nat| #[trigger] t.deep.contains(v) ==> v < t.n
        &&& forall|v: nat| v < t.n && (State::missed_resting(#[trigger] t.pc[v]) || t.pc[v] is Exit2) ==> !t.asleep.contains(v)
    }),
{
    hide(State::informed);
    hide(State::bedded);
    hide(State::shown);
    hide(State::served);
    let t = s.next(w, step);
    others_stay(s, w, step);
    assert(s.token.dom().contains(w));
    moved(s.n, s.pc, w, t.pc[w]);
}
proof fn one_watcher(s: State, w: nat, step: Step)
    requires s.inv(), s.can(w, step),
    ensures ({
        let t = s.next(w, step);
        &&& forall|v: nat| v < t.n && #[trigger] t.pc[v] is Wake ==> t.pc[v]->Wake_0 < t.n
        &&& forall|v: nat| v < t.n && #[trigger] t.pc[v] is Poke ==> t.pc[v]->Poke_0 < t.n
        &&& t.resting is Some ==> t.resting->0 < t.n && t.watched
        &&& forall|v: nat| v < t.n ==> (#[trigger] sole(t.pc[v]) <==> t.watcher == Some(v))
        &&& t.watcher is Some ==> t.watcher->0 < t.n
    }),
{
    hide(State::informed);
    hide(State::bedded);
    hide(State::shown);
    hide(State::served);
    let t = s.next(w, step);
    others_stay(s, w, step);
    assert forall|v: nat| v < t.n implies (#[trigger] sole(t.pc[v]) <==> t.watcher == Some(v)) by {
        assert(sole(s.pc[v]) <==> s.watcher == Some(v));
        assert(sole(s.pc[w]) <==> s.watcher == Some(w));
        if v != w { assert(t.pc[v] == s.pc[v]); }
    }
}

// A task in the queue of a worker that sleeps has somebody who knows about it.
proof fn told_or_seen(s: State, w: nat, step: Step)
    requires s.inv(), s.can(w, step),
    ensures s.next(w, step).informed(),
{
    hide(State::can);
    hide(State::next);
    hide(State::watching);
    hide(State::bedded);
    hide(State::shown);
    hide(State::served);
    names(s, w, step);
    counted_uses(s, w, step);
    bits(s, w, step);
    queues(s, w, step);
    searchers(s, w, step);
    parked(s, w, step);
}
// Which maps have which names.
proof fn names(s: State, w: nat, step: Step)
    requires s.inv(), s.can(w, step),
    ensures ({
        let t = s.next(w, step);
        &&& t.n == s.n
        &&& forall|v: nat| v < t.n ==> #[trigger] t.seen.dom().contains(v) && t.waiting.dom().contains(v)
        &&& t.owed.dom() == Set::<nat>::range(0, t.made)
        &&& forall|v: nat| #[trigger] t.searching.contains(v) ==> v < t.n
        &&& forall|v: nat| #[trigger] t.asleep.contains(v) ==> v < t.n
    }),
{
    hide(State::watching);
    hide(State::bedded);
    hide(State::shown);
    hide(State::served);
    let t = s.next(w, step);
    assert(t.owed.dom() =~= Set::<nat>::range(0, t.made));
    assert forall|v: nat| v < t.n implies #[trigger] t.seen.dom().contains(v) && t.waiting.dom().contains(v) by { assert(s.seen.dom().contains(v)); }
}
proof fn bits(s: State, w: nat, step: Step)
    requires s.inv(), s.can(w, step),
    ensures ({ let t = s.next(w, step); forall|v: nat| v < t.n && #[trigger] t.seen[v].bit && !t.asleep.contains(v) ==> t.helped(v) }),
{
    hide(State::watching);
    hide(State::bedded);
    hide(State::shown);
    hide(State::served);
    let t = s.next(w, step);
    assert(s.seen.dom().contains(w));
    assert forall|v: nat| v < t.n && #[trigger] t.seen[v].bit && !t.asleep.contains(v) implies t.helped(v) by {
        if s.seen[v].bit && !s.asleep.contains(v) { still_helped(s, w, step, v); }
        else if step is Settle { assert(t.owed[step->Settle_0] == Owed::Wake(v)); }
        else if step is Hit { assert(t.owed[step->Hit_0] == Owed::Wake(v)); }
    }
}
proof fn queues(s: State, w: nat, step: Step)
    requires s.inv(), s.can(w, step),
    ensures ({ let t = s.next(w, step); forall|v: nat| v < t.n && (#[trigger] t.seen[v]).queue && t.waiting[v] ==> t.helped(v) || t.untold(v) || !t.asleep.contains(v) }),
{
    hide(State::watching);
    hide(State::bedded);
    hide(State::shown);
    hide(State::served);
    let t = s.next(w, step);
    assert(s.seen.dom().contains(w));
    assert(s.waiting.dom().contains(w));
    assert forall|v: nat| v < t.n && (#[trigger] t.seen[v]).queue && t.waiting[v] implies t.helped(v) || t.untold(v) || !t.asleep.contains(v) by {
        if step is Push && v == w { assert(t.owed[s.made] == Owed::Tell(v)); }
        else if s.seen[v].queue && s.waiting[v] {
            if s.helped(v) { still_helped(s, w, step, v); }
            else if s.untold(v) {
                let i = choose|i: nat| i < s.made && #[trigger] s.owed[i] == Owed::Tell(v);
                assert(s.owed.dom().contains(i));
                if !(step == Step::Settle(i)) { assert(t.owed[i] == Owed::Tell(v)); }
            }
        }
    }
}
proof fn searchers(s: State, w: nat, step: Step)
    requires s.inv(), s.can(w, step),
    ensures ({ let t = s.next(w, step); forall|v: nat| #[trigger] t.searching.contains(v) && t.asleep.contains(v) && t.seen[v].quiet ==> t.aimed(v) }),
{
    hide(State::watching);
    hide(State::bedded);
    hide(State::shown);
    hide(State::served);
    let t = s.next(w, step);
    assert(s.seen.dom().contains(w));
    assert forall|v: nat| #[trigger] t.searching.contains(v) && t.asleep.contains(v) && t.seen[v].quiet implies t.aimed(v) by {
        if step is Aim && v == w { assert(t.owed[s.made] == Owed::Try(v)); } else { still_aimed(s, w, step, v); }
    }
}
proof fn parked(s: State, w: nat, step: Step)
    requires s.inv(), s.can(w, step),
    ensures ({
        let t = s.next(w, step);
        &&& forall|v: nat| v < t.n && (#[trigger] t.place[v] == Place::Bell || t.place[v] == Place::Queue) ==> t.seen[v].is_ready()
        &&& forall|v: nat| v < t.n && #[trigger] t.place[v] == Place::Trying && !(t.pc[v] is Awake) ==> t.seen[v].is_ready()
    }),
{
    let t = s.next(w, step);
    others_stay(s, w, step);
    assert(s.pc.dom().contains(w) && s.place.dom().contains(w) && s.seen.dom().contains(w));
}
// A step changes where its worker is, and no other.
proof fn others_stay(s: State, w: nat, step: Step)
    requires s.inv(), s.can(w, step),
    ensures ({
        let t = s.next(w, step);
        &&& t.n == s.n && t.watched == s.watched
        &&& t.pc =~= s.pc.insert(w, t.pc[w]) && t.place =~= s.place.insert(w, t.place[w]) && t.seen =~= s.seen.insert(w, t.seen[w]) && t.bed =~= s.bed.insert(w, t.bed[w]) && t.saw =~= s.saw.insert(w, t.saw[w])
        &&& s.saw.dom().contains(w) && s.bed.dom().contains(w) && s.pc.dom().contains(w) && s.place.dom().contains(w) && s.seen.dom().contains(w)
    }),
{
    assert(s.seen.dom().contains(w));
    assert(s.place.dom().contains(w));
    assert(s.pc.dom().contains(w));
    assert(s.parked.dom().contains(w));
    assert(s.movable.dom().contains(w));
}
proof fn counted_uses(s: State, w: nat, step: Step)
    requires s.inv(), s.can(w, step),
    ensures ({ let t = s.next(w, step); t.used == uses(t.made, t.owed).len() }),
{
    let t = s.next(w, step);
    let a = uses(s.made, s.owed);
    let b = uses(t.made, t.owed);
    match step {
        Step::Add => { assert(b =~= a.insert(s.made + 1)); assert(!a.contains(s.made + 1)); },
        Step::Remove(i) => { assert(a =~= b.insert(i)); assert(!b.contains(i)); },
        _ => { assert(b =~= a); },
    }
}
proof fn some_use(s: State, i: nat)
    requires s.inv(), i < s.made, s.owed[i] is Use,
    ensures s.used > 0,
{
    let a = uses(s.made, s.owed);
    assert(a.contains(i));
    assert(a.remove(i).len() + 1 == a.len());
}
proof fn still_aimed(s: State, w: nat, step: Step, v: nat)
    requires s.inv(), s.can(w, step), v < s.n, s.aimed(v),
    ensures s.next(w, step).aimed(v) || v == w && (step is Hit || step is Miss),
{
    let t = s.next(w, step);
    let i = choose|i: nat| i < s.made && #[trigger] s.owed[i] == Owed::Try(v);
    assert(s.owed.dom().contains(i));
    if step is Hit && step->Hit_0 == i || step == Step::Miss(i) { } else { assert(t.owed[i] == Owed::Try(v)); }
}
proof fn still_helped(s: State, w: nat, step: Step, v: nat)
    requires s.inv(), s.can(w, step), v < s.n, s.helped(v), !(v == w && (step is DeepEnds || step is RestEnds || step is PlainEnds || step is LimitedEnds)),
    ensures s.next(w, step).helped(v),
{
    let t = s.next(w, step);
    assert(s.pc.dom().contains(w) && s.token.dom().contains(w) && s.seen.dom().contains(w));
    if s.token[v] { return; }
    let i = choose|i: nat| i < s.made && #[trigger] s.owed[i] == Owed::Wake(v);
    assert(s.owed.dom().contains(i));
    if step == Step::DoCall(i) { assert(t.token[v]); } else { assert(t.owed[i] == Owed::Wake(v)); }
}

// While a worker sleeps and has a task in its queue: its token is set, somebody has cleared
// its bit and will set the token, or the one who added the task will still look at the bit.
pub proof fn no_wake_is_lost(s: State, w: nat)
    requires s.inv(), w < s.n, s.place[w] == Place::Bell || s.place[w] == Place::Queue, s.waiting[w],
    ensures s.token[w] || exists|i: nat| i < s.made && (#[trigger] s.owed[i] == Owed::Wake(w) || s.owed[i] == Owed::Tell(w)),
{
    assert(s.seen[w].is_ready());
    if s.helped(w) {
        if !s.token[w] { let i = choose|i: nat| i < s.made && #[trigger] s.owed[i] == Owed::Wake(w); assert(s.owed[i] == Owed::Wake(w)); }
    } else {
        assert(s.untold(w));
        let i = choose|i: nat| i < s.made && #[trigger] s.owed[i] == Owed::Tell(w); assert(s.owed[i] == Owed::Tell(w));
    }
}

// Compose the two obligations at any cut through the current wait. RingAt
// for a different bed cannot discharge this wait, even across a timeout.
pub proof fn covered_wait(s: State, w: nat)
    requires s.inv(), w < s.n, s.bed[w] is Waits, s.waiting[w],
    ensures s.in_queue[w] == (s.place[w] == Place::Queue),
        s.untold(w) || (exists|i:nat| i < s.made && #[trigger] s.owed[i] == Owed::Wake(w)) || s.ringing(w),
{
    assert(s.place[w] == Place::Bell || s.place[w] == Place::Queue);
    no_wake_is_lost(s,w);
    if s.token[w] { no_ring_is_lost(s,w); }
    else {
        let i = choose|i:nat| i < s.made && (#[trigger] s.owed[i] == Owed::Wake(w) || s.owed[i] == Owed::Tell(w));
        if s.owed[i] == Owed::Tell(w) { assert(s.untold(w)); }
    }
}

// The role is free only while somebody is not parked.
proof fn queue(s: State, w: nat, step: Step)
    requires s.inv(), s.can(w, step),
    ensures s.next(w, step).served(),
{
    hide(State::watching);
    hide(State::bedded);
    hide(State::shown);
    hide(State::informed);
    kinds(s, w, step);
    one_role(s, w, step);
    let t = s.next(w, step);
    if t.used > t.attending() && t.role is None && t.n > 0 { looked_after(s, w, step); }
}
proof fn one_role(s: State, w: nat, step: Step)
    requires s.inv(), s.can(w, step),
    ensures ({
        let t = s.next(w, step);
        &&& t.n == s.n
        &&& forall|v: nat| v < t.n && has_role(#[trigger] t.place[v]) ==> t.role == Some(v)
        &&& t.role is Some ==> t.role->0 < t.n && has_role(t.place[t.role->0])
    }),
{
    hide(State::watching);
    hide(State::informed);
    hide(State::bedded);
    hide(State::shown);
    others_stay(s, w, step);
}
proof fn looked_after(s: State, w: nat, step: Step)
    requires s.inv(), s.can(w, step), ({ let t = s.next(w, step); t.used > t.attending() && t.role is None }), s.n > 0,
    ensures s.next(w, step).noticed(),
{
    hide(State::watching);
    hide(State::bedded);
    hide(State::shown);
    let t = s.next(w, step);
    counts(s, w, step);
    others_stay(s, w, step);
    if step is EndRole { assert(t.notices(w)); }
    else if step is SeeWaiter { }
    else if step is SeeSearch || step is Miss { still_noticed(s, w, step, w); }
    else if step is SeeNobody { still_noticed(s, w, step, 0); }
    else if step is Hit {
        assert(t.owed[step->Hit_0] == Owed::Wake(w));
        assert(t.notices(w));
    } else {
        let v = choose|v: nat| v < s.n && #[trigger] s.notices(v);
        still_noticed(s, w, step, v);
    }
}
proof fn still_noticed(s: State, w: nat, step: Step, v: nat)
    requires
        s.inv(), s.can(w, step), v < s.n, s.role is None, s.next(w, step).role is None, !(step is Hit),
        step is SeeSearch || step is Miss ==> v == w,
        !(step is SeeSearch || step is SeeNobody || step is Miss) ==> s.notices(v),
        step is SeeUnused ==> s.used > 0,
    ensures s.next(w, step).notices(v),
{
    hide(State::watching);
    hide(State::bedded);
    hide(State::shown);
    let t = s.next(w, step);
    others_stay(s, w, step);
    assert(s.place.dom().contains(v) && s.seen.dom().contains(v));
    if t.place[v] == Place::Out || t.place[v] == Place::Trying { return; }
    if s.place[v] == Place::Bell && !s.asleep.contains(v) { assert(s.seen[v].bit); assert(s.helped(v)); }
    if s.helped(v) { still_helped(s, w, step, v); } else { still_aimed(s, w, step, v); }
}
// Where a worker is fits to what it does.
proof fn kinds(s: State, w: nat, step: Step)
    requires s.inv(), s.can(w, step),
    ensures ({
        let t = s.next(w, step);
        &&& forall|v: nat| v < t.n && (#[trigger] t.place[v] == Place::Bell || t.place[v] == Place::Queue) ==> sleeps(t.pc[v])
        &&& forall|v: nat| v < t.n && #[trigger] t.place[v] == Place::Trying ==> sleeps(t.pc[v]) || t.pc[v] is Awake
        &&& forall|v: nat| v < t.n && #[trigger] t.place[v] == Place::Looking ==> t.pc[v] is Awake
    }),
{
    hide(State::watching);
    hide(State::bedded);
    hide(State::shown);
    hide(State::informed);
    hide(State::bedded);
    hide(State::shown);
    others_stay(s, w, step);
}
// If the claim about the event queue is about more than before, then it is one of the steps
// that see somebody.
proof fn counts(s: State, w: nat, step: Step)
    requires s.inv(), s.can(w, step), s.next(w, step).used > s.next(w, step).attending(),
    ensures s.used > s.attending() || step is SeeWaiter || step is SeeSearch || step is SeeNobody || step is Hit,
{
    let t = s.next(w, step);
    let a = attends(s.made, s.owed);
    let b = attends(t.made, t.owed);
    match step {
        Step::Add => {
            assert(b =~= a.insert(s.made));
            assert(!a.contains(s.made));
        },
        Step::SeeNoUse(i) => { },
        Step::SeeWaiter(_) | Step::SeeSearch(_) | Step::SeeNobody(_) | Step::Hit(_, _) => { },
        _ => { assert(b =~= a); },
    }
}

// A worker that rests is told once somebody is awake.
proof fn rest(s: State, w: nat, step: Step, r: nat)
    requires
        s.inv(), s.can(w, step), r < s.n,
        s.next(w, step).pc[r] is Rest || s.next(w, step).pc[r] is RestSet, !s.next(w, step).token[r],
    ensures s.next(w, step).rest_is_safe(r),
{
    let t = s.next(w, step);
    assert(s.pc.dom().contains(w) && s.token.dom().contains(w));
    if step is WriteResting && r == w { return; }
    if r != w { assert(t.pc[r] == s.pc[r]); }
    assert(s.pc[r] is Rest || s.pc[r] is RestSet);
    assert(!s.token[r]);
    assert(sole(s.pc[r]));
    if exists|p: nat| p < s.n && #[trigger] s.pc[p] == Pc::Poke(r) {
        let p = choose|p: nat| p < s.n && #[trigger] s.pc[p] == Pc::Poke(r);
        if p == w && step is DoPoke { assert(t.token[r]); }
        assert(t.pc[p] == Pc::Poke(r));
    } else if step is SeeResting {
        assert(t.pc[w] == Pc::Poke(r));
    } else {
        assert(s.resting == Some(r));
        assert(sole(s.pc[r]) <==> s.watcher == Some(r));
        assert(sole(s.pc[w]) <==> s.watcher == Some(w));
        assert(!sole(s.pc[w]) || w == r);
        assert(t.resting == Some(r));
        if t.pc[r] is Rest {
            assert forall|v: nat| v < t.n implies !State::missed_resting(#[trigger] t.pc[v]) by {
                if step is AllAsleep { assert(s.asleep.contains(v)); assert(!State::missed_resting(s.pc[v])); }
                else if v != w { assert(!State::missed_resting(s.pc[v])); }
                else { assert(!State::missed_resting(s.pc[w])); }
            }
        }
    }
}

// While somebody sleeps deep and was not told, a limit exists or is on its way.
proof fn deep(s: State, w: nat, step: Step)
    requires
        s.inv(), s.can(w, step),
        exists|d: nat| d < s.n && #[trigger] s.next(w, step).pc[d] is Deep && !s.next(w, step).token[d],
        s.next(w, step).limited == members(s.n, s.next(w, step).pc).len(),
    ensures s.next(w, step).limited > 0 || s.next(w, step).somebody_pending(),
{
    hide(State::informed);
    hide(State::served);
    hide(State::bedded);
    hide(State::shown);
    let t = s.next(w, step);
    assert(s.pc.dom().contains(w) && s.token.dom().contains(w));
    let d = choose|d: nat| d < s.n && #[trigger] t.pc[d] is Deep && !t.token[d];
    if counted(t.pc[w]) {
        assert(members(t.n, t.pc).contains(w));
        assert(members(t.n, t.pc).len() > 0) by { assert(members(t.n, t.pc).remove(w).len() + 1 == members(t.n, t.pc).len()); }
    }
    if step is DirectSleeps {
        // The watcher counts, and it gives its number back before it stops to count.
        let e = s.watcher->0;
        assert(sole(s.pc[e]));
        assert(t.pc[e] == s.pc[e]);
        assert(members(t.n, t.pc).contains(e));
        assert(members(t.n, t.pc).remove(e).len() + 1 == members(t.n, t.pc).len());
    }
    if step is SeeDeep {
        // Its bit is set a moment before it sleeps deep, and then it still counts.
        let e = step->SeeDeep_0;
        if counted(s.pc[e]) {
            assert(t.pc[e] == s.pc[e]);
            assert(members(t.n, t.pc).contains(e));
            assert(members(t.n, t.pc).remove(e).len() + 1 == members(t.n, t.pc).len());
        } else if s.pc[e] is Direct || s.pc[e] is DeepOver { assert(t.pc[e] == s.pc[e]); assert(t.pending(e)); }
        else { assert(t.pending(w)); }
    }
    if t.pending(w) || t.limited > 0 { return; }
    if s.deep.contains(d) { assert(!(s.deep =~= Set::empty())); }
    if d != w || !(step is SleepDeep) {
        assert(s.pc[d] is Deep && !s.token[d]);
        assert(s.deep.contains(d));
        assert(!(step is SeeNoDeep)) by { if step is SeeNoDeep { assert(!Set::<nat>::empty().contains(d)); } }
    }
    if s.somebody_pending() {
        let p = choose|p: nat| #[trigger] s.pending(p);
        if p != w {
            assert(t.pc[p] == s.pc[p]);
            if s.pc[p] is Wake && s.pc[p]->Wake_0 == w && !(t.pc[w] is Deep) {
                assert(step is DeepEnds);
                assert(t.pending(w));
            }
            assert(t.pending(p));
        } else if step is DoWake {
            let e = s.pc[w]->Wake_0;
            assert(t.pc[e] is Deep && t.token[e]);
            assert(t.pending(e));
        }
    }
}

pub open spec fn has_limit(pc: Pc) -> bool { counted(pc) && !(pc is Rest) }

// The claim itself.
pub proof fn somebody_helps(s: State, a: nat, z: nat)
    requires s.inv(), a < s.n, z < s.n, s.pc[a] is Awake, s.pc[z] is Deep || s.pc[z] is Rest,
    ensures s.somebody_pending() || exists|h: nat| h < s.n && has_limit(#[trigger] s.pc[h]),
{
    if s.token[z] { assert(s.pending(z)); return; }
    assert(State::missed_resting(s.pc[a]));
    if s.pc[z] is Rest { told(s, a, z); return; }
    if s.limited > 0 {
        let all = members(s.n, s.pc);
        assert(all.len() > 0);
        assert(!(all =~= Set::empty()));
        let h = choose|h: nat| all.contains(h);
        if s.pc[h] is Rest {
            if s.token[h] { assert(s.pending(h)); } else { told(s, a, h); }
        } else { assert(has_limit(s.pc[h])); }
    }
}
// If there are sources or timers and nobody waits for events, then a worker will still look,
// or somebody is about to tell one, or a thread that has added one has not looked yet.
pub proof fn events_are_noticed(s: State)
    requires s.inv(), s.used > 0, s.role is None, s.n > 0,
    ensures s.noticed() || exists|i: nat| i < s.made && #[trigger] s.owed[i] is Attend,
{
    if s.attending() > 0 {
        let all = attends(s.made, s.owed);
        assert(!(all =~= Set::empty()));
        let i = choose|i: nat| all.contains(i);
        assert(s.owed[i] is Attend);
    }
}
// While nobody waits in the queue, and all who are not parked are awake in their turns:
// some parked worker has a limit, or one will be told. Its next step in either case ends the
// sleep, and when it parks again it finds the role free.
pub proof fn the_queue_is_served(s: State, a: nat, z: nat)
    requires
        s.inv(), s.role is None, z < s.n, s.place[z] == Place::Bell, !(s.pc[z] is Plain), a < s.n, s.pc[a] is Awake,
        forall|w: nat| w < s.n && #[trigger] s.place[w] != Place::Bell ==> s.pc[w] is Awake,
    ensures
        exists|h: nat| h < s.n && #[trigger] s.place[h] == Place::Bell && (s.pc[h] is Limited || s.pc[h] is Watch || s.token[h]),
{
    assert(sleeps(s.pc[z]));
    if s.pc[z] is Limited || s.pc[z] is Watch { return; }
    somebody_helps(s, a, z);
    if s.somebody_pending() {
        let p = choose|p: nat| #[trigger] s.pending(p);
        assert(s.place[p] == Place::Bell) by { if s.place[p] != Place::Bell { assert(s.pc[p] is Awake); } }
        assert(sleeps(s.pc[p]));
    } else {
        let h = choose|h: nat| h < s.n && has_limit(#[trigger] s.pc[h]);
        assert(s.place[h] == Place::Bell) by { if s.place[h] != Place::Bell { assert(s.pc[h] is Awake); } }
        assert(sleeps(s.pc[h]));
    }
}

proof fn told(s: State, a: nat, r: nat)
    requires s.inv(), a < s.n, r < s.n, s.pc[a] is Awake, s.pc[r] is Rest, !s.token[r],
    ensures s.somebody_pending(),
{
    assert(State::missed_resting(s.pc[a]));
    assert(s.rest_is_safe(r));
    let p = choose|p: nat| p < s.n && #[trigger] s.pc[p] == Pc::Poke(r);
    assert(s.pending(p));
}

// All workers start awake.
pub open spec fn first(n: nat, watched: bool) -> State {
    State {
        n, watched, pc: Map::new(Set::<nat>::range(0, n), |w: nat| Pc::Awake), token: Map::new(Set::<nat>::range(0, n), |w: nat| false),
        limited: 0, watcher: None, deep: Set::empty(), resting: None, asleep: Set::empty(),
        place: Map::new(Set::<nat>::range(0, n), |w: nat| Place::Out), role: None, searching: Set::empty(), used: 0,
        waiting: Map::new(Set::<nat>::range(0, n), |w: nat| false), seen: Map::new(Set::<nat>::range(0, n), |w: nat| Seen { bit: false, queue: false, quiet: false }),
        movable: Map::new(Set::<nat>::range(0, n), |w: nat| 0nat), behind: Map::new(Set::<nat>::range(0, n), |w: nat| false), offered: Set::empty(),
        saw: Map::new(Set::<nat>::range(0, n), |w: nat| Set::empty()), asked: Set::empty(),
        parked: Map::new(Set::<nat>::range(0, n), |w: nat| false), in_queue: Map::new(Set::<nat>::range(0, n), |w: nat| false),
        bed: Map::new(Set::<nat>::range(0, n), |w: nat| Bed::Unset), rung: Map::new(Set::<nat>::range(0, n), |w: nat| false),
        made: 0, owed: Map::empty(),
    }
}
pub proof fn start(n: nat, watched: bool)
    ensures first(n, watched).inv(),
{
    let place = first(n, watched).place;
    if n > 0 { assert(place[0] == Place::Out); }
    assert(members(n, first(n, watched).pc) =~= Set::empty());
    assert(Set::<nat>::range(0, 0) =~= Set::<nat>::empty());
    assert(first(n, watched).owed.dom() =~= Set::<nat>::range(0, 0));
    assert(uses(0, Map::empty()) =~= Set::empty());
    assert(attends(0, Map::empty()) =~= Set::empty());
}

// The invariant without its parts. The operations below only hand it on, and with its parts
// the prover would search through all of them in each one.
#[verifier::opaque]
pub open spec fn holds(s: State) -> bool { s.inv() }
pub proof fn kept(s: State, w: nat, step: Step)
    requires holds(s), s.can(w, step),
    ensures holds(s.next(w, step)),
        keeps_tokens(step) ==> s.next(w, step).token == s.token && s.next(w, step).parked == s.parked,
        !(step is MakeBed) ==> s.next(w, step).in_queue == s.in_queue,
        ({
            let t = s.next(w, step);
            &&& t.n == s.n && t.watched == s.watched
            &&& t.pc =~= s.pc.insert(w, t.pc[w]) && t.place =~= s.place.insert(w, t.place[w])
            &&& t.seen =~= s.seen.insert(w, t.seen[w]) && t.bed =~= s.bed.insert(w, t.bed[w])
            &&& t.saw =~= s.saw.insert(w, t.saw[w])
        }),
{
    hide(State::informed);
    hide(State::served);
    hide(State::watching);
    hide(State::bedded);
    hide(State::shown);
    hide(State::can);
    reveal(holds);
    preserved(s, w, step);
    others_stay(s, w, step);
}
// Which numbers exist.
pub proof fn bounds(s: State)
    requires holds(s),
    ensures
        s.owed.dom() == Set::<nat>::range(0, s.made),
        forall|w: nat| #[trigger] s.deep.contains(w) ==> w < s.n,
        forall|w: nat| #[trigger] s.asleep.contains(w) ==> w < s.n,
        forall|w: nat| #[trigger] s.searching.contains(w) ==> w < s.n,
        forall|w: nat| #[trigger] s.offered.contains(w) ==> w < s.n,
        s.resting is Some ==> s.resting->0 < s.n && s.watched,
{
    reveal(holds);
}
pub proof fn all_names(s: State, w: nat)
    requires holds(s), w < s.n,
    ensures
        s.pc.dom().contains(w), s.place.dom().contains(w), s.token.dom().contains(w), s.seen.dom().contains(w), s.waiting.dom().contains(w),
        s.parked.dom().contains(w), s.bed.dom().contains(w), s.in_queue.dom().contains(w), s.rung.dom().contains(w), s.saw.dom().contains(w), s.movable.dom().contains(w),
        s.owed.dom() == Set::<nat>::range(0, s.made), s.parked[w] ==> !s.token[w] && s.bed[w] is Waits,
{
    reveal(holds);
    names_in(s, w);
}

// One bit of a number.
pub open spec fn bit(x: u64, at: nat) -> bool { at < 64 && (x >> (at as u64)) & 1 == 1 }

proof fn bits_set(x: u64, w: u64)
    requires w < 64,
    ensures forall|v: nat| #[trigger] bit(x | (1u64 << w), v) <==> v == w || bit(x, v),
{
    assert forall|v: nat| #[trigger] bit(x | (1u64 << w), v) <==> v == w || bit(x, v) by {
        if v < 64 {
            let u = v as u64;
            assert(u < 64 && w < 64 ==> ((((x | (1u64 << w)) >> u) & 1 == 1) <==> (u == w || (x >> u) & 1 == 1))) by(bit_vector);
        }
    }
}
proof fn bits_cleared(x: u64, w: u64)
    requires w < 64,
    ensures
        x & (1u64 << w) == 0 ==> x & !(1u64 << w) == x,
        forall|v: nat| #[trigger] bit(x & !(1u64 << w), v) <==> v != w && bit(x, v),
        (x & (1u64 << w) != 0) == bit(x, w as nat),
{
    assert(w < 64 && x & (1u64 << w) == 0 ==> x & !(1u64 << w) == x) by(bit_vector);
    assert forall|v: nat| #[trigger] bit(x & !(1u64 << w), v) <==> v != w && bit(x, v) by {
        if v < 64 {
            let u = v as u64;
            assert(u < 64 && w < 64 ==> ((((x & !(1u64 << w)) >> u) & 1 == 1) <==> (u != w && (x >> u) & 1 == 1))) by(bit_vector);
        }
    }
    assert(w < 64 ==> ((x & (1u64 << w) != 0) == ((x >> w) & 1 == 1))) by(bit_vector);
}
proof fn no_bits()
    ensures forall|v: nat| !#[trigger] bit(0, v),
{
    assert forall|v: nat| !#[trigger] bit(0, v) by {
        if v < 64 { let u = v as u64; assert((0u64 >> u) & 1 == 0) by(bit_vector); }
    }
}
proof fn same_bits(x: u64, y: u64)
    requires forall|v: nat| #[trigger] bit(x, v) <==> bit(y, v),
    ensures x == y,
{
    assert forall|u: u64| u < 64 implies (#[trigger] (x >> u) & 1) == (y >> u) & 1 by {
        assert(bit(x, u as nat) <==> bit(y, u as nat));
        assert((x >> u) & 1 == 0 || (x >> u) & 1 == 1) by(bit_vector);
        assert((y >> u) & 1 == 0 || (y >> u) & 1 == 1) by(bit_vector);
    }
    assert((forall|u: u64| u < 64 ==> (#[trigger] (x >> u) & 1) == (y >> u) & 1) ==> x == y) by(bit_vector);
}
pub proof fn all_bits(n: usize)
    requires 1 <= n <= 64,
    ensures forall|v: nat| #[trigger] bit(u64::MAX >> ((64 - n) as usize), v) <==> v < n,
{
    let shift = (64 - n) as u64;
    assert(u64::MAX >> ((64 - n) as usize) == u64::MAX >> shift);
    assert forall|v: nat| #[trigger] bit(u64::MAX >> shift, v) <==> v < n by {
        if v < 64 {
            let u = v as u64;
            assert(shift < 64 && u < 64 ==> ((((0xffff_ffff_ffff_ffffu64 >> shift) >> u) & 1 == 1) <==> u < sub(64, shift))) by(bit_vector);
        }
    }
}
// Without its lowest bit.
pub proof fn lowest_cleared(x: u64)
    requires x != 0,
    ensures forall|v: nat| #[trigger] bit((x & sub(x, 1)), v) <==> bit(x, v) && v != u64_trailing_zeros(x) as nat,
{
    axiom_u64_trailing_zeros(x);
    let t = u64_trailing_zeros(x) as u64;
    assert forall|v: nat| #[trigger] bit((x & sub(x, 1)), v) <==> bit(x, v) && v != t as nat by {
        if v < 64 {
            let u = v as u64;
            assert(t < 64 && u < 64 && (x >> t) & 1 == 1 && x << sub(64, t) == 0
                ==> ((((x & sub(x, 1)) >> u) & 1 == 1) <==> ((x >> u) & 1 == 1 && u != t))) by(bit_vector);
        }
    }
}
pub proof fn lowest(x: u64)
    ensures x != 0 ==> u64_trailing_zeros(x) < 64 && bit(x, u64_trailing_zeros(x) as nat),
{
    axiom_u64_trailing_zeros(x);
}
}

// In place of src/marks.rs: the same atomic operations, each proved to be steps of the rules.
// So the names and the operations of that file are trusted, and nothing else in it.
mod marks {
use super::*;
verus! {
// What the owner of a place knows for sure. Only it can change this.
pub type Spot = (Pc, Place, Seen, Bed, Set<nat>);
pub open spec fn spots(s: State) -> Map<nat, Spot> { Map::new(Set::<nat>::range(0, s.n), |w: nat| (s.pc[w], s.place[w], s.seen[w], s.bed[w], s.saw[w])) }

pub struct Me { pub index: usize, pub place: Tracked<GhostPointsTo<nat, Spot>> }

impl Me {
    pub open spec fn pc(&self) -> Pc { self.place@.value().0 }
    pub open spec fn worker(&self) -> int { self.index as int }
    pub open spec fn at(&self) -> Place { self.place@.value().1 }
    pub open spec fn seen(&self) -> Seen { self.place@.value().2 }
    pub open spec fn bed(&self) -> Bed { self.place@.value().3 }
    pub open spec fn saw(&self) -> Set<nat> { self.place@.value().4 }
    // The same, up to the queues without spare work that it has seen.
    pub open spec fn same_but(&self, before: &Me) -> bool { self.is(before) && self.pc() == before.pc() && self.at() == before.at() && self.bed() == before.bed() && self.seen() == before.seen() }
    pub open spec fn same(&self, before: &Me) -> bool { self.is(before) && self.place@.value() == before.place@.value() }
    // The same, up to what it has seen.
    pub open spec fn stays(&self, before: &Me) -> bool { self.is(before) && self.pc() == before.pc() && self.at() == before.at() && self.bed() == before.bed() && self.saw() == before.saw() }
    pub open spec fn is(&self, before: &Me) -> bool {
        self.index == before.index && self.place@.id() == before.place@.id() && self.place@.key() == before.place@.key()
    }
    pub open spec fn moved(&self, before: &Me, to: Pc) -> bool { self.is(before) && self.place@.value() == (to, before.at(), before.seen(), before.bed(), before.saw()) }
    // The same, but nothing is said about its bit and its queue.
    pub open spec fn went(&self, before: &Me, to: Pc) -> bool {
        self.is(before) && self.pc() == to && self.at() == before.at() && self.bed() == before.bed() && self.seen().quiet == before.seen().quiet
    }
    pub open spec fn stands(&self, before: &Me, at: Place) -> bool {
        self.is(before) && self.place@.value() == (on_way(before.pc()), at, before.seen(), before.bed(), before.saw())
    }
    // It may sleep: its bit was set and its queue empty since it last took its token.
    pub open spec fn is_ready(&self) -> bool { self.seen().is_ready() }
}

pub struct Queued { pub worker: usize, pub debt: Tracked<GhostPointsTo<nat, Owed>> }
// The bit of this worker was taken, and its token has to be set.
pub struct Wake { pub worker: usize, pub debt: Tracked<GhostPointsTo<nat, Owed>> }
pub struct Busy { pub debt: Tracked<GhostPointsTo<nat, Owed>> }
// It counts as searching from now on, and its bit is about to be taken.
pub struct Aim { pub worker: usize, pub debt: Tracked<GhostPointsTo<nat, Owed>> }
// Its bit was gone already.
pub struct Missed { pub worker: usize }
// Something was added, and nobody may wait for its events.
pub struct Attend { pub debt: Tracked<GhostPointsTo<nat, Owed>> }
impl Attend { pub open spec fn queue(&self) -> nat { self.debt@.value()->Offered_0 } }
// The movable tasks of a queue after a change.
pub struct Pile { pub worker: usize, pub spare: bool, pub debt: Tracked<GhostPointsTo<nat, Owed>> }
impl Pile {
    pub fn is_spare(&self) -> (out: bool) ensures out == self.spare { self.spare }
}
// A queue without movable tasks while its lock is held.
pub struct Empty<'a> { pub worker: usize, pub lock: core::marker::PhantomData<&'a ()> }
// One source or timer.
pub struct Use { pub debt: Tracked<GhostPointsTo<nat, Owed>> }

pub struct Ring { pub worker: usize, pub debt: Tracked<GhostPointsTo<nat, Owed>> }
pub struct RingAt { pub worker: usize, pub in_queue: bool, pub debt: Tracked<GhostPointsTo<nat, Owed>> }

pub type Capacity = GhostMapAuth<nat, ()>;
pub type Credit = GhostPointsTo<nat, ()>;
pub tracked struct Refund { pub slot: Option<Credit> }

pub ghost struct Ids {
    pub capacity: Loc,
    pub tokens: Seq<int>, pub beds: Seq<int>,
    pub asleep: int, pub deep: int, pub limited: int, pub watcher: int, pub resting: int, pub searching: int, pub used: int, pub role: int, pub offered: int, pub places: Loc, pub debts: Loc, pub n: nat, pub watched: bool }

pub tracked struct Shared {
    pub asleep: PermissionU64,
    pub deep: PermissionU64,
    pub limited: PermissionUsize,
    pub watcher: PermissionUsize,
    pub resting: PermissionUsize,
    pub searching: PermissionU64,
    pub used: PermissionUsize,
    pub free: Capacity,
    pub role: PermissionUsize,
    pub offered: PermissionU64,
    pub tokens: Map<nat, PermissionU8>,
    pub beds: Map<nat, PermissionBool>,
    pub places: GhostMapAuth<nat, Spot>,
    pub debts: GhostMapAuth<nat, Owed>,
    pub state: Ghost<State>,
}
pub open spec fn number(of: Option<nat>) -> int { match of { Some(w) => w as int + 1, None => 0 } }
pub open spec fn token(is_set: bool, parked: bool) -> u8 { if is_set { 2 } else if parked { 1 } else { 0 } }
impl Shared {
    pub open spec fn matches(self) -> bool {
        let s = self.state@;
        &&& forall|w: nat| #[trigger] bit(self.asleep.value(), w) <==> s.asleep.contains(w)
        &&& forall|w: nat| #[trigger] bit(self.deep.value(), w) <==> s.deep.contains(w)
        &&& forall|w: nat| #[trigger] s.asleep.contains(w) ==> w < s.n
        &&& self.limited.value() == s.limited
        &&& self.watcher.value() == number(s.watcher)
        &&& self.resting.value() == number(s.resting)
        &&& forall|w: nat| #[trigger] bit(self.searching.value(), w) <==> s.searching.contains(w)
        &&& self.used.value() == s.used
        &&& self.free@.dom().len() + s.used <= usize::MAX
        &&& self.role.value() == number(s.role)
        &&& forall|w: nat| #[trigger] bit(self.offered.value(), w) <==> s.offered.contains(w)
        &&& self.places@ == spots(s)
        &&& self.debts@ == s.owed
    }
}
// The tokens and beds of all workers. An operation that touches none of them hands this on as
// it is.
#[verifier::opaque]
pub open spec fn tokens_match(k: Ids, all: Map<nat, PermissionU8>, set: Map<nat, bool>, parked: Map<nat, bool>) -> bool {
    &&& forall|w: nat| w < k.n ==> #[trigger] all.dom().contains(w) && all[w].value() == token(set[w], parked[w])
    &&& forall|w: nat| w < k.n ==> (#[trigger] all[w]).id() == k.tokens[w as int]
}
#[verifier::opaque]
pub open spec fn beds_match(k: Ids, all: Map<nat, PermissionBool>, in_queue: Map<nat, bool>) -> bool {
    &&& forall|w: nat| w < k.n ==> #[trigger] all.dom().contains(w) && all[w].value() == in_queue[w]
    &&& forall|w: nat| w < k.n ==> (#[trigger] all[w]).id() == k.beds[w as int]
}
proof fn token_of(k: Ids, s: Shared, w: nat)
    requires Rules::inv(k, s), w < k.n,
    ensures s.tokens.dom().contains(w), s.tokens[w].value() == token(s.state@.token[w], s.state@.parked[w]), s.tokens[w].id() == k.tokens[w as int],
{
    reveal(tokens_match);
    assert(s.tokens.dom().contains(w));
}
proof fn bed_of(k: Ids, s: Shared, w: nat)
    requires Rules::inv(k, s), w < k.n,
    ensures s.beds.dom().contains(w), s.beds[w].value() == s.state@.in_queue[w], s.beds[w].id() == k.beds[w as int],
{
    reveal(beds_match);
    assert(s.beds.dom().contains(w));
}
pub struct Rules;
impl InvariantPredicate<Ids, Shared> for Rules {
    open spec fn inv(k: Ids, s: Shared) -> bool {
        &&& s.free.id() == k.capacity
        &&& s.asleep.id() == k.asleep && s.deep.id() == k.deep && s.limited.id() == k.limited
        &&& s.watcher.id() == k.watcher && s.resting.id() == k.resting && s.searching.id() == k.searching && s.used.id() == k.used && s.role.id() == k.role && s.offered.id() == k.offered && s.places.id() == k.places && s.debts.id() == k.debts
        &&& tokens_match(k, s.tokens, s.state@.token, s.state@.parked)
        &&& beds_match(k, s.beds, s.state@.in_queue)
        &&& s.state@.n == k.n && s.state@.watched == k.watched && 1 <= k.n <= 64
        &&& holds(s.state@) && s.matches()
    }
}

pub struct Seat { pub token: PAtomicU8, pub in_queue: PAtomicBool }

pub struct Marks {
    pub seats: Vec<Seat>,
    pub asleep: PAtomicU64,
    pub deep: PAtomicU64,
    pub limited: PAtomicUsize,
    pub watcher: PAtomicUsize,
    pub resting: PAtomicUsize,
    pub searching: PAtomicU64,
    pub used: PAtomicUsize,
    pub role: PAtomicUsize,
    pub offered: PAtomicU64,
    pub shared: Tracked<AtomicInvariant<Ids, Shared, Rules>>,
}

// One step of the owner of this place. The caller has done the operation already.
pub proof fn step(tracked shared: &mut Shared, tracked place: &mut GhostPointsTo<nat, Spot>, step: Step)
    requires
        old(shared).places.id() == old(place).id(), old(shared).places@ == spots(old(shared).state@),
        holds(old(shared).state@), old(shared).state@.can(old(place).key(), step),
        old(place).key() < old(shared).state@.n,
    ensures
        final(shared).state@ == old(shared).state@.next(old(place).key(), step), holds(final(shared).state@),
        final(shared).places@ == spots(final(shared).state@), final(shared).places.id() == old(shared).places.id(),
        final(place).id() == old(place).id(), final(place).key() == old(place).key(),
        final(place).value() == (final(shared).state@.pc[old(place).key()], final(shared).state@.place[old(place).key()], final(shared).state@.seen[old(place).key()], final(shared).state@.bed[old(place).key()], final(shared).state@.saw[old(place).key()]),
        keeps_tokens(step) ==> final(shared).state@.token == old(shared).state@.token && final(shared).state@.parked == old(shared).state@.parked,
        !(step is MakeBed) ==> final(shared).state@.in_queue == old(shared).state@.in_queue,
        final(shared).asleep == old(shared).asleep, final(shared).deep == old(shared).deep, final(shared).limited == old(shared).limited,
        final(shared).watcher == old(shared).watcher, final(shared).resting == old(shared).resting,
        final(shared).free == old(shared).free,
        final(shared).debts == old(shared).debts, final(shared).searching == old(shared).searching,
        final(shared).used == old(shared).used, final(shared).role == old(shared).role, final(shared).offered == old(shared).offered,
        final(shared).tokens == old(shared).tokens, final(shared).beds == old(shared).beds,
{
    hide(State::can);
    hide(State::next);
    let w = place.key();
    let s = shared.state@;
    let t = s.next(w, step);
    kept(s, w, step);
    all_names(s, w);
    place.agree(&shared.places);
    place.update(&mut shared.places, (t.pc[w], t.place[w], t.seen[w], t.bed[w], t.saw[w]));
    assert(shared.places@ =~= spots(t));
    shared.state = Ghost(t);
}
fn take_debt(by: &mut Option<Attend>) -> (out: (bool, Tracked<Option<GhostPointsTo<nat, Owed>>>))
    ensures *final(by) is None, out.0 == (*old(by) is Some), out.1@ is Some == out.0, out.0 ==> out.1@->0 == (*old(by))->0.debt@,
{
    match by.take() {
        Some(attend) => { let Attend { debt: Tracked(debt) } = attend; (true, Tracked(Some(debt))) },
        None => (false, Tracked(None)),
    }
}
// The same for a step that changes no place, and one debt.
proof fn pay(tracked shared: &mut Shared, tracked debt: &mut GhostPointsTo<nat, Owed>, w: nat, step: Step)
    requires
        old(shared).debts.id() == old(debt).id(), old(shared).debts@ == old(shared).state@.owed, old(shared).places@ == spots(old(shared).state@),
        holds(old(shared).state@), old(debt).key() < old(shared).state@.made ==> old(shared).state@.can(w, step),
        step is SeeWaiter || step is SeeNoUse || step is SeeSearch || step is SeeNobody || step is Join || step is Remove,
        old(shared).state@.next(w, step).owed == old(shared).state@.owed.insert(old(debt).key(), Owed::Done),
    ensures
        final(shared).state@ == old(shared).state@.next(w, step), holds(final(shared).state@),
        final(shared).places@ == spots(final(shared).state@), final(shared).places == old(shared).places,
        final(shared).debts@ == final(shared).state@.owed, final(shared).debts.id() == old(shared).debts.id(),
        final(shared).free == old(shared).free,
        final(debt).id() == old(debt).id(), final(debt).key() == old(debt).key(), final(debt).value() is Done,
        keeps_tokens(step) ==> final(shared).state@.token == old(shared).state@.token && final(shared).state@.parked == old(shared).state@.parked,
        !(step is MakeBed) ==> final(shared).state@.in_queue == old(shared).state@.in_queue,
        final(shared).asleep == old(shared).asleep, final(shared).deep == old(shared).deep, final(shared).limited == old(shared).limited,
        final(shared).watcher == old(shared).watcher, final(shared).resting == old(shared).resting,
        final(shared).searching == old(shared).searching, final(shared).used == old(shared).used, final(shared).role == old(shared).role, final(shared).offered == old(shared).offered,
        final(shared).tokens == old(shared).tokens, final(shared).beds == old(shared).beds,
{
    bounds(shared.state@);
    debt.agree(&shared.debts);
    assert(shared.state@.owed.dom().contains(debt.key()));
    kept(shared.state@, w, step);
    let ghost t = shared.state@.next(w, step);
    debt.update(&mut shared.debts, Owed::Done);
    assert(shared.debts@ =~= t.owed);
    assert(spots(t) =~= spots(shared.state@));
    shared.state = Ghost(t);
}
// The step that sees to the bit of an offer.
proof fn show(tracked shared: &mut Shared, tracked debt: &mut GhostPointsTo<nat, Owed>, w: nat, step: Step)
    requires
        old(shared).debts.id() == old(debt).id(), old(shared).debts@ == old(shared).state@.owed, old(shared).places@ == spots(old(shared).state@),
        holds(old(shared).state@), w < old(shared).state@.n, old(debt).value() == Owed::Offer(w),
        step == Step::Offers(old(debt).key()) || step == Step::SeeOffer(old(debt).key()) && old(shared).state@.offered.contains(w),
    ensures
        final(shared).state@ == old(shared).state@.next(w, step), holds(final(shared).state@),
        final(shared).places@ == spots(final(shared).state@), final(shared).places == old(shared).places,
        final(shared).debts@ == final(shared).state@.owed, final(shared).debts.id() == old(shared).debts.id(),
        final(shared).free == old(shared).free,
        final(debt).id() == old(debt).id(), final(debt).value() == Owed::Offered(w),
        final(shared).state@.token == old(shared).state@.token && final(shared).state@.parked == old(shared).state@.parked && final(shared).state@.in_queue == old(shared).state@.in_queue,
        final(shared).asleep == old(shared).asleep, final(shared).deep == old(shared).deep, final(shared).limited == old(shared).limited,
        final(shared).watcher == old(shared).watcher, final(shared).resting == old(shared).resting,
        final(shared).searching == old(shared).searching, final(shared).used == old(shared).used, final(shared).role == old(shared).role, final(shared).offered == old(shared).offered,
        final(shared).tokens == old(shared).tokens, final(shared).beds == old(shared).beds,
{
    bounds(shared.state@);
    debt.agree(&shared.debts);
    assert(shared.state@.owed.dom().contains(debt.key()));
    kept(shared.state@, w, step);
    let ghost t = shared.state@.next(w, step);
    debt.update(&mut shared.debts, Owed::Offered(w));
    assert(shared.debts@ =~= t.owed);
    assert(spots(t) =~= spots(shared.state@));
    shared.state = Ghost(t);
}
proof fn refund(tracked free: &mut Capacity) -> (tracked credit: Credit)
    requires old(free)@.dom().len() < usize::MAX,
    ensures final(free).id() == old(free).id(), credit.id() == final(free).id(),
        final(free)@.dom().len() == old(free)@.dom().len() + 1,
{
    let all = Set::<nat>::range(0, usize::MAX as nat);
    lemma_range(usize::MAX as nat);
    if all.subset_of(free@.dom()) { vstd::set_lib::lemma_len_subset(all, free@.dom()); }
    let k = choose|k:nat| #[trigger] all.contains(k) && !free@.dom().contains(k);
    free.insert(k, ())
}
proof fn at_most_all(s: State)
    requires holds(s),
    ensures s.limited <= s.n,
{
    reveal(holds);
    let all = Set::<nat>::range(0, s.n);
    lemma_range(s.n);
    vstd::set_lib::lemma_len_subset(members(s.n, s.pc), all);
}
proof fn lemma_range(n: nat)
    ensures Set::<nat>::range(0, n).len() == n,
    decreases n,
{
    if n > 0 {
        lemma_range((n - 1) as nat);
        assert(Set::<nat>::range(0, n) =~= Set::<nat>::range(0, (n - 1) as nat).insert((n - 1) as nat));
    } else { assert(Set::<nat>::range(0, n) =~= Set::empty()); }
}

pub open spec fn tokens_ok(of: Map<nat, PermissionU8>, ids: Seq<int>, w: nat) -> bool { of.dom().contains(w) && of[w].value() == 0 && of[w].id() == ids[w as int] }
pub open spec fn beds_ok(of: Map<nat, PermissionBool>, ids: Seq<int>, w: nat) -> bool { of.dom().contains(w) && of[w].value() == false && of[w].id() == ids[w as int] }

// One permission was taken out, used and put back.
proof fn token_back(k: Ids, a: Shared, b: Shared, w: nat)
    requires
        Rules::inv(k, a), w < k.n, b.state@.n == a.state@.n, b.tokens.dom() =~= a.tokens.dom(),
        forall|v: nat| v < k.n && v != w ==> #[trigger] b.tokens[v] == a.tokens[v] && b.state@.token[v] == a.state@.token[v] && b.state@.parked[v] == a.state@.parked[v],
        b.tokens[w].id() == a.tokens[w].id(), b.tokens[w].value() == token(b.state@.token[w], b.state@.parked[w]),
    ensures tokens_match(k, b.tokens, b.state@.token, b.state@.parked),
{
    reveal(tokens_match);
    assert forall|v: nat| v < k.n implies #[trigger] b.tokens.dom().contains(v) && b.tokens[v].value() == token(b.state@.token[v], b.state@.parked[v]) by {
        assert(a.tokens.dom().contains(v));
        if v != w { assert(b.tokens[v] == a.tokens[v]); }
    }
    assert forall|v: nat| v < k.n implies (#[trigger] b.tokens[v]).id() == k.tokens[v as int] by {
        assert(a.tokens[v].id() == k.tokens[v as int]);
        if v != w { assert(b.tokens[v] == a.tokens[v]); }
    }
}
proof fn bed_back(k: Ids, a: Shared, b: Shared, w: nat)
    requires
        Rules::inv(k, a), w < k.n, b.state@.n == a.state@.n, b.beds.dom() =~= a.beds.dom(),
        forall|v: nat| v < k.n && v != w ==> #[trigger] b.beds[v] == a.beds[v] && b.state@.in_queue[v] == a.state@.in_queue[v],
        b.beds[w].id() == a.beds[w].id(), b.beds[w].value() == b.state@.in_queue[w],
    ensures beds_match(k, b.beds, b.state@.in_queue),
{
    reveal(beds_match);
    assert forall|v: nat| v < k.n implies #[trigger] b.beds.dom().contains(v) && b.beds[v].value() == b.state@.in_queue[v] by {
        assert(a.beds.dom().contains(v));
        if v != w { assert(b.beds[v] == a.beds[v]); }
    }
    assert forall|v: nat| v < k.n implies (#[trigger] b.beds[v]).id() == k.beds[v as int] by {
        assert(a.beds[v].id() == k.beds[v as int]);
        if v != w { assert(b.beds[v] == a.beds[v]); }
    }
}

impl Marks {
    pub open spec fn k(&self) -> Ids { self.shared@.constant() }
    pub open spec fn workers(&self) -> nat { self.k().n }
    pub open spec fn watched(&self) -> bool { self.k().watched }
    pub open spec fn is_sound(&self) -> bool {
        let k = self.k();
        k.asleep == self.asleep.id() && k.deep == self.deep.id() && k.limited == self.limited.id() && k.watcher == self.watcher.id()
            && k.resting == self.resting.id() && k.searching == self.searching.id() && k.used == self.used.id() && k.role == self.role.id() && k.offered == self.offered.id()
            && self.seats.len() == k.n && (forall|w: int| 0 <= w < k.n ==> (#[trigger] self.seats[w]).token.id() == k.tokens[w] && self.seats[w].in_queue.id() == k.beds[w]) && 1 <= k.n <= 64
    }
    pub open spec fn is_owed(&self, worker: usize, debt: GhostPointsTo<nat, Owed>, what: Owed) -> bool {
        worker < self.k().n && debt.id() == self.k().debts && debt.value() == what
    }
    pub open spec fn has(&self, me: &Me) -> bool { self.knows(me) && me.at() == Place::Out && me.bed() is Unset }
    pub open spec fn attends(&self, by: Option<Attend>) -> bool { by is Some ==> by->0.debt@.id() == self.k().debts && by->0.debt@.value() is Attend }
    // Also for spare work.
    pub open spec fn needs(&self, by: Option<Attend>) -> bool { by is Some ==> by->0.debt@.id() == self.k().debts && (by->0.debt@.value() is Attend || by->0.debt@.value() is Offered) }
    // It stands for spare work in this queue.
    pub open spec fn shows(&self, by: &Attend, worker: nat) -> bool { worker < self.k().n && by.debt@.id() == self.k().debts && by.debt@.value() == Owed::Offered(worker) }
    pub open spec fn is_piled(&self, pile: &Pile) -> bool { pile.spare ==> self.is_owed(pile.worker, pile.debt@, Owed::Offer(pile.worker as nat)) }
    pub open spec fn is_use(&self, one: &Use) -> bool { one.debt@.id() == self.k().debts && one.debt@.value() is Use }
    pub open spec fn aims(&self, aim: &Aim) -> bool { self.is_owed(aim.worker, aim.debt@, Owed::Try(aim.worker as nat)) }
    pub open spec fn knows(&self, me: &Me) -> bool {
        me.place@.id() == self.k().places && me.place@.key() == me.index && me.index < self.k().n
    }

    pub fn make(workers: usize, Ghost(watched): Ghost<bool>, Tracked(free): Tracked<Capacity>) -> (out: (Self, Vec<Me>))
        requires 1 <= workers <= 64, free@.dom().len() <= usize::MAX,
        ensures out.0.k().capacity == free.id(),
            out.0.is_sound(), out.0.workers() == workers, out.0.watched() == watched, out.1.len() == workers,
            forall|w: int| 0 <= w < workers ==> (#[trigger] out.1[w]).index == w && out.0.has(&out.1[w]) && out.1[w].pc() is Awake && out.1[w].seen() == (Seen { bit: false, queue: false, quiet: false }),
    {
        let (asleep, Tracked(a)) = PAtomicU64::new(0);
        let (deep, Tracked(d)) = PAtomicU64::new(0);
        let (limited, Tracked(l)) = PAtomicUsize::new(0);
        let (watcher, Tracked(h)) = PAtomicUsize::new(0);
        let (resting, Tracked(r)) = PAtomicUsize::new(0);
        let (searching, Tracked(c)) = PAtomicU64::new(0);
        let (used, Tracked(u)) = PAtomicUsize::new(0);
        let (role, Tracked(o)) = PAtomicUsize::new(0);
        let (offered, Tracked(f)) = PAtomicU64::new(0);
        let ghost n = workers as nat;
        let ghost state = first(n, watched);
        proof { start(n, watched); reveal(holds); no_bits(); }
        let mut seats: Vec<Seat> = Vec::new();
        let tracked mut tokens = Map::<nat, PermissionU8>::tracked_empty();
        let tracked mut beds = Map::<nat, PermissionBool>::tracked_empty();
        let ghost mut token_ids = Seq::<int>::empty();
        let ghost mut bed_ids = Seq::<int>::empty();
        while seats.len() < workers
            invariant
                seats.len() <= workers, token_ids.len() == seats.len(), bed_ids.len() == seats.len(),
                forall|w: int| 0 <= w < seats.len() ==> (#[trigger] seats[w]).token.id() == token_ids[w] && seats[w].in_queue.id() == bed_ids[w],
                forall|w: nat| w < seats.len() ==> #[trigger] tokens_ok(tokens, token_ids, w),
                forall|w: nat| w < seats.len() ==> #[trigger] beds_ok(beds, bed_ids, w),
            decreases workers - seats.len(),
        {
            let (token, Tracked(t)) = PAtomicU8::new(0);
            let (in_queue, Tracked(q)) = PAtomicBool::new(false);
            proof {
                let ghost t0 = tokens;
                let ghost b0 = beds;
                let ghost i0 = token_ids;
                let ghost j0 = bed_ids;
                tokens.tracked_insert(seats.len() as nat, t);
                beds.tracked_insert(seats.len() as nat, q);
                token_ids = token_ids.push(token.id());
                bed_ids = bed_ids.push(in_queue.id());
                assert forall|w: nat| w < seats.len() + 1 implies #[trigger] tokens_ok(tokens, token_ids, w) by { if w < seats.len() { assert(tokens_ok(t0, i0, w)); } }
                assert forall|w: nat| w < seats.len() + 1 implies #[trigger] beds_ok(beds, bed_ids, w) by { if w < seats.len() { assert(beds_ok(b0, j0, w)); } }
            }
            seats.push(Seat { token, in_queue });
        }
        let tracked (auth, mut all) = GhostMapAuth::new(spots(state));
        let tracked (debts, none) = GhostMapAuth::new(state.owed);
        let ghost ids = Ids { capacity: free.id(), tokens: token_ids, beds: bed_ids, asleep: asleep.id(), deep: deep.id(), limited: limited.id(), watcher: watcher.id(), resting: resting.id(), searching: searching.id(), used: used.id(), role: role.id(), offered: offered.id(), places: auth.id(), debts: debts.id(), n, watched };
        let tracked shared = Shared { free, asleep: a, deep: d, limited: l, watcher: h, resting: r, searching: c, used: u, role: o, offered: f, tokens, beds, places: auth, debts, state: Ghost(state) };
        proof {
            reveal(tokens_match);
            reveal(beds_match);
            assert forall|w: nat| w < n implies #[trigger] shared.tokens.dom().contains(w) && shared.tokens[w].value() == token(state.token[w], state.parked[w]) by { assert(tokens_ok(shared.tokens, token_ids, w)); }
            assert forall|w: nat| w < n implies #[trigger] shared.beds.dom().contains(w) && shared.beds[w].value() == state.in_queue[w] by { assert(beds_ok(shared.beds, bed_ids, w)); }
            assert forall|w: nat| w < n implies (#[trigger] shared.tokens[w]).id() == ids.tokens[w as int] by { assert(tokens_ok(shared.tokens, token_ids, w)); }
            assert forall|w: nat| w < n implies (#[trigger] shared.beds[w]).id() == ids.beds[w as int] by { assert(beds_ok(shared.beds, bed_ids, w)); }
        }
        let tracked inv = AtomicInvariant::new(ids, shared, 0);
        let marks = Marks { asleep, deep, limited, watcher, resting, searching, used, role, offered, seats, shared: Tracked(inv) };
        let mut places: Vec<Me> = Vec::new();
        let mut index = 0;
        while index < workers
            invariant
                index <= workers, workers <= 64, n == workers, marks.is_sound(), marks.k() == ids, ids.n == n, places.len() == index, all.id() == ids.places,
                forall|v: nat| index <= v < n ==> #[trigger] all@.dom().contains(v) && all@[v] == (Pc::Awake, Place::Out, Seen { bit: false, queue: false, quiet: false }, Bed::Unset, Set::<nat>::empty()),
                forall|w: int| 0 <= w < index ==> (#[trigger] places[w]).index == w && marks.has(&places[w]) && places[w].pc() is Awake && places[w].seen() == (Seen { bit: false, queue: false, quiet: false }),
            decreases workers - index,
        {
            assert(all@.dom().contains(index as nat));
            let tracked place = all.split_points_to(index as nat);
            places.push(Me { index, place: Tracked(place) });
            index += 1;
        }
        (marks, places)
    }
    pub fn set_asleep(&self, me: &mut Me)
        requires self.is_sound(), self.has(old(me)), old(me).pc() is Awake || old(me).pc() is Exit3 && !self.watched(), !old(me).seen().queue,
        ensures final(me).is(old(me)), final(me).pc() is Entering, final(me).at() == Place::Out, final(me).bed() is Unset, final(me).seen() == (Seen { bit: true, queue: false, quiet: false }),
    {
        let mask = 1u64 << (me.index as u64);
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.asleep.value();
            self.asleep.fetch_or(Tracked(&mut s.asleep), mask);
            proof {
                bounds(s.state@);
                me.place.borrow().agree(&s.places);
                let ghost pc = me.pc();
                let ghost w = me.index as nat;
                all_names(s.state@, w);
                bits_set(x, me.index as u64);
                if pc is Exit3 { step(&mut s, me.place.borrow_mut(), Step::NoneWatched); }
                step(&mut s, me.place.borrow_mut(), Step::Enter);

            }
        });
    }
    pub fn clear_asleep(&self, me: &mut Me)
        requires self.is_sound(), self.has(old(me)), old(me).pc() is Exit1 || old(me).pc() is Entering || old(me).pc() is Woken,
        ensures final(me).went(old(me), if self.watched() { Pc::Exit2 } else { Pc::Exit3 }), final(me).seen() == old(me).seen().forgotten(),
    {
        let mask = 1u64 << (me.index as u64);
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.asleep.value();
            self.asleep.fetch_and(Tracked(&mut s.asleep), !mask);
            proof {
                bounds(s.state@);
                me.place.borrow().agree(&s.places);
                let ghost pc = me.pc();
                let ghost w = me.index as nat;
                all_names(s.state@, w);
                bits_cleared(x, me.index as u64);
                if pc is Entering { step(&mut s, me.place.borrow_mut(), Step::FoundWork); }
                if pc is Woken { step(&mut s, me.place.borrow_mut(), Step::WokenLeaves); }
                all_names(s.state@, w);
                step(&mut s, me.place.borrow_mut(), Step::ClearBit);
                if !self.watched() {
                    step(&mut s, me.place.borrow_mut(), Step::SeeNoResting);
                }

            }
        });
    }
    // The one who added a task looks at the bit.
    pub fn tell(&self, queued: Queued) -> (out: Result<Wake, Busy>)
        requires self.is_sound(), self.is_owed(queued.worker, queued.debt@, Owed::Tell(queued.worker as nat)),
        ensures match out {
            Ok(wake) => wake.worker == queued.worker && self.is_owed(wake.worker, wake.debt@, Owed::Wake(wake.worker as nat)),
            Err(busy) => busy.debt@.id() == self.k().debts && busy.debt@.value() is Done,
        },
    {
        let Queued { worker, debt: Tracked(debt) } = queued;
        let mask = 1u64 << (worker as u64);
        let out;
        let tracked mut debt = debt;
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.asleep.value();
            out = self.asleep.fetch_and(Tracked(&mut s.asleep), !mask);
            proof {
                bits_cleared(x, worker as u64);
                bounds(s.state@);
                debt.agree(&s.debts);
                let ghost i = debt.key();
                assert(s.debts@.dom().contains(i));
                assert(s.state@.owed.dom().contains(i));
                let ghost t = s.state@.next(worker as nat, Step::Settle(i));
                kept(s.state@, worker as nat, Step::Settle(i));
                debt.update(&mut s.debts, t.owed[i]);
                assert(s.debts@ =~= t.owed);
                assert(spots(t) =~= spots(s.state@));
                s.state = Ghost(t);
            }
        });
        if out & mask != 0 { Ok(Wake { worker, debt: Tracked(debt) }) } else { Err(Busy { debt: Tracked(debt) }) }
    }
    // By the worker itself, right after its sleep.
    pub fn stay_awake(&self, me: &mut Me)
        requires self.is_sound(), self.has(old(me)), !old(me).seen().bit,
        ensures final(me).moved(old(me), old(me).pc()),
    {
        let mask = 1u64 << (me.index as u64);
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.asleep.value();
            let _ = self.asleep.fetch_and(Tracked(&mut s.asleep), !mask);
            proof {
                bounds(s.state@);
                me.place.borrow().agree(&s.places);
                let ghost w = me.index as nat;
                all_names(s.state@, w);
                bits_cleared(x, me.index as u64);
                step(&mut s, me.place.borrow_mut(), Step::OwnClear);
            }
        });
    }
    pub fn asleep(&self) -> (out: u64)
        requires self.is_sound(), 
        ensures forall|w: nat| #[trigger] bit(out, w) ==> w < self.workers(),
    {
        let out;
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.asleep.value();
            out = self.asleep.load(Tracked(&s.asleep));
            proof {
                assert forall|w: nat| #[trigger] bit(x, w) implies w < self.workers() by { assert(s.state@.asleep.contains(w)); }

            }
        });
        out
    }
    pub fn are_asleep(&self, all: u64, me: &mut Me) -> (out: bool)
        requires self.is_sound(), self.has(old(me)), old(me).pc() is Watch || old(me).pc() is RestSet, forall|w: nat| #[trigger] bit(all, w) <==> w < self.workers(),
        ensures final(me).moved(old(me), if out && old(me).pc() is RestSet { Pc::Rest } else { old(me).pc() }),
    {
        let out;
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.asleep.value();
            out = self.asleep.load(Tracked(&s.asleep));
            proof {
                bounds(s.state@);
                me.place.borrow().agree(&s.places);
                let ghost pc = me.pc();
                let ghost w = me.index as nat;
                all_names(s.state@, w);
                assert(out == x);
                if x == all {
                    assert forall|v: nat| v < s.state@.n implies s.state@.asleep.contains(v) by { assert(bit(all, v)); }
                    if pc is RestSet { step(&mut s, me.place.borrow_mut(), Step::AllAsleep); }
                }

            }
        });
        out == all
    }
    pub fn set_deep(&self, me: &mut Me)
        requires self.is_sound(), self.has(old(me)), self.watched(), old(me).pc() is Entering || old(me).pc() is Woken || old(me).pc() is Limited,
        ensures final(me).moved(old(me), if old(me).pc() is Limited { Pc::DeepSet } else { Pc::Direct }),
    {
        let mask = 1u64 << (me.index as u64);
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.deep.value();
            self.deep.fetch_or(Tracked(&mut s.deep), mask);
            proof {
                bounds(s.state@);
                me.place.borrow().agree(&s.places);
                let ghost pc = me.pc();
                let ghost w = me.index as nat;
                all_names(s.state@, w);
                bits_set(x, me.index as u64);
                if pc is Limited { step(&mut s, me.place.borrow_mut(), Step::LimitOver); } else { step(&mut s, me.place.borrow_mut(), Step::GoDirect); }

            }
        });
    }
    pub fn clear_deep(&self, me: &mut Me)
        requires self.is_sound(), self.has(old(me)), old(me).pc() is DeepOver || old(me).pc() is Direct || old(me).pc() is DeepSet,
        ensures final(me).moved(old(me), if old(me).pc() is DeepSet { Pc::Limited } else { Pc::Woken }),
    {
        let mask = 1u64 << (me.index as u64);
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.deep.value();
            self.deep.fetch_and(Tracked(&mut s.deep), !mask);
            proof {
                bounds(s.state@);
                me.place.borrow().agree(&s.places);
                let ghost pc = me.pc();
                let ghost w = me.index as nat;
                all_names(s.state@, w);
                bits_cleared(x, me.index as u64);
                let ghost before = s.state@;
                let ghost which = match pc { Pc::DeepSet => Step::StayLimited, Pc::Direct => Step::DirectBack, _ => Step::ClearDeep };
                step(&mut s, me.place.borrow_mut(), which);
                assert(s.state@.deep == before.deep.remove(w));

            }
        });
    }
    pub fn deep(&self, me: &mut Me) -> (out: u64)
        requires self.is_sound(), self.has(old(me)), old(me).pc() is Exit4,
        ensures final(me).moved(old(me), if out == 0 { Pc::Awake } else { Pc::Wake(u64_trailing_zeros(out) as nat) }), out != 0 ==> u64_trailing_zeros(out) < self.workers(),
    {
        let out;
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.deep.value();
            out = self.deep.load(Tracked(&s.deep));
            proof {
                bounds(s.state@);
                me.place.borrow().agree(&s.places);
                let ghost pc = me.pc();
                let ghost w = me.index as nat;
                all_names(s.state@, w);
                assert(out == x);
                if x == 0 {
                    no_bits();
                    assert(s.state@.deep =~= Set::empty()) by {
                        assert forall|v: nat| !s.state@.deep.contains(v) by { assert(!bit(x, v)); }
                    }
                    step(&mut s, me.place.borrow_mut(), Step::SeeNoDeep);
                } else {
                    lowest(x);
                    let ghost d = u64_trailing_zeros(x) as nat;
                    assert(s.state@.deep.contains(d));
                    step(&mut s, me.place.borrow_mut(), Step::SeeDeep(d));
                }

            }
        });
        out
    }
    pub fn count(&self, me: &mut Me)
        requires self.is_sound(), self.has(old(me)), old(me).pc() is Entering || old(me).pc() is Woken,
        ensures final(me).moved(old(me), Pc::Limited),
    {
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.limited.value();
            self.limited.fetch_add_wrapping(Tracked(&mut s.limited), 1);
            proof {
                bounds(s.state@);
                me.place.borrow().agree(&s.places);
                let ghost pc = me.pc();
                let ghost w = me.index as nat;
                all_names(s.state@, w);
                at_most_all(s.state@);
                if pc is Entering { step(&mut s, me.place.borrow_mut(), Step::Count); } else { step(&mut s, me.place.borrow_mut(), Step::WokenStays); }

            }
        });
    }
    pub fn uncount(&self, me: &mut Me)
        requires self.is_sound(), self.has(old(me)), old(me).pc() is Limited || old(me).pc() is ExitCounted,
        ensures final(me).moved(old(me), Pc::Exit1),
    {
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.limited.value();
            self.limited.fetch_sub_wrapping(Tracked(&mut s.limited), 1);
            proof {
                bounds(s.state@);
                me.place.borrow().agree(&s.places);
                let ghost pc = me.pc();
                let ghost w = me.index as nat;
                all_names(s.state@, w);
                at_most_all(s.state@);
                counts_me(s.state@, w);
                if pc is Limited { step(&mut s, me.place.borrow_mut(), Step::Leave); }
                step(&mut s, me.place.borrow_mut(), Step::Uncount);

            }
        });
    }
    pub fn counted(&self, me: &mut Me) -> (out: usize)
        requires self.is_sound(), self.has(old(me)), old(me).pc() is Exit3 || old(me).pc() is DeepSet,
        ensures final(me).moved(old(me), if old(me).pc() is DeepSet { Pc::DeepSet } else if out == 0 { Pc::Exit4 } else { Pc::Awake }),
    {
        let out;
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.limited.value();
            out = self.limited.load(Tracked(&s.limited));
            proof {
                bounds(s.state@);
                me.place.borrow().agree(&s.places);
                let ghost pc = me.pc();
                let ghost w = me.index as nat;
                all_names(s.state@, w);
                if pc is Exit3 && x == 0 { step(&mut s, me.place.borrow_mut(), Step::SeeNoLimited); }
                if pc is Exit3 && x > 0 { step(&mut s, me.place.borrow_mut(), Step::SeeLimited); }

            }
        });
        out
    }
    pub fn try_uncount(&self, seen: usize, me: &mut Me) -> (out: Result<usize, usize>)
        requires self.is_sound(), self.has(old(me)), old(me).pc() is DeepSet, seen > 1,
        ensures final(me).moved(old(me), if out is Ok { Pc::Deep } else { Pc::DeepSet }),
    {
        let less = seen - 1;
        let out;
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.limited.value();
            out = self.limited.compare_exchange(Tracked(&mut s.limited), seen, less);
            proof {
                bounds(s.state@);
                me.place.borrow().agree(&s.places);
                let ghost pc = me.pc();
                let ghost w = me.index as nat;
                all_names(s.state@, w);
                if out is Ok { step(&mut s, me.place.borrow_mut(), Step::SleepDeep); }

            }
        });
        out
    }
    pub fn is_watched(&self, me: &mut Me) -> (out: bool)
        requires self.is_sound(), self.has(old(me)), 
        ensures final(me).moved(old(me), if out && old(me).pc() is Direct { Pc::Deep } else { old(me).pc() }),
    {
        let out;
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.watcher.value();
            out = self.watcher.load(Tracked(&s.watcher));
            proof {
                bounds(s.state@);
                me.place.borrow().agree(&s.places);
                let ghost pc = me.pc();
                let ghost w = me.index as nat;
                all_names(s.state@, w);
                if pc is Direct && x != 0 { step(&mut s, me.place.borrow_mut(), Step::DirectSleeps); }

            }
        });
        out != 0
    }
    pub fn try_watch(&self, me: &mut Me) -> (out: bool)
        requires self.is_sound(), self.has(old(me)), old(me).pc() is Limited,
        ensures final(me).moved(old(me), if out { Pc::Watch } else { Pc::Limited }),
    {
        let number = me.index + 1;
        let out;
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.watcher.value();
            out = self.watcher.compare_exchange(Tracked(&mut s.watcher), 0, number);
            proof {
                bounds(s.state@);
                me.place.borrow().agree(&s.places);
                let ghost pc = me.pc();
                let ghost w = me.index as nat;
                all_names(s.state@, w);
                if out is Ok { step(&mut s, me.place.borrow_mut(), Step::Establish); }

            }
        });
        out.is_ok()
    }
    pub fn end_watch(&self, me: &mut Me)
        requires self.is_sound(), self.has(old(me)), old(me).pc() is Watch,
        ensures final(me).moved(old(me), Pc::ExitCounted),
    {
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.watcher.value();
            self.watcher.store(Tracked(&mut s.watcher), 0);
            proof {
                bounds(s.state@);
                me.place.borrow().agree(&s.places);
                let ghost pc = me.pc();
                let ghost w = me.index as nat;
                all_names(s.state@, w);
                step(&mut s, me.place.borrow_mut(), Step::WatchEnds);

            }
        });
    }
    pub fn set_resting(&self, me: &mut Me)
        requires self.is_sound(), self.has(old(me)), self.watched(), old(me).pc() is Watch,
        ensures final(me).moved(old(me), Pc::RestSet),
    {
        let number = me.index + 1;
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.resting.value();
            self.resting.store(Tracked(&mut s.resting), number);
            proof {
                bounds(s.state@);
                me.place.borrow().agree(&s.places);
                let ghost pc = me.pc();
                let ghost w = me.index as nat;
                all_names(s.state@, w);
                step(&mut s, me.place.borrow_mut(), Step::WriteResting);

            }
        });
    }
    pub fn clear_resting(&self, me: &mut Me)
        requires self.is_sound(), self.has(old(me)), old(me).pc() is RestSet || old(me).pc() is RestClear,
        ensures final(me).moved(old(me), Pc::Watch),
    {
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.resting.value();
            self.resting.store(Tracked(&mut s.resting), 0);
            proof {
                bounds(s.state@);
                me.place.borrow().agree(&s.places);
                let ghost pc = me.pc();
                let ghost w = me.index as nat;
                all_names(s.state@, w);
                if pc is RestSet { step(&mut s, me.place.borrow_mut(), Step::NotAll); }
                step(&mut s, me.place.borrow_mut(), Step::ClearResting);

            }
        });
    }
    pub fn is_resting(&self, me: &mut Me) -> (out: bool)
        requires self.is_sound(), self.has(old(me)), old(me).pc() is Exit2,
        ensures final(me).moved(old(me), if out { Pc::Exit2 } else { Pc::Exit3 }),
    {
        let out;
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.resting.value();
            out = self.resting.load(Tracked(&s.resting));
            proof {
                bounds(s.state@);
                me.place.borrow().agree(&s.places);
                let ghost pc = me.pc();
                let ghost w = me.index as nat;
                all_names(s.state@, w);
                if x == 0 { step(&mut s, me.place.borrow_mut(), Step::SeeNoResting); }

            }
        });
        out != 0
    }
    pub fn take_resting(&self, me: &mut Me) -> (out: Option<usize>)
        requires self.is_sound(), self.has(old(me)), old(me).pc() is Exit2,
        ensures final(me).moved(old(me), match out { Some(r) => Pc::Poke(r as nat), None => Pc::Exit3 }), out is Some ==> out->0 < self.workers(),
    {
        let out;
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.resting.value();
            out = self.resting.swap(Tracked(&mut s.resting), 0);
            proof {
                bounds(s.state@);
                me.place.borrow().agree(&s.places);
                let ghost pc = me.pc();
                let ghost w = me.index as nat;
                all_names(s.state@, w);
                if x == 0 { step(&mut s, me.place.borrow_mut(), Step::SeeNoResting); } else { step(&mut s, me.place.borrow_mut(), Step::SeeResting); }

            }
        });
        if out == 0 { None } else { Some(out - 1) }
    }

    // For events: whether there can be some, and who is there for them.
    pub fn is_used(&self, by: &mut Option<Attend>) -> (out: bool)
        requires self.is_sound(), self.attends(*old(by)),
        ensures self.attends(*final(by)), !out ==> *final(by) is None,
    {
        let out;
        let (had, Tracked(owed)) = take_debt(by);
        let tracked mut owed = owed;
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.used.value();
            out = self.used.load(Tracked(&s.used));
            proof {
                if had && (x == 0) {
                    let tracked mut debt = owed.tracked_unwrap();
                    bounds(s.state@);
                    debt.agree(&s.debts);
                    assert(s.debts@.dom().contains(debt.key()) && s.state@.owed.dom().contains(debt.key()));
                    let ghost w = 0nat;
                    let ghost which = Step::SeeNoUse(debt.key());
                    pay(&mut s, &mut debt, w, which);
                    owed = Some(debt);
                }
            }
        });
        if had && !(out == 0) { *by = Some(Attend { debt: Tracked(owed.tracked_unwrap()) }); }
        out != 0
    }
    pub fn is_waited_for(&self, by: &mut Option<Attend>) -> (out: bool)
        requires self.is_sound(), self.attends(*old(by)),
        ensures self.attends(*final(by)), out ==> *final(by) is None,
    {
        let out;
        let (had, Tracked(owed)) = take_debt(by);
        let tracked mut owed = owed;
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.role.value();
            out = self.role.load(Tracked(&s.role));
            proof {
                if had && (x != 0) {
                    let tracked mut debt = owed.tracked_unwrap();
                    bounds(s.state@);
                    debt.agree(&s.debts);
                    assert(s.debts@.dom().contains(debt.key()) && s.state@.owed.dom().contains(debt.key()));
                    let ghost w = 0nat;
                    let ghost which = Step::SeeWaiter(debt.key());
                    pay(&mut s, &mut debt, w, which);
                    owed = Some(debt);
                }
            }
        });
        if had && !(out != 0) { *by = Some(Attend { debt: Tracked(owed.tracked_unwrap()) }); }
        out != 0
    }
    pub fn is_searched(&self, by: &mut Option<Attend>) -> (out: bool)
        requires self.is_sound(), self.needs(*old(by)),
        ensures self.needs(*final(by)), out ==> *final(by) is None,
    {
        let out;
        let (had, Tracked(owed)) = take_debt(by);
        let tracked mut owed = owed;
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.searching.value();
            out = self.searching.load(Tracked(&s.searching));
            proof {
                if had && (x != 0) {
                    let tracked mut debt = owed.tracked_unwrap();
                    bounds(s.state@);
                    debt.agree(&s.debts);
                    assert(s.debts@.dom().contains(debt.key()) && s.state@.owed.dom().contains(debt.key()));
                    lowest(x);
                    let ghost w = u64_trailing_zeros(x) as nat;
                    assert(s.state@.searching.contains(w));
                    let ghost which = Step::SeeSearch(debt.key());
                    pay(&mut s, &mut debt, w, which);
                    owed = Some(debt);
                }
            }
        });
        if had && !(out != 0) { *by = Some(Attend { debt: Tracked(owed.tracked_unwrap()) }); }
        out != 0
    }
    pub fn sleepers(&self, by: &mut Option<Attend>) -> (out: u64)
        requires self.is_sound(), self.needs(*old(by)),
        ensures self.needs(*final(by)), out == 0 ==> *final(by) is None, forall|w: nat| #[trigger] bit(out, w) ==> w < self.workers(),
    {
        let out;
        let (had, Tracked(owed)) = take_debt(by);
        let tracked mut owed = owed;
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.asleep.value();
            out = self.asleep.load(Tracked(&s.asleep));
            proof {
                assert forall|w: nat| #[trigger] bit(x, w) implies w < self.workers() by { assert(s.state@.asleep.contains(w)); }
                if had && (x == 0) {
                    let tracked mut debt = owed.tracked_unwrap();
                    bounds(s.state@);
                    debt.agree(&s.debts);
                    assert(s.debts@.dom().contains(debt.key()) && s.state@.owed.dom().contains(debt.key()));
                    let ghost w = 0nat;
                    assert(s.state@.asleep =~= Set::empty()) by { no_bits(); assert forall|v: nat| !s.state@.asleep.contains(v) by { assert(!bit(x, v)); } }
                    let ghost which = Step::SeeNobody(debt.key());
                    pay(&mut s, &mut debt, w, which);
                    owed = Some(debt);
                }
            }
        });
        if had && !(out == 0) { *by = Some(Attend { debt: Tracked(owed.tracked_unwrap()) }); }
        out
    }
    // Spare work. Whoever has made it spare sees to the bit first.
    pub fn see_offer(&self, pile: Pile) -> (out: Result<Attend, Pile>)
        requires self.is_sound(), pile.spare, self.is_piled(&pile),
        ensures match out { Ok(need) => self.shows(&need, pile.worker as nat), Err(same) => same.spare && same.worker == pile.worker && self.is_piled(&same) },
    {
        let Pile { worker, spare, debt: Tracked(debt) } = pile;
        let tracked mut debt = debt;
        let mask = 1u64 << (worker as u64);
        let out;
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.offered.value();
            out = self.offered.load(Tracked(&s.offered));
            proof {
                bits_cleared(x, worker as u64);
                if bit(x, worker as nat) {
                    let ghost which = Step::SeeOffer(debt.key());
                    show(&mut s, &mut debt, worker as nat, which);
                }
            }
        });
        if out & mask == 0 { Err(Pile { worker, spare, debt: Tracked(debt) }) } else { Ok(Attend { debt: Tracked(debt) }) }
    }
    pub fn offer(&self, pile: Pile) -> (out: Attend)
        requires self.is_sound(), pile.spare, self.is_piled(&pile),
        ensures self.shows(&out, pile.worker as nat),
    {
        let Pile { worker, spare, debt: Tracked(debt) } = pile;
        let tracked mut debt = debt;
        let mask = 1u64 << (worker as u64);
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.offered.value();
            let _ = self.offered.fetch_or(Tracked(&mut s.offered), mask);
            proof {
                bits_set(x, worker as u64);
                let ghost which = Step::Offers(debt.key());
                show(&mut s, &mut debt, worker as nat, which);
            }
        });
        Attend { debt: Tracked(debt) }
    }
    // Both stand for the spare work of one queue, so one call is enough for them.
    pub fn join(&self, held: Attend, more: Attend) -> (out: Attend)
        requires self.is_sound(), more.debt@.value() is Offered, self.shows(&held, more.queue()), self.shows(&more, more.queue()),
        ensures self.shows(&out, more.queue()),
    {
        let ghost worker = more.queue();
        let Attend { debt: Tracked(one) } = held;
        let Attend { debt: Tracked(two) } = more;
        let tracked mut one = one;
        let tracked mut two = two;
        open_atomic_invariant!(self.shared.borrow() => s => {
            proof {
                one.disjoint(&two);
                one.agree(&s.debts);
                two.agree(&s.debts);
                assert(s.debts@.dom().contains(one.key()) && s.state@.owed.dom().contains(one.key()));
                assert(s.debts@.dom().contains(two.key()) && s.state@.owed.dom().contains(two.key()));
                bounds(s.state@);
                let ghost which = Step::Join(one.key(), two.key());
                pay(&mut s, &mut one, worker, which);
            }
        });
        Attend { debt: Tracked(two) }
    }
    pub fn is_offered(&self, empty: &Empty<'_>) -> bool
        requires self.is_sound(), empty.worker < self.workers(),
    {
        let mask = 1u64 << (empty.worker as u64);
        let out;
        open_atomic_invariant!(self.shared.borrow() => s => { out = self.offered.load(Tracked(&s.offered)); });
        out & mask != 0
    }
    pub fn withdraw(&self, empty: Empty<'_>)
        requires self.is_sound(), empty.worker < self.workers(),
    {
        let mask = 1u64 << (empty.worker as u64);
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.offered.value();
            self.offered.fetch_and(Tracked(&mut s.offered), !mask);
            proof {
                bits_cleared(x, empty.worker as u64);
                let ghost w = empty.worker as nat;
                // Reconcile the last removal at the locked empty cut, before clearing the bit.
                kept(s.state@, w, Step::Taken(0));
                let ghost drained = s.state@.next(w, Step::Taken(0));
                kept(drained, w, Step::Withdraw);
                let ghost t = drained.next(w, Step::Withdraw);
                assert(spots(t) =~= spots(s.state@));
                s.state = Ghost(t);
            }
        });
    }
    pub fn offers(&self, me: &mut Me) -> (out: u64)
        requires self.is_sound(), self.has(old(me)),
        ensures
            final(me).same_but(old(me)),
            forall|v: nat| v < self.workers() && v != old(me).worker() && !#[trigger] bit(out, v) ==> final(me).saw().contains(v),
            forall|v: nat| #[trigger] bit(out, v) ==> v < self.workers(),
    {
        let mask = 1u64 << (me.index as u64);
        let x;
        open_atomic_invariant!(self.shared.borrow() => s => {
            x = self.offered.load(Tracked(&s.offered));
            proof {
                bounds(s.state@);
                me.place.borrow().agree(&s.places);
                let ghost w = me.index as nat;
                all_names(s.state@, w);
                bits_cleared(x, me.index as u64);
                assert forall|v: nat| #[trigger] bit(x, v) implies v < self.workers() by { assert(s.state@.offered.contains(v)); }
                let ghost offered = s.state@.offered;
                step(&mut s, me.place.borrow_mut(), Step::SeeOffers);
                assert forall|v: nat| v < self.workers() && !#[trigger] bit(x, v) implies me.saw().contains(v) by { assert(!offered.contains(v)); assert(Set::<nat>::range(0, self.workers()).contains(v)); }
            }
        });
        x & !mask
    }
    // Before a worker is called, and after a call that failed.
    pub fn aim(&self, worker: usize) -> (out: Aim)
        requires self.is_sound(), worker < self.workers(),
        ensures self.aims(&out), out.worker == worker,
    {
        let mask = 1u64 << (worker as u64);
        let tracked mut made = None;
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.searching.value();
            let _ = self.searching.fetch_or(Tracked(&mut s.searching), mask);
            proof {
                bits_set(x, worker as u64);
                bounds(s.state@);
                let ghost i = s.state@.made;
                let ghost t = s.state@.next(worker as nat, Step::Aim);
                kept(s.state@, worker as nat, Step::Aim);
                assert(!s.state@.owed.dom().contains(i));
                let tracked debt = s.debts.insert(i, Owed::Try(worker as nat));
                made = Some(debt);
                assert(s.debts@ =~= t.owed);
                assert(spots(t) =~= spots(s.state@));
                s.state = Ghost(t);
            }
        });
        Aim { worker, debt: Tracked(made.tracked_unwrap()) }
    }
    pub fn hit(&self, aim: Aim, by: &mut Option<Attend>) -> (out: Result<Wake, Missed>)
        requires self.is_sound(), self.aims(&aim), self.needs(*old(by)),
        ensures self.needs(*final(by)), match out {
            Ok(wake) => wake.worker == aim.worker && self.is_owed(wake.worker, wake.debt@, Owed::Wake(wake.worker as nat)) && *final(by) is None,
            Err(missed) => missed.worker == aim.worker,
        },
    {
        let Aim { worker, debt: Tracked(debt) } = aim;
        let tracked mut debt = debt;
        let mask = 1u64 << (worker as u64);
        let out;
        let (had, Tracked(owed)) = take_debt(by);
        let tracked mut owed = owed;
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.asleep.value();
            out = self.asleep.fetch_and(Tracked(&mut s.asleep), !mask);
            proof {
                bits_cleared(x, worker as u64);
                bounds(s.state@);
                debt.agree(&s.debts);
                let ghost w = worker as nat;
                let ghost i = debt.key();
                assert(s.debts@.dom().contains(i) && s.state@.owed.dom().contains(i));
                if bit(x, w) {
                    let ghost a: Option<nat> = if had { Some(owed->0.key()) } else { None };
                    if had { owed.tracked_borrow().agree(&s.debts); assert(s.debts@.dom().contains(a->0) && s.state@.owed.dom().contains(a->0)); }
                    let ghost t = s.state@.next(w, Step::Hit(i, a));
                    kept(s.state@, w, Step::Hit(i, a));
                    if had {
                        let tracked mut paid = owed.tracked_unwrap();
                        paid.update(&mut s.debts, Owed::Done);
                        owed = Some(paid);
                    }
                    debt.update(&mut s.debts, Owed::Wake(w));
                    assert(s.debts@ =~= t.owed);
                    assert(spots(t) =~= spots(s.state@));
                    s.state = Ghost(t);
                } else {
                    same_bits(s.asleep.value(), x);
                    let ghost t = s.state@.next(w, Step::Miss(i));
                    kept(s.state@, w, Step::Miss(i));
                    debt.update(&mut s.debts, Owed::Done);
                    assert(s.debts@ =~= t.owed);
                    assert(spots(t) =~= spots(s.state@));
                    s.state = Ghost(t);
                }
            }
        });
        if out & mask != 0 { Ok(Wake { worker, debt: Tracked(debt) }) } else {
            if had { *by = Some(Attend { debt: Tracked(owed.tracked_unwrap()) }); }
            Err(Missed { worker })
        }
    }
    pub fn stop_search(&self, worker: usize)
        requires self.is_sound(), worker < self.workers(),
    {
        let mask = 1u64 << (worker as u64);
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.searching.value();
            let _ = self.searching.fetch_and(Tracked(&mut s.searching), !mask);
            proof {
                bits_cleared(x, worker as u64);
                let ghost t = s.state@.next(worker as nat, Step::Unsearch);
                kept(s.state@, worker as nat, Step::Unsearch);
                assert(spots(t) =~= spots(s.state@));
                s.state = Ghost(t);
            }
        });
    }
    // The worker itself is back.
    pub fn is_searching(&self, me: &mut Me) -> (out: bool)
        requires self.is_sound(), self.has(old(me)),
        ensures final(me).is(old(me)), final(me).place@.value() == (old(me).pc(), old(me).at(), Seen { quiet: old(me).seen().quiet || !out, ..old(me).seen() }, old(me).bed(), old(me).saw()),
    {
        let mask = 1u64 << (me.index as u64);
        let x;
        open_atomic_invariant!(self.shared.borrow() => s => {
            x = self.searching.load(Tracked(&s.searching));
            proof {
                bounds(s.state@);
                me.place.borrow().agree(&s.places);
                let ghost w = me.index as nat;
                all_names(s.state@, w);
                bits_cleared(x, me.index as u64);
                if !bit(x, w) {
                    assert(s.state@.searching.remove(w) =~= s.state@.searching);
                    step(&mut s, me.place.borrow_mut(), Step::Found);
                }
            }
        });
        x & mask != 0
    }
    pub fn clear_searching(&self, me: &mut Me)
        requires self.is_sound(), self.has(old(me)),
        ensures final(me).is(old(me)), final(me).place@.value() == (old(me).pc(), old(me).at(), Seen { quiet: true, ..old(me).seen() }, old(me).bed(), old(me).saw()),
    {
        let mask = 1u64 << (me.index as u64);
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.searching.value();
            let _ = self.searching.fetch_and(Tracked(&mut s.searching), !mask);
            proof {
                bounds(s.state@);
                me.place.borrow().agree(&s.places);
                let ghost w = me.index as nat;
                all_names(s.state@, w);
                bits_cleared(x, me.index as u64);
                step(&mut s, me.place.borrow_mut(), Step::Found);
            }
        });
    }

    // The role to wait for events, for one worker at a time.
    pub open spec fn may_look(&self, me: &Me) -> bool {
        self.has(me) && (sleeps(on_way(me.pc())) && me.is_ready() || on_way(me.pc()) is Awake && (me.pc() is Exit3 ==> !self.watched()))
    }
    pub open spec fn without_role(me: &Me) -> Place { if on_way(me.pc()) is Awake { Place::Out } else { Place::Bell } }
    pub fn has_use(&self, me: &mut Me) -> (out: bool)
        requires self.is_sound(), self.may_look(old(me)),
        ensures final(me).stands(old(me), if out { Place::Trying } else { Self::without_role(old(me)) }),
    {
        let out;
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.used.value();
            out = self.used.load(Tracked(&s.used));
            proof {
                bounds(s.state@);
                me.place.borrow().agree(&s.places);
                let ghost w = me.index as nat;
                all_names(s.state@, w);
                if me.pc() is Entering { step(&mut s, me.place.borrow_mut(), Step::PlainSleeps); }
                else if me.pc() is Exit3 { step(&mut s, me.place.borrow_mut(), Step::NoneWatched); }
                all_names(s.state@, w);
                if x > 0 { step(&mut s, me.place.borrow_mut(), Step::SeeUsed); }
                else if !(me.pc() is Awake) { step(&mut s, me.place.borrow_mut(), Step::SeeUnused); }
            }
        });
        out != 0
    }
    pub fn is_taken(&self, me: &mut Me) -> (out: bool)
        requires self.is_sound(), self.knows(old(me)), old(me).at() == Place::Trying,
        ensures final(me).is(old(me)), final(me).place@.value() == (old(me).pc(), if out { if old(me).pc() is Awake { Place::Out } else { Place::Bell } } else { Place::Trying }, old(me).seen(), old(me).bed(), old(me).saw()),
    {
        let out;
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.role.value();
            out = self.role.load(Tracked(&s.role));
            proof {
                bounds(s.state@);
                me.place.borrow().agree(&s.places);
                let ghost w = me.index as nat;
                all_names(s.state@, w);
                if x != 0 { step(&mut s, me.place.borrow_mut(), Step::SeeRole); }
            }
        });
        out != 0
    }
    pub fn try_role(&self, me: &mut Me) -> (out: bool)
        requires self.is_sound(), self.knows(old(me)), old(me).at() == Place::Trying,
        ensures final(me).is(old(me)), final(me).place@.value() == (old(me).pc(), if old(me).pc() is Awake { if out { Place::Looking } else { Place::Out } } else if out { Place::Queue } else { Place::Bell }, old(me).seen(), old(me).bed(), old(me).saw()),
    {
        let number = me.index + 1;
        let out;
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.role.value();
            out = self.role.compare_exchange(Tracked(&mut s.role), 0, number);
            proof {
                bounds(s.state@);
                me.place.borrow().agree(&s.places);
                let ghost w = me.index as nat;
                all_names(s.state@, w);
                if x == 0 { step(&mut s, me.place.borrow_mut(), Step::TakeRole); } else { step(&mut s, me.place.borrow_mut(), Step::SeeRole); }
            }
        });
        out.is_ok()
    }
    pub fn end_role(&self, me: &mut Me)
        requires self.is_sound(), self.knows(old(me)), old(me).at() == Place::Leaving || old(me).at() == Place::Looking,
        ensures final(me).is(old(me)), final(me).place@.value() == (old(me).pc(), Place::Out, old(me).seen(), old(me).bed(), old(me).saw()),
    {
        open_atomic_invariant!(self.shared.borrow() => s => {
            self.role.store(Tracked(&mut s.role), 0);
            proof {
                bounds(s.state@);
                me.place.borrow().agree(&s.places);
                let ghost w = me.index as nat;
                all_names(s.state@, w);
                step(&mut s, me.place.borrow_mut(), Step::EndRole);
            }
        });
    }
    // The token.
    pub fn make_bed(&self, me: &mut Me, in_queue: bool)
        requires self.is_sound(), self.knows(old(me)), old(me).bed() is Unset, old(me).at() == if in_queue { Place::Queue } else { Place::Bell },
        ensures final(me).is(old(me)), final(me).place@.value() == (old(me).pc(), old(me).at(), old(me).seen(), Bed::Set, old(me).saw()),
    {
        let seat = &self.seats[me.index];
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost s0 = s;
            let tracked mut p;
            proof { bed_of(self.k(), s, me.index as nat); p = s.beds.tracked_remove(me.index as nat); }
            seat.in_queue.store(Tracked(&mut p), in_queue);
            proof {
                s.beds.tracked_insert(me.index as nat, p);
                bounds(s.state@);
                me.place.borrow().agree(&s.places);
                let ghost w = me.index as nat;
                all_names(s.state@, w);
                step(&mut s, me.place.borrow_mut(), Step::MakeBed);
                bed_back(self.k(), s0, s, w);
            }
        });
    }
    pub fn try_park(&self, me: &mut Me) -> (out: bool)
        requires self.is_sound(), self.knows(old(me)), old(me).bed() is Set, old(me).at() == Place::Bell || old(me).at() == Place::Queue,
        ensures final(me).is(old(me)), final(me).place@.value() == (old(me).pc(), old(me).at(), old(me).seen(), if out { Bed::Waits } else { Bed::Set }, old(me).saw()),
    {
        let seat = &self.seats[me.index];
        let out;
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost s0 = s;
            let tracked mut p;
            proof { token_of(self.k(), s, me.index as nat); p = s.tokens.tracked_remove(me.index as nat); }
            out = seat.token.compare_exchange(Tracked(&mut p), 0, 1);
            proof {
                s.tokens.tracked_insert(me.index as nat, p);
                bounds(s.state@);
                me.place.borrow().agree(&s.places);
                let ghost w = me.index as nat;
                all_names(s.state@, w);
                assert(!s.state@.parked[w]);
                step(&mut s, me.place.borrow_mut(), Step::TryPark);
                token_back(self.k(), s0, s, w);
            }
        });
        out.is_ok()
    }
    pub fn is_parked(&self, worker: usize) -> bool
        requires self.is_sound(), worker < self.workers(),
    {
        let seat = &self.seats[worker];
        let out;
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost s0 = s;
            let tracked p;
            proof { token_of(self.k(), s, worker as nat); p = s.tokens.tracked_remove(worker as nat); }
            out = seat.token.load(Tracked(&p));
            proof { s.tokens.tracked_insert(worker as nat, p); token_back(self.k(), s0, s, worker as nat); }
        });
        out == 1
    }
    pub fn take_token(&self, me: &mut Me) -> (out: bool)
        requires self.is_sound(), self.knows(old(me)), old(me).at() == Place::Bell || old(me).at() == Place::Queue, sleeps(old(me).pc()),
        ensures final(me).is(old(me)), final(me).place@.value() == (over(old(me).pc()), if old(me).at() == Place::Queue { Place::Leaving } else { Place::Out }, old(me).seen().forgotten(), Bed::Unset, old(me).saw()),
    {
        let seat = &self.seats[me.index];
        let out;
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost s0 = s;
            let tracked mut p;
            proof { token_of(self.k(), s, me.index as nat); p = s.tokens.tracked_remove(me.index as nat); }
            out = seat.token.swap(Tracked(&mut p), 0);
            proof {
                s.tokens.tracked_insert(me.index as nat, p);
                bounds(s.state@);
                me.place.borrow().agree(&s.places);
                let ghost w = me.index as nat;
                all_names(s.state@, w);
                assert(s.state@.token.dom().contains(w));
                let ghost which = match me.pc() { Pc::Deep => Step::DeepEnds, Pc::Rest => Step::RestEnds, Pc::Plain => Step::PlainEnds, _ => Step::LimitedEnds };
                step(&mut s, me.place.borrow_mut(), which);
                token_back(self.k(), s0, s, w);
            }
        });
        out == 2
    }
    pub fn notify(&self, worker: usize) -> (out: Option<Ring>)
        requires self.is_sound(), worker < self.workers(),
        ensures out is Some ==> out->0.worker == worker && self.is_owed(worker, out->0.debt@, Owed::Ring(worker as nat)),
    {
        let seat = &self.seats[worker];
        let old_token;
        let tracked mut made = None;
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost s0 = s;
            let tracked mut p;
            proof {
                token_of(self.k(), s, worker as nat);
                p = s.tokens.tracked_remove(worker as nat);
            }
            old_token = seat.token.swap(Tracked(&mut p), 2);
            proof {
                s.tokens.tracked_insert(worker as nat, p);
                let ghost v = worker as nat;
                all_names(s.state@, v);
                bounds(s.state@);
                let ghost i = s.state@.made;
                let ghost parked = s.state@.parked[v];
                assert(!s.state@.owed.dom().contains(i));
                kept(s.state@, v, Step::Told);
                let ghost t = s.state@.next(v, Step::Told);
                assert(spots(t) =~= spots(s.state@));
                s.state = Ghost(t);
                if parked {
                    let tracked debt = s.debts.insert(i, Owed::Ring(v));
                    made = Some(debt);
                }
                assert(s.debts@ =~= s.state@.owed);
                token_back(self.k(), s0, s, v);
            }
        });
        if old_token == 1 { Some(Ring { worker: worker, debt: Tracked(made.tracked_unwrap()) }) } else { None }
    }
    pub fn wake(&self, wake: Wake) -> (out: Option<Ring>)
        requires self.is_sound(), self.is_owed(wake.worker, wake.debt@, Owed::Wake(wake.worker as nat)),
        ensures out is Some ==> out->0.worker == wake.worker && self.is_owed(wake.worker, out->0.debt@, Owed::Ring(wake.worker as nat)),
    {
        let Wake { worker, debt: Tracked(debt) } = wake;
        let tracked mut debt = debt;
        let seat = &self.seats[worker];
        let old_token;
        let tracked mut made = None;
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost s0 = s;
            let tracked mut p;
            proof {
                token_of(self.k(), s, worker as nat);
                p = s.tokens.tracked_remove(worker as nat);
            }
            old_token = seat.token.swap(Tracked(&mut p), 2);
            proof {
                s.tokens.tracked_insert(worker as nat, p);
                let ghost v = worker as nat;
                all_names(s.state@, v);
                bounds(s.state@);
                let ghost i = s.state@.made;
                let ghost parked = s.state@.parked[v];
                assert(!s.state@.owed.dom().contains(i));
                bounds(s.state@);
                debt.agree(&s.debts);
                let ghost d = debt.key();
                assert(s.debts@.dom().contains(d) && s.state@.owed.dom().contains(d));
                kept(s.state@, v, Step::DoCall(d));
                let ghost t = s.state@.next(v, Step::DoCall(d));
                debt.update(&mut s.debts, Owed::Done);
                assert(spots(t) =~= spots(s.state@));
                s.state = Ghost(t);
                if parked {
                    let tracked debt = s.debts.insert(i, Owed::Ring(v));
                    made = Some(debt);
                }
                assert(s.debts@ =~= s.state@.owed);
                token_back(self.k(), s0, s, v);
            }
        });
        if old_token == 1 { Some(Ring { worker: worker, debt: Tracked(made.tracked_unwrap()) }) } else { None }
    }
    pub fn relieve(&self, me: &mut Me, sleeper: usize) -> (out: Option<Ring>)
        requires self.is_sound(), self.has(old(me)), old(me).pc() == Pc::Poke(sleeper as nat) || old(me).pc() == Pc::Wake(sleeper as nat), sleeper < self.workers(),
        ensures final(me).moved(old(me), if old(me).pc() is Poke { Pc::Exit3 } else { Pc::Awake }),
            out is Some ==> out->0.worker == sleeper && self.is_owed(sleeper, out->0.debt@, Owed::Ring(sleeper as nat)),
    {
        let seat = &self.seats[sleeper];
        let old_token;
        let tracked mut made = None;
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost s0 = s;
            let tracked mut p;
            proof {
                token_of(self.k(), s, sleeper as nat);
                p = s.tokens.tracked_remove(sleeper as nat);
            }
            old_token = seat.token.swap(Tracked(&mut p), 2);
            proof {
                s.tokens.tracked_insert(sleeper as nat, p);
                let ghost v = sleeper as nat;
                all_names(s.state@, v);
                bounds(s.state@);
                let ghost i = s.state@.made;
                let ghost parked = s.state@.parked[v];
                assert(!s.state@.owed.dom().contains(i));
                bounds(s.state@);
                me.place.borrow().agree(&s.places);
                let ghost w = me.index as nat;
                all_names(s.state@, w);
                if me.pc() is Poke { step(&mut s, me.place.borrow_mut(), Step::DoPoke); } else { step(&mut s, me.place.borrow_mut(), Step::DoWake); }
                if parked {
                    let tracked debt = s.debts.insert(i, Owed::Ring(v));
                    made = Some(debt);
                }
                assert(s.debts@ =~= s.state@.owed);
                token_back(self.k(), s0, s, v);
            }
        });
        if old_token == 1 { Some(Ring { worker: sleeper, debt: Tracked(made.tracked_unwrap()) }) } else { None }
    }
    pub fn find(&self, ring: Ring) -> (out: RingAt)
        requires self.is_sound(), self.is_owed(ring.worker, ring.debt@, Owed::Ring(ring.worker as nat)),
        ensures out.worker == ring.worker, self.is_owed(ring.worker, out.debt@, Owed::RingAt(ring.worker as nat, out.in_queue)),
    {
        let Ring { worker, debt: Tracked(debt) } = ring;
        let tracked mut debt = debt;
        let seat = &self.seats[worker];
        let in_queue;
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost s0 = s;
            let tracked p;
            proof { bed_of(self.k(), s, worker as nat); p = s.beds.tracked_remove(worker as nat); }
            in_queue = seat.in_queue.load(Tracked(&p));
            proof {
                s.beds.tracked_insert(worker as nat, p);
                bounds(s.state@);
                debt.agree(&s.debts);
                let ghost d = debt.key();
                assert(s.debts@.dom().contains(d) && s.state@.owed.dom().contains(d));
                kept(s.state@, worker as nat, Step::SeeBed(d));
                let ghost t = s.state@.next(worker as nat, Step::SeeBed(d));
                debt.update(&mut s.debts, Owed::RingAt(worker as nat, in_queue));
                assert(s.debts@ =~= t.owed);
                assert(spots(t) =~= spots(s.state@));
                s.state = Ghost(t);
                bed_back(self.k(), s0, s, worker as nat);
            }
        });
        RingAt { worker, in_queue, debt: Tracked(debt) }
    }
    pub fn sees_bit(&self, me: &mut Me) -> (out: bool)
        requires self.is_sound(), self.has(old(me)),
        ensures final(me).stays(old(me)), final(me).seen() == (if out { Seen { bit: true, ..old(me).seen() } } else { old(me).seen() }),
    {
        let mask = 1u64 << (me.index as u64);
        let x;
        open_atomic_invariant!(self.shared.borrow() => s => {
            x = self.asleep.load(Tracked(&s.asleep));
            proof {
                bounds(s.state@);
                me.place.borrow().agree(&s.places);
                let ghost w = me.index as nat;
                all_names(s.state@, w);
                bits_cleared(x, me.index as u64);
                if bit(x, w) { step(&mut s, me.place.borrow_mut(), Step::SeeBit); }
            }
        });
        x & mask != 0
    }
    pub fn read_role(&self, Tracked(held): Tracked<Option<&Me>>) -> (out: usize)
        requires self.is_sound(), held.is_some() ==> self.knows(held.unwrap()) && held.unwrap().at() == Place::Queue,
        ensures held.is_some() ==> out == held.unwrap().worker() + 1,
    {
        let out;
        open_atomic_invariant!(self.shared.borrow() => s => {
            out = self.role.load(Tracked(&s.role));
            proof {
                if let Some(me) = held {
                    me.place.borrow().agree(&s.places);
                    reveal(holds);
                    assert(s.state@.place[me.worker() as nat] == Place::Queue);
                    assert(s.state@.role == Some(me.worker() as nat));
                }
            }
        });
        out
    }
    pub fn charge(&self, Tracked(credit): Tracked<Credit>) -> (out: (Use, Attend))
        requires self.is_sound(), credit.id() == self.k().capacity,
        ensures self.is_use(&out.0), self.attends(Some(out.1)),
    {
        let tracked mut one = None;
        let tracked mut attend = None;
        open_atomic_invariant!(self.shared.borrow() => s => {
            proof {
                credit.agree(&s.free);
                assert(s.free@.dom().contains(credit.key()));
                assert(s.free@.dom().remove(credit.key()).len() + 1 == s.free@.dom().len());
                s.free.delete_points_to(credit);
            }
            self.used.fetch_add_wrapping(Tracked(&mut s.used), 1);
            proof {
                bounds(s.state@);
                let ghost i = s.state@.made;
                let ghost t = s.state@.next(0, Step::Add);
                kept(s.state@, 0, Step::Add);
                assert(!s.state@.owed.dom().contains(i) && !s.state@.owed.dom().contains(i + 1));
                let tracked first = s.debts.insert(i, Owed::Attend);
                let tracked second = s.debts.insert(i + 1, Owed::Use);
                attend = Some(first);
                one = Some(second);
                assert(s.debts@ =~= t.owed);
                assert(spots(t) =~= spots(s.state@));
                s.state = Ghost(t);
            }
        });
        (Use { debt: Tracked(one.tracked_unwrap()) }, Attend { debt: Tracked(attend.tracked_unwrap()) })
    }
    pub fn release(&self, one: Use) -> (out: Tracked<Credit>)
        requires self.is_sound(), self.is_use(&one),
        ensures out@.id() == self.k().capacity,
    {
        let tracked credit;
        let Use { debt: Tracked(debt) } = one;
        let tracked mut debt = debt;
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.used.value();
            let _ = self.used.fetch_sub_wrapping(Tracked(&mut s.used), 1);
            proof {
                bounds(s.state@);
                debt.agree(&s.debts);
                assert(s.debts@.dom().contains(debt.key()) && s.state@.owed.dom().contains(debt.key()));
                assert(s.state@.used > 0) by { reveal(holds); some_use(s.state@, debt.key()); }
                let ghost which = Step::Remove(debt.key());
                pay(&mut s, &mut debt, 0, which);
                credit = refund(&mut s.free);
            }
        });
        Tracked(credit)
    }
}

proof fn counts_me(s: State, w: nat)
    requires holds(s), w < s.n, counted(s.pc[w]),
    ensures s.limited > 0,
{
    reveal(holds);
    let all = members(s.n, s.pc);
    assert(all.contains(w));
    assert(all.remove(w).len() + 1 == all.len());
}
}
}

#[verus_verify]
impl marks::Marks {
    #[verus_spec(out => with Tracked(credit): Tracked<marks::Credit>
        requires self.is_sound(), credit.id() == self.k().capacity,
        ensures self.is_use(&out.0), self.attends(Some(out.1)))]
    pub fn add(&self) -> (marks::Use, marks::Attend) { verus_exec_expr!(self.charge(Tracked(credit))) }

    #[verus_spec(with Tracked(r): Tracked<&mut marks::Refund>
        requires self.is_sound(), self.is_use(&one), old(r).slot is None,
        ensures final(r).slot is Some, final(r).slot->0.id() == self.k().capacity)]
    pub fn remove(&self, one: marks::Use) {
        let credit = self.release(one);
        proof! { r.slot = Some(credit.get()); }
    }

    #[verus_spec(out =>
        with Tracked(held): Tracked<Option<&marks::Me>>
        requires self.is_sound(), held.is_some() ==> self.knows(held.unwrap()) && held.unwrap().at() == Place::Queue,
        ensures held.is_some() ==> out == held.unwrap().worker() + 1,
    )]
    pub fn waiter(&self) -> usize { verus_exec_expr!(self.read_role(Tracked(held))) }

    #[verus_spec(out =>
        with Ghost(watched): Ghost<bool>, Tracked(free): Tracked<marks::Capacity>
        requires 1 <= workers <= 64, free@.dom().len() <= usize::MAX,
        ensures out.0.k().capacity == free.id(),
            out.0.is_sound(), out.0.workers() == workers, out.0.watched() == watched, out.1.len() == workers,
            forall|w: int| 0 <= w < workers ==> (#[trigger] out.1[w]).index == w && out.0.has(&out.1[w]) && out.1[w].pc() is Awake && out.1[w].seen() == (Seen { bit: false, queue: false, quiet: false }))]
    pub fn new(workers: usize) -> (Self, Vec<marks::Me>) { verus_exec_expr!(Self::make(workers, Ghost(watched), Tracked(free))) }
}

// Link the locked cuts to the duty state. The caller supplies the guard of
// this seat. Other runtime policies, including when to patrol, are external.
mod outside {
use super::*;
use super::marks::*;
use super::marks::Queued;
use std::sync::MutexGuard;
use super::physical::Queue;
verus! {
// Witness the offer precondition: two more movable tasks create a real Offer debt.
fn grew(marks: &Marks, worker: usize) -> (out: Pile)
    requires marks.is_sound(), worker < marks.workers(),
    ensures out.spare, out.worker == worker, marks.is_piled(&out),
{
    let tracked debt;
    open_atomic_invariant!(marks.shared.borrow() => s => {
        proof {
            let ghost w = worker as nat;
            let ghost i = s.state@.made;
            let ghost change = Step::Pile(s.state@.movable[w] + 2);
            bounds(s.state@);
            kept(s.state@, w, change);
            assert(!s.state@.owed.dom().contains(i));
            debt = s.debts.insert(i, Owed::Offer(w));
            let ghost t = s.state@.next(w, change);
            assert(spots(t) =~= spots(s.state@));
            s.state = Ghost(t);
        }
    });
    Pile { worker, spare: true, debt: Tracked(debt) }
}
// Look into the own queue under its lock. Then nobody can add a task at that moment.
fn has_work<T,R>(marks: &Marks, me: &mut Me, g:&MutexGuard<Queue<T,R>>) -> (out: bool)
    requires marks.is_sound(), marks.has(old(me)), std_specs::guarded(g).size() <= usize::MAX,
    ensures final(me).stays(old(me)), final(me).seen() == (if out { old(me).seen() } else { Seen { queue: true, ..old(me).seen() } }),
{
    let out = g.len() > 0;
    if !out { assert(std_specs::guarded(g).size() == 0); }
    open_atomic_invariant!(marks.shared.borrow() => s => {
        proof {
            bounds(s.state@);
            me.place.borrow().agree(&s.places);
            all_names(s.state@, me.index as nat);
            if !out {
                // The last removal may have been a steal. Reconcile the
                // conservative waiting flag only at a real empty cut.
                step(&mut s, me.place.borrow_mut(), Step::Emptied);
                step(&mut s, me.place.borrow_mut(), Step::SeeEmpty);
            }
        }
    });
    out
}
// Tasks of others may come to the own queue.
fn patrol(marks: &Marks, me: &mut Me)
    requires marks.is_sound(), marks.has(old(me)),
    ensures final(me).stays(old(me)), final(me).seen() == (Seen { queue: false, ..old(me).seen() }),
{
    open_atomic_invariant!(marks.shared.borrow() => s => {
        proof {
            bounds(s.state@);
            me.place.borrow().agree(&s.places);
            all_names(s.state@, me.index as nat);
            step(&mut s, me.place.borrow_mut(), Step::Forget);
            step(&mut s, me.place.borrow_mut(), Step::OwnPush);
        }
    });
}
// Add a task to the queue of another worker, under its lock.
fn push<T,R>(marks: &Marks, worker: usize, mut g:MutexGuard<Queue<T,R>>, task:T, pinned:bool) -> (out: Queued)
    requires marks.is_sound(), worker < marks.workers(), !std_specs::guarded(&g).closed,
        std_specs::guarded(&g).size() < usize::MAX,
    ensures out.worker == worker, marks.is_owed(worker, out.debt@, Owed::Tell(worker as nat)),
{
    let mark = g.enqueue(worker,task,pinned,false);
    assert(0 < std_specs::guarded(&g).size() <= usize::MAX);
    let tracked mut made = None;
    open_atomic_invariant!(marks.shared.borrow() => s => {
        proof {
            bounds(s.state@);
            let ghost i = s.state@.made;
            let ghost t = s.state@.next(worker as nat, Step::Push);
            kept(s.state@, worker as nat, Step::Push);
            assert(!s.state@.owed.dom().contains(i));
            let tracked debt = s.debts.insert(i, Owed::Tell(worker as nat));
            made = Some(debt);
            assert(s.debts@ =~= t.owed);
            assert(spots(t) =~= spots(s.state@));
            s.state = Ghost(t);
        }
    });
    let ready = mark.after_unlock(g);
    Queued { worker: ready.worker(), debt: Tracked(made.tracked_unwrap()) }
}

// Discharge this precise route at the call to notify the queue or ring the
// bell. DoRing gives no credit to a stale route for a different wait.
fn ring(marks:&Marks, at:RingAt) -> (out:Option<usize>)
    requires marks.is_sound(), marks.is_owed(at.worker, at.debt@, Owed::RingAt(at.worker as nat,at.in_queue)),
    ensures out == if at.in_queue { None } else { Some(at.worker) },
{
    let RingAt { worker, in_queue, debt: Tracked(debt) } = at;
    let tracked mut debt = debt;
    open_atomic_invariant!(marks.shared.borrow() => s => {
        proof {
            debt.agree(&s.debts);
            let ghost i = debt.key();
            bounds(s.state@);
            assert(s.debts@.dom().contains(i) && s.state@.owed.dom().contains(i));
            kept(s.state@,worker as nat,Step::DoRing(i));
            let ghost t = s.state@.next(worker as nat,Step::DoRing(i));
            debt.update(&mut s.debts,Owed::Done);
            assert(s.debts@ =~= t.owed);
            assert(spots(t) =~= spots(s.state@));
            s.state = Ghost(t);
        }
    });
    if in_queue { None } else { Some(worker) }
}

// Each step can be interleaved with any number of workers or timeouts.
fn publish<T,R>(d:&duty::Duty, marks:&Marks, worker:usize, g:MutexGuard<Queue<T,R>>, task:T, pinned:bool)
    requires d.is_sound(), d.records() == marks, marks.is_sound(), worker < marks.workers(),
        !std_specs::guarded(&g).closed, std_specs::guarded(&g).size() < usize::MAX,
{
    let queued = push(marks,worker,g,task,pinned);
    if let Ok(call) = d.tell(queued) {
        if let Some(at) = d.wake(call) {
            let endpoint = ring(marks,at);
            assert(endpoint is Some ==> endpoint->0 == worker);
        }
    }
}
}
}

#[path = "../src/duty.rs"]
mod duty;

// A real caller can create, spend and reuse the last credit.
#[verus_verify]
fn one_place() {
    proof_decl! {
        let tracked (free, mut pool) = marks::Capacity::new(Map::empty().insert(0nat, ()));
        let tracked credit = pool.split_points_to(0nat);
        let tracked mut r = marks::Refund { slot: None };
    }
    proof_with! { Tracked(free) }
    let (d, _) = duty::Duty::new(1, false);
    proof_with! { Tracked(credit) }
    let (one, _) = d.add();
    proof_with! { Tracked(&mut r) }
    d.remove(one);
    proof_with! { Tracked(r.slot.tracked_unwrap()) }
    let _again = d.add();
}
fn main() {}
