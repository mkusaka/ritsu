// Who sleeps, and who looks after a long turn. Verus reads src/duty.rs as it is compiled.
//
// Proved for any number of workers and every interleaving:
//
// 1. If a worker is awake and another one sleeps without a limit by the rules, then somebody
//    has a limit, or a named worker is on its way to give one to a sleeper. Three versions of
//    the rules broke that claim.
// 2. The event queue: while nobody waits in it, some worker is not parked. It takes the
//    free role when it parks. If all of those have a long turn, then a parked worker has a
//    limit or will get one by 1, and it parks again after the limit. So it takes the role.
//    This does not need the wake that the eager variant sends.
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
// Replaced here: src/marks.rs. That each of its functions is the operation that its name
// says is trusted. So is sequential consistency, which it asks for with SeqCst.
//
// **Assumed, and not proved on the production text:**
//
// - The contracts of `duty::Sleeper`, which runtime.rs implements: `sleep` parks and takes
//   the token when it returns, `wake` sets one. The module `outside` shows that they are
//   steps of the rules.
// - `Step::Park` and the role in driver.rs. Here every worker that parks takes a free role.
//   The code does so only while there are sources or timers, see docs/task-core-prototype.md.
// - A sleep with a limit ends, a worker that is on its way gets the processor, and a token
//   ends the sleep of its owner. So condition variables, the event queue of the kernel, clocks
//   and the fairness of the system are outside.
//
// Not covered: a worker that ends, or a runtime without a watcher, sleeps outside of the
// rules (`Pc::Plain`). It breaks nothing for the others, but nobody looks after it.
#![feature(proc_macro_hygiene)]
#![allow(unused_imports, dead_code, unused_variables)]
use vstd::prelude::*;
use vstd::atomic::*;
use vstd::invariant::*;
use vstd::resource::map::{GhostMapAuth, GhostPointsTo};
use vstd::resource::Loc;
use vstd::std_specs::bits::*;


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
}

#[derive(PartialEq, Eq)]
pub enum Place { Out, Bell, Queue, Looking }

pub open spec fn sleeps(pc: Pc) -> bool { pc is Limited || pc is Watch || pc is Deep || pc is Rest || pc is Plain }

pub enum Step {
    // Take the free role and wait in the queue, or wait for the bell.
    Park,
    Unpark,
    // A busy worker looks into the queue without waiting.
    Look, LookEnds,
    Enter, FoundWork, Count, LimitOver, SleepDeep, DeepEnds, ClearDeep, PlainSleeps, PlainEnds, WokenStays, WokenLeaves,
    StayLimited, GoDirect, DirectSleeps, DirectBack, Establish, WatchEnds, WriteResting, AllAsleep, NotAll, RestEnds,
    ClearResting, Leave, Uncount, ClearBit, SeeResting, SeeNoResting, DoPoke,
    SeeLimited, SeeNoLimited, NoneWatched, SeeDeep(nat), SeeNoDeep, DoWake,
    // Somebody else clears the bit of this worker or sets its token.
    Called, Told,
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

impl State {
    pub open spec fn go(self, w: nat, to: Pc) -> State { State { pc: self.pc.insert(w, to), ..self } }
    pub open spec fn can(self, w: nat, step: Step) -> bool {
        let pc = self.pc[w];
        // In the kernel nothing else happens.
        &&& w < self.n
        &&& self.place[w] == Place::Out || step is Unpark || step is LookEnds || step is Called || step is Told
        &&& match step {
            Step::Park => sleeps(pc),
            Step::Unpark => self.place[w] == Place::Bell || self.place[w] == Place::Queue,
            Step::Look => pc is Awake && self.role is None,
            Step::LookEnds => self.place[w] == Place::Looking,
            Step::Enter => pc is Awake,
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
            Step::DeepEnds => pc is Deep,
            Step::ClearDeep => pc is DeepOver,
            Step::PlainSleeps => pc is Entering,
            Step::PlainEnds => pc is Plain,
            Step::WokenStays => pc is Woken,
            Step::WokenLeaves => pc is Woken,
            Step::WriteResting => pc is Watch,
            Step::AllAsleep => pc is RestSet && forall|v: nat| v < self.n ==> self.asleep.contains(v),
            Step::NotAll => pc is RestSet,
            Step::RestEnds => pc is Rest,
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
            Step::Called => true,
            Step::Told => true,
        }
    }
    pub open spec fn next(self, w: nat, step: Step) -> State {
        match step {
            Step::Park => if self.role is None { State { role: Some(w), place: self.place.insert(w, Place::Queue), ..self } }
                else { State { place: self.place.insert(w, Place::Bell), ..self } },
            Step::Unpark | Step::LookEnds => State { role: if self.role == Some(w) { None } else { self.role }, place: self.place.insert(w, Place::Out), ..self },
            Step::Look => State { role: Some(w), place: self.place.insert(w, Place::Looking), ..self },
            Step::Enter => State { asleep: self.asleep.insert(w), ..self.go(w, Pc::Entering) },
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
            Step::DeepEnds => State { token: self.token.insert(w, false), ..self.go(w, Pc::DeepOver) },
            Step::ClearDeep => State { deep: self.deep.remove(w), ..self.go(w, Pc::Woken) },
            Step::PlainSleeps => self.go(w, Pc::Plain),
            Step::PlainEnds => State { token: self.token.insert(w, false), ..self.go(w, Pc::Exit1) },
            Step::WokenStays => State { limited: self.limited + 1, ..self.go(w, Pc::Limited) },
            Step::WokenLeaves => self.go(w, Pc::Exit1),
            Step::WriteResting => State { resting: Some(w), ..self.go(w, Pc::RestSet) },
            Step::AllAsleep => self.go(w, Pc::Rest),
            Step::NotAll => self.go(w, Pc::RestClear),
            Step::RestEnds => State { token: self.token.insert(w, false), ..self.go(w, Pc::RestClear) },
            Step::ClearResting => State { resting: None, ..self.go(w, Pc::Watch) },
            Step::Leave => self.go(w, Pc::ExitCounted),
            Step::Uncount => State { limited: (self.limited - 1) as nat, ..self.go(w, Pc::Exit1) },
            Step::ClearBit => State { asleep: self.asleep.remove(w), ..self.go(w, Pc::Exit2) },
            Step::SeeResting => State { resting: None, ..self.go(w, Pc::Poke(self.resting->0)) },
            Step::SeeNoResting => self.go(w, Pc::Exit3),
            Step::DoPoke => State { token: self.token.insert(self.pc[w]->Poke_0, true), ..self.go(w, Pc::Exit3) },
            Step::SeeLimited | Step::NoneWatched => self.go(w, Pc::Awake),
            Step::SeeNoLimited => self.go(w, Pc::Exit4),
            Step::SeeDeep(d) => self.go(w, Pc::Wake(d)),
            Step::SeeNoDeep => self.go(w, Pc::Awake),
            Step::DoWake => State { token: self.token.insert(self.pc[w]->Wake_0, true), ..self.go(w, Pc::Awake) },
            Step::Called => State { asleep: self.asleep.remove(w), ..self },
            Step::Told => State { token: self.token.insert(w, true), ..self },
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

    // Free to run a long turn, or past the look at resting.
    pub open spec fn missed_resting(pc: Pc) -> bool {
        pc is Awake || pc is Exit3 || pc is Exit4 || pc is Wake || pc is Poke
    }

    pub open spec fn inv(self) -> bool {
        &&& forall|w: nat| w < self.n ==> #[trigger] self.pc.dom().contains(w)
        &&& forall|w: nat| w < self.n ==> #[trigger] self.token.dom().contains(w)
        &&& forall|w: nat| w < self.n ==> #[trigger] self.place.dom().contains(w)
        &&& forall|w: nat| w < self.n && (#[trigger] self.place[w] == Place::Bell || self.place[w] == Place::Queue) ==> sleeps(self.pc[w])
        &&& forall|w: nat| w < self.n && #[trigger] self.place[w] == Place::Looking ==> self.pc[w] is Awake
        &&& forall|w: nat| w < self.n && (#[trigger] self.place[w] == Place::Queue || self.place[w] == Place::Looking) ==> self.role == Some(w)
        &&& self.role is Some ==> self.role->0 < self.n && (self.place[self.role->0] == Place::Queue || self.place[self.role->0] == Place::Looking)
        &&& self.role is None && self.n > 0 ==> exists|w: nat| w < self.n && #[trigger] self.place[w] == Place::Out
        &&& self.limited == members(self.n, self.pc).len()
        &&& forall|w: nat| w < self.n ==> (#[trigger] self.deep.contains(w) <==> (self.pc[w] is DeepSet || self.pc[w] is Deep || self.pc[w] is DeepOver || self.pc[w] is Direct))
        &&& !self.watched ==> forall|w: nat| !#[trigger] self.deep.contains(w)
        &&& forall|w: nat| #[trigger] self.deep.contains(w) ==> w < self.n
        &&& forall|w: nat| w < self.n && #[trigger] self.pc[w] is Wake ==> self.pc[w]->Wake_0 < self.n
        &&& forall|w: nat| w < self.n && #[trigger] self.pc[w] is Poke ==> self.pc[w]->Poke_0 < self.n
        &&& self.resting is Some ==> self.resting->0 < self.n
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

pub proof fn preserved(s: State, w: nat, step: Step)
    requires s.inv(), s.can(w, step),
    ensures s.next(w, step).inv(),
{
    let t = s.next(w, step);
    let to = t.pc[w];
    assert(s.place.dom().contains(w));
    queue(s, w, step);
    assert(s.pc.dom().contains(w) && s.token.dom().contains(w));
    moved(s.n, s.pc, w, to);
    assert(t.pc =~= s.pc.insert(w, to));
    assert forall|v: nat| v < t.n implies (#[trigger] sole(t.pc[v]) <==> t.watcher == Some(v)) by {
        assert(sole(s.pc[v]) <==> s.watcher == Some(v));
        assert(sole(s.pc[w]) <==> s.watcher == Some(w));
        if v != w { assert(t.pc[v] == s.pc[v]); }
    }
    assert forall|r: nat| r < t.n && (#[trigger] t.pc[r] is Rest || t.pc[r] is RestSet) && !t.token[r] implies t.rest_is_safe(r) by {
        rest(s, w, step, r);
    }
    if exists|d: nat| d < t.n && #[trigger] t.pc[d] is Deep && !t.token[d] { deep(s, w, step); }
}

// The role is free only while somebody is not parked.
proof fn queue(s: State, w: nat, step: Step)
    requires s.inv(), s.can(w, step),
    ensures ({
        let t = s.next(w, step);
        &&& forall|v: nat| v < t.n && (#[trigger] t.place[v] == Place::Bell || t.place[v] == Place::Queue) ==> sleeps(t.pc[v])
        &&& forall|v: nat| v < t.n && #[trigger] t.place[v] == Place::Looking ==> t.pc[v] is Awake
        &&& forall|v: nat| v < t.n && (#[trigger] t.place[v] == Place::Queue || t.place[v] == Place::Looking) ==> t.role == Some(v)
        &&& t.role is Some ==> t.role->0 < t.n && (t.place[t.role->0] == Place::Queue || t.place[t.role->0] == Place::Looking)
        &&& t.role is None && t.n > 0 ==> exists|v: nat| v < t.n && #[trigger] t.place[v] == Place::Out
    }),
{
    let t = s.next(w, step);
    assert(s.place.dom().contains(w) && s.pc.dom().contains(w));
    if t.role is None {
        if step is Unpark || step is LookEnds { assert(t.place[w] == Place::Out); }
        else {
            assert(s.role is None);
            let v = choose|v: nat| v < s.n && #[trigger] s.place[v] == Place::Out;
            assert(t.place[v] == Place::Out);
        }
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
// While nobody waits in the queue, and all who are not parked are awake in their turns:
// some parked worker has a limit, or one will be told to take one. Its next step in either
// case is Unpark, and then Park with a free role.
pub proof fn the_queue_is_served(s: State, z: nat)
    requires
        s.inv(), s.role is None, z < s.n, s.place[z] != Place::Out, !(s.pc[z] is Plain),
        forall|w: nat| w < s.n && #[trigger] s.place[w] == Place::Out ==> s.pc[w] is Awake,
    ensures
        exists|h: nat| h < s.n && #[trigger] s.place[h] == Place::Bell && (s.pc[h] is Limited || s.pc[h] is Watch || s.token[h]),
{
    let a = choose|w: nat| w < s.n && #[trigger] s.place[w] == Place::Out;
    assert(s.place[z] == Place::Bell || s.place[z] == Place::Queue || s.place[z] == Place::Looking);
    if s.place[z] == Place::Looking { assert(s.pc[z] is Awake); looking_has_role(s, z); }
    if s.pc[z] is Limited || s.pc[z] is Watch { in_bell(s, z); return; }
    somebody_helps(s, a, z);
    if s.somebody_pending() {
        let p = choose|p: nat| #[trigger] s.pending(p);
        assert(s.place[p] != Place::Out) by { if s.place[p] == Place::Out { assert(s.pc[p] is Awake); } }
        in_bell(s, p);
    } else {
        let h = choose|h: nat| h < s.n && has_limit(#[trigger] s.pc[h]);
        assert(s.place[h] != Place::Out) by { if s.place[h] == Place::Out { assert(s.pc[h] is Awake); } }
        in_bell(s, h);
    }
}

// The role is free, so a parked worker waits for its bell.
proof fn in_bell(s: State, w: nat)
    requires s.inv(), s.role is None, w < s.n, s.place[w] != Place::Out,
    ensures s.place[w] == Place::Bell, sleeps(s.pc[w]),
{
    looking_has_role(s, w);
}
proof fn looking_has_role(s: State, w: nat)
    requires s.inv(), w < s.n, s.place[w] == Place::Queue || s.place[w] == Place::Looking || s.place[w] == Place::Bell,
    ensures s.place[w] == Place::Bell || s.role == Some(w),
{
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
        place: Map::new(Set::<nat>::range(0, n), |w: nat| Place::Out), role: None,
    }
}
pub proof fn start(n: nat, watched: bool)
    ensures first(n, watched).inv(),
{
    let place = first(n, watched).place;
    if n > 0 { assert(place[0] == Place::Out); }
    assert(members(n, first(n, watched).pc) =~= Set::empty());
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
        forall|v: nat| #[trigger] bit(x & !(1u64 << w), v) <==> v != w && bit(x, v),
        (x & (1u64 << w) != 0) == bit(x, w as nat),
{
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
pub type Spot = (Pc, Place);
pub open spec fn spots(s: State) -> Map<nat, Spot> { Map::new(Set::<nat>::range(0, s.n), |w: nat| (s.pc[w], s.place[w])) }

pub struct Me { pub index: usize, pub place: Tracked<GhostPointsTo<nat, Spot>> }

impl Me {
    pub open spec fn pc(&self) -> Pc { self.place@.value().0 }
    pub open spec fn worker(&self) -> int { self.index as int }
    pub open spec fn moved(&self, before: &Me, to: Pc) -> bool {
        self.index == before.index && self.place@.id() == before.place@.id() && self.place@.key() == before.place@.key() && self.pc() == to
            && self.place@.value().1 == before.place@.value().1
    }
    pub open spec fn may_sleep(&self) -> bool { self.pc() is Deep || self.pc() is Rest || self.pc() is Entering }
    pub open spec fn after_sleep(&self) -> Pc {
        match self.pc() { Pc::Deep => Pc::DeepOver, Pc::Rest => Pc::RestClear, _ => Pc::Exit1 }
    }
}

pub ghost struct Ids { pub asleep: int, pub deep: int, pub limited: int, pub watcher: int, pub resting: int, pub places: Loc, pub n: nat, pub watched: bool }

pub tracked struct Shared {
    pub asleep: PermissionU64,
    pub deep: PermissionU64,
    pub limited: PermissionUsize,
    pub watcher: PermissionUsize,
    pub resting: PermissionUsize,
    pub places: GhostMapAuth<nat, Spot>,
    pub state: Ghost<State>,
}
pub open spec fn number(of: Option<nat>) -> int { match of { Some(w) => w as int + 1, None => 0 } }
impl Shared {
    pub open spec fn matches(self) -> bool {
        let s = self.state@;
        &&& forall|w: nat| #[trigger] bit(self.asleep.value(), w) <==> s.asleep.contains(w)
        &&& forall|w: nat| #[trigger] bit(self.deep.value(), w) <==> s.deep.contains(w)
        &&& forall|w: nat| #[trigger] s.asleep.contains(w) ==> w < s.n
        &&& self.limited.value() == s.limited
        &&& self.watcher.value() == number(s.watcher)
        &&& self.resting.value() == number(s.resting)
        &&& self.places@ == spots(s)
    }
}
pub struct Rules;
impl InvariantPredicate<Ids, Shared> for Rules {
    open spec fn inv(k: Ids, s: Shared) -> bool {
        &&& s.asleep.id() == k.asleep && s.deep.id() == k.deep && s.limited.id() == k.limited
        &&& s.watcher.id() == k.watcher && s.resting.id() == k.resting && s.places.id() == k.places
        &&& s.state@.n == k.n && s.state@.watched == k.watched && 1 <= k.n <= 64
        &&& s.state@.inv() && s.matches()
    }
}

pub struct Marks {
    pub asleep: PAtomicU64,
    pub deep: PAtomicU64,
    pub limited: PAtomicUsize,
    pub watcher: PAtomicUsize,
    pub resting: PAtomicUsize,
    pub shared: Tracked<AtomicInvariant<Ids, Shared, Rules>>,
}

// One step of the owner of this place. The caller has done the operation already.
pub proof fn step(tracked shared: &mut Shared, tracked place: &mut GhostPointsTo<nat, Spot>, step: Step)
    requires
        old(shared).places.id() == old(place).id(), old(shared).places@ == spots(old(shared).state@),
        old(shared).state@.inv(), old(shared).state@.can(old(place).key(), step),
        old(place).key() < old(shared).state@.n,
    ensures
        final(shared).state@ == old(shared).state@.next(old(place).key(), step), final(shared).state@.inv(),
        final(shared).places@ == spots(final(shared).state@), final(shared).places.id() == old(shared).places.id(),
        final(place).id() == old(place).id(), final(place).key() == old(place).key(),
        final(place).value() == (final(shared).state@.pc[old(place).key()], final(shared).state@.place[old(place).key()]),
        final(shared).asleep == old(shared).asleep, final(shared).deep == old(shared).deep, final(shared).limited == old(shared).limited,
        final(shared).watcher == old(shared).watcher, final(shared).resting == old(shared).resting,
{
    let w = place.key();
    let s = shared.state@;
    let t = s.next(w, step);
    preserved(s, w, step);
    assert(s.pc.dom().contains(w));
    assert(s.place.dom().contains(w));
    place.agree(&shared.places);
    place.update(&mut shared.places, (t.pc[w], t.place[w]));
    assert(shared.places@ =~= spots(t));
    shared.state = Ghost(t);
}
proof fn at_most_all(s: State)
    requires s.inv(),
    ensures s.limited <= s.n,
{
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

impl Marks {
    pub open spec fn k(&self) -> Ids { self.shared@.constant() }
    pub open spec fn workers(&self) -> nat { self.k().n }
    pub open spec fn watched(&self) -> bool { self.k().watched }
    pub open spec fn is_sound(&self) -> bool {
        let k = self.k();
        k.asleep == self.asleep.id() && k.deep == self.deep.id() && k.limited == self.limited.id() && k.watcher == self.watcher.id()
            && k.resting == self.resting.id() && 1 <= k.n <= 64
    }
    pub open spec fn has(&self, me: &Me) -> bool {
        me.place@.id() == self.k().places && me.place@.key() == me.index && me.index < self.k().n
            && me.place@.value().1 == Place::Out
    }

    pub fn make(workers: usize, Ghost(watched): Ghost<bool>) -> (out: (Self, Vec<Me>))
        requires 1 <= workers <= 64,
        ensures
            out.0.is_sound(), out.0.workers() == workers, out.0.watched() == watched, out.1.len() == workers,
            forall|w: int| 0 <= w < workers ==> (#[trigger] out.1[w]).index == w && out.0.has(&out.1[w]) && out.1[w].pc() is Awake,
    {
        let (asleep, Tracked(a)) = PAtomicU64::new(0);
        let (deep, Tracked(d)) = PAtomicU64::new(0);
        let (limited, Tracked(l)) = PAtomicUsize::new(0);
        let (watcher, Tracked(h)) = PAtomicUsize::new(0);
        let (resting, Tracked(r)) = PAtomicUsize::new(0);
        let ghost n = workers as nat;
        let ghost state = first(n, watched);
        proof { start(n, watched); no_bits(); }
        let tracked (auth, mut all) = GhostMapAuth::new(spots(state));
        let ghost ids = Ids { asleep: asleep.id(), deep: deep.id(), limited: limited.id(), watcher: watcher.id(), resting: resting.id(), places: auth.id(), n, watched };
        let tracked shared = Shared { asleep: a, deep: d, limited: l, watcher: h, resting: r, places: auth, state: Ghost(state) };
        let tracked inv = AtomicInvariant::new(ids, shared, 0);
        let marks = Marks { asleep, deep, limited, watcher, resting, shared: Tracked(inv) };
        let mut places: Vec<Me> = Vec::new();
        let mut index = 0;
        while index < workers
            invariant
                index <= workers, workers <= 64, n == workers, marks.is_sound(), marks.k() == ids, ids.n == n, places.len() == index, all.id() == ids.places,
                forall|v: nat| index <= v < n ==> #[trigger] all@.dom().contains(v) && all@[v] == (Pc::Awake, Place::Out),
                forall|w: int| 0 <= w < index ==> (#[trigger] places[w]).index == w && marks.has(&places[w]) && places[w].pc() is Awake,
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
        requires self.is_sound(), self.has(old(me)), old(me).pc() is Awake || old(me).pc() is Exit3 && !self.watched(),
        ensures final(me).moved(old(me), Pc::Entering),
    {
        let mask = 1u64 << (me.index as u64);
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.asleep.value();
            self.asleep.fetch_or(Tracked(&mut s.asleep), mask);
            proof {
                me.place.borrow().agree(&s.places);
                let ghost pc = me.pc();
                let ghost w = me.index as nat;
                assert(s.state@.pc.dom().contains(w) && s.state@.place.dom().contains(w));
                bits_set(x, me.index as u64);
                if pc is Exit3 { step(&mut s, me.place.borrow_mut(), Step::NoneWatched); }
                step(&mut s, me.place.borrow_mut(), Step::Enter);

            }
        });
    }
    pub fn clear_asleep(&self, me: &mut Me)
        requires self.is_sound(), self.has(old(me)), old(me).pc() is Exit1,
        ensures final(me).moved(old(me), Pc::Exit2),
    {
        let mask = 1u64 << (me.index as u64);
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.asleep.value();
            self.asleep.fetch_and(Tracked(&mut s.asleep), !mask);
            proof {
                me.place.borrow().agree(&s.places);
                let ghost pc = me.pc();
                let ghost w = me.index as nat;
                assert(s.state@.pc.dom().contains(w) && s.state@.place.dom().contains(w));
                bits_cleared(x, me.index as u64);
                step(&mut s, me.place.borrow_mut(), Step::ClearBit);

            }
        });
    }
    pub fn take_asleep(&self, worker: usize) -> (out: bool)
        requires self.is_sound(), worker < self.workers(),
        ensures true,
    {
        let mask = 1u64 << (worker as u64);
        let out;
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.asleep.value();
            out = self.asleep.fetch_and(Tracked(&mut s.asleep), !mask);
            proof {
                bits_cleared(x, worker as u64);
                preserved(s.state@, worker as nat, Step::Called);
                s.state = Ghost(s.state@.next(worker as nat, Step::Called));

            }
        });
        out & mask != 0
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
                me.place.borrow().agree(&s.places);
                let ghost pc = me.pc();
                let ghost w = me.index as nat;
                assert(s.state@.pc.dom().contains(w) && s.state@.place.dom().contains(w));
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
                me.place.borrow().agree(&s.places);
                let ghost pc = me.pc();
                let ghost w = me.index as nat;
                assert(s.state@.pc.dom().contains(w) && s.state@.place.dom().contains(w));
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
                me.place.borrow().agree(&s.places);
                let ghost pc = me.pc();
                let ghost w = me.index as nat;
                assert(s.state@.pc.dom().contains(w) && s.state@.place.dom().contains(w));
                bits_cleared(x, me.index as u64);
                if pc is DeepSet { step(&mut s, me.place.borrow_mut(), Step::StayLimited); }
                if pc is Direct { step(&mut s, me.place.borrow_mut(), Step::DirectBack); }
                if pc is DeepOver { step(&mut s, me.place.borrow_mut(), Step::ClearDeep); }

            }
        });
    }
    pub fn deep(&self, me: &mut Me) -> (out: u64)
        requires self.is_sound(), self.has(old(me)), old(me).pc() is Exit4,
        ensures final(me).moved(old(me), if out == 0 { Pc::Awake } else { Pc::Wake(u64_trailing_zeros(out) as nat) }),
    {
        let out;
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.deep.value();
            out = self.deep.load(Tracked(&s.deep));
            proof {
                me.place.borrow().agree(&s.places);
                let ghost pc = me.pc();
                let ghost w = me.index as nat;
                assert(s.state@.pc.dom().contains(w) && s.state@.place.dom().contains(w));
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
                me.place.borrow().agree(&s.places);
                let ghost pc = me.pc();
                let ghost w = me.index as nat;
                assert(s.state@.pc.dom().contains(w) && s.state@.place.dom().contains(w));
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
                me.place.borrow().agree(&s.places);
                let ghost pc = me.pc();
                let ghost w = me.index as nat;
                assert(s.state@.pc.dom().contains(w) && s.state@.place.dom().contains(w));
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
                me.place.borrow().agree(&s.places);
                let ghost pc = me.pc();
                let ghost w = me.index as nat;
                assert(s.state@.pc.dom().contains(w) && s.state@.place.dom().contains(w));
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
                me.place.borrow().agree(&s.places);
                let ghost pc = me.pc();
                let ghost w = me.index as nat;
                assert(s.state@.pc.dom().contains(w) && s.state@.place.dom().contains(w));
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
                me.place.borrow().agree(&s.places);
                let ghost pc = me.pc();
                let ghost w = me.index as nat;
                assert(s.state@.pc.dom().contains(w) && s.state@.place.dom().contains(w));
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
                me.place.borrow().agree(&s.places);
                let ghost pc = me.pc();
                let ghost w = me.index as nat;
                assert(s.state@.pc.dom().contains(w) && s.state@.place.dom().contains(w));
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
                me.place.borrow().agree(&s.places);
                let ghost pc = me.pc();
                let ghost w = me.index as nat;
                assert(s.state@.pc.dom().contains(w) && s.state@.place.dom().contains(w));
                step(&mut s, me.place.borrow_mut(), Step::WatchEnds);

            }
        });
    }
    pub fn set_resting(&self, me: &mut Me)
        requires self.is_sound(), self.has(old(me)), old(me).pc() is Watch,
        ensures final(me).moved(old(me), Pc::RestSet),
    {
        let number = me.index + 1;
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.resting.value();
            self.resting.store(Tracked(&mut s.resting), number);
            proof {
                me.place.borrow().agree(&s.places);
                let ghost pc = me.pc();
                let ghost w = me.index as nat;
                assert(s.state@.pc.dom().contains(w) && s.state@.place.dom().contains(w));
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
                me.place.borrow().agree(&s.places);
                let ghost pc = me.pc();
                let ghost w = me.index as nat;
                assert(s.state@.pc.dom().contains(w) && s.state@.place.dom().contains(w));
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
                me.place.borrow().agree(&s.places);
                let ghost pc = me.pc();
                let ghost w = me.index as nat;
                assert(s.state@.pc.dom().contains(w) && s.state@.place.dom().contains(w));
                if x == 0 { step(&mut s, me.place.borrow_mut(), Step::SeeNoResting); }

            }
        });
        out != 0
    }
    pub fn take_resting(&self, me: &mut Me) -> (out: Option<usize>)
        requires self.is_sound(), self.has(old(me)), old(me).pc() is Exit2,
        ensures final(me).moved(old(me), match out { Some(r) => Pc::Poke(r as nat), None => Pc::Exit3 }),
    {
        let out;
        open_atomic_invariant!(self.shared.borrow() => s => {
            let ghost x = s.resting.value();
            out = self.resting.swap(Tracked(&mut s.resting), 0);
            proof {
                me.place.borrow().agree(&s.places);
                let ghost pc = me.pc();
                let ghost w = me.index as nat;
                assert(s.state@.pc.dom().contains(w) && s.state@.place.dom().contains(w));
                if x == 0 { step(&mut s, me.place.borrow_mut(), Step::SeeNoResting); } else { step(&mut s, me.place.borrow_mut(), Step::SeeResting); }

            }
        });
        if out == 0 { None } else { Some(out - 1) }
    }

    // Not in the rules: who was called for spare work only decides about speed.
    #[verifier::external_body]
    pub fn is_searched(&self) -> bool { unimplemented!() }
    #[verifier::external_body]
    pub fn set_searching(&self, worker: usize) { unimplemented!() }
    #[verifier::external_body]
    pub fn found(&self, me: &Me) { unimplemented!() }
}

proof fn counts_me(s: State, w: nat)
    requires s.inv(), w < s.n, counted(s.pc[w]),
    ensures s.limited > 0,
{
    let all = members(s.n, s.pc);
    assert(all.contains(w));
    assert(all.remove(w).len() + 1 == all.len());
}
}
}

#[verus_verify]
impl marks::Marks {
    #[verus_spec(out =>
        with Ghost(watched): Ghost<bool>
        requires 1 <= workers <= 64,
        ensures
            out.0.is_sound(), out.0.workers() == workers, out.0.watched() == watched, out.1.len() == workers,
            forall|w: int| 0 <= w < workers ==> (#[trigger] out.1[w]).index == w && out.0.has(&out.1[w]) && out.1[w].pc() is Awake)]
    pub fn new(workers: usize) -> (Self, Vec<marks::Me>) { verus_exec_expr!(Self::make(workers, Ghost(watched))) }
}

// What production does outside of duty.rs, as steps. Each function has the contract of the
// method with its name in Sleeper. **That runtime.rs and driver.rs do this is assumed.**
mod outside {
use super::*;
use super::marks::*;
verus! {
// These steps look at nothing but the worker itself.
pub open spec fn leads(from: Spot, which: Step, to: Spot) -> bool {
    let pc = from.0;
    match which {
        Step::Park => sleeps(pc) && from.1 == Place::Out && to.0 == pc && (to.1 == Place::Bell || to.1 == Place::Queue),
        Step::Unpark => (from.1 == Place::Bell || from.1 == Place::Queue) && to == (pc, Place::Out),
        _ => from.1 == Place::Out && to.1 == Place::Out && match which {
            Step::PlainSleeps => pc is Entering && to.0 is Plain,
            Step::PlainEnds => pc is Plain && to.0 is Exit1,
            Step::DeepEnds => pc is Deep && to.0 is DeepOver,
            Step::RestEnds => pc is Rest && to.0 is RestClear,
            Step::FoundWork => pc is Entering && to.0 is Exit1,
            Step::WokenLeaves => pc is Woken && to.0 is Exit1,
            Step::DoPoke => pc is Poke && to.0 is Exit3,
            Step::DoWake => pc is Wake && to.0 is Awake,
            _ => false,
        },
    }
}
// Other workers and threads take their steps between two of these.
fn take(marks: &Marks, me: &mut Me, Ghost(which): Ghost<Step>)
    requires
        marks.is_sound(), old(me).place@.id() == marks.k().places, old(me).place@.key() == old(me).index, old(me).index < marks.workers(),
        exists|to: Spot| leads(old(me).place@.value(), which, to),
    ensures
        final(me).index == old(me).index, final(me).place@.id() == old(me).place@.id(), final(me).place@.key() == old(me).place@.key(),
        leads(old(me).place@.value(), which, final(me).place@.value()),
{
    open_atomic_invariant!(marks.shared.borrow() => s => {
        proof {
            me.place.borrow().agree(&s.places);
            assert(s.state@.pc.dom().contains(me.index as nat) && s.state@.place.dom().contains(me.index as nat));
            step(&mut s, me.place.borrow_mut(), which);
        }
    });
}
pub fn sleep(marks: &Marks, me: &mut Me)
    requires marks.is_sound(), marks.has(old(me)), old(me).may_sleep(),
    ensures final(me).moved(old(me), old(me).after_sleep()),
{
    let ghost pc = me.pc();
    if_plain(marks, me);
    assert(leads(me.place@.value(), Step::Park, (me.pc(), Place::Bell)));
    take(marks, me, Ghost(Step::Park));
    assert(leads(me.place@.value(), Step::Unpark, (me.pc(), Place::Out)));
    take(marks, me, Ghost(Step::Unpark));
    assert(leads(me.place@.value(), match pc { Pc::Deep => Step::DeepEnds, Pc::Rest => Step::RestEnds, _ => Step::PlainEnds }, (match pc { Pc::Deep => Pc::DeepOver, Pc::Rest => Pc::RestClear, _ => Pc::Exit1 }, Place::Out)));
    take(marks, me, Ghost(match pc { Pc::Deep => Step::DeepEnds, Pc::Rest => Step::RestEnds, _ => Step::PlainEnds }));
}
fn if_plain(marks: &Marks, me: &mut Me)
    requires marks.is_sound(), marks.has(old(me)), old(me).may_sleep(),
    ensures final(me).moved(old(me), if old(me).pc() is Entering { Pc::Plain } else { old(me).pc() }),
{
    open_atomic_invariant!(marks.shared.borrow() => s => {
        proof {
            me.place.borrow().agree(&s.places);
            assert(s.state@.pc.dom().contains(me.index as nat) && s.state@.place.dom().contains(me.index as nat));
            if me.pc() is Entering { step(&mut s, me.place.borrow_mut(), Step::PlainSleeps); }
        }
    });
}
pub fn sleep_and_look(marks: &Marks, me: &mut Me)
    requires marks.is_sound(), marks.has(old(me)), old(me).pc() is Limited || old(me).pc() is Watch,
    ensures final(me).moved(old(me), old(me).pc()),
{
    assert(leads(me.place@.value(), Step::Park, (me.pc(), Place::Bell)));
    take(marks, me, Ghost(Step::Park));
    assert(leads(me.place@.value(), Step::Unpark, (me.pc(), Place::Out)));
    take(marks, me, Ghost(Step::Unpark));
}
pub fn look(marks: &Marks, me: &mut Me, out: bool)
    requires marks.is_sound(), marks.has(old(me)), old(me).pc() is Entering,
    ensures final(me).moved(old(me), if out { Pc::Exit1 } else { Pc::Entering }),
{
    if out { assert(leads(me.place@.value(), Step::FoundWork, (Pc::Exit1, Place::Out))); take(marks, me, Ghost(Step::FoundWork)); }
}
pub fn is_over(marks: &Marks, me: &mut Me, out: bool)
    requires marks.is_sound(), marks.has(old(me)), old(me).pc() is Woken,
    ensures final(me).moved(old(me), if out { Pc::Exit1 } else { Pc::Woken }),
{
    if out { assert(leads(me.place@.value(), Step::WokenLeaves, (Pc::Exit1, Place::Out))); take(marks, me, Ghost(Step::WokenLeaves)); }
}
pub fn end_rest(marks: &Marks, me: &mut Me, resting: usize)
    requires marks.is_sound(), marks.has(old(me)), old(me).pc() == Pc::Poke(resting as nat),
    ensures final(me).moved(old(me), Pc::Exit3),
{
    assert(leads(me.place@.value(), Step::DoPoke, (Pc::Exit3, Place::Out))); take(marks, me, Ghost(Step::DoPoke));
}
pub fn relieve(marks: &Marks, me: &mut Me, sleeper: usize)
    requires marks.is_sound(), marks.has(old(me)), old(me).pc() == Pc::Wake(sleeper as nat),
    ensures final(me).moved(old(me), Pc::Awake),
{
    assert(leads(me.place@.value(), Step::DoWake, (Pc::Awake, Place::Out))); take(marks, me, Ghost(Step::DoWake));
}
// Somebody else took the bit of a worker, or wakes one for a task or for the end.
pub fn unpark(marks: &Marks, worker: usize)
    requires marks.is_sound(), worker < marks.workers(),
{
    open_atomic_invariant!(marks.shared.borrow() => s => {
        proof {
            preserved(s.state@, worker as nat, Step::Told);
            s.state = Ghost(s.state@.next(worker as nat, Step::Told));
        }
    });
}
}
}

#[path = "../src/duty.rs"]
mod duty;

fn main() {}
