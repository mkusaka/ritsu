// Who looks after a long turn. The rules of Shared::watch and Shared::sleep in
// src/runtime.rs as a transition system with any number of workers. Each step is one
// atomic operation of one worker.
//
// Proved for every interleaving:
//
// 1. If a worker is awake and another one sleeps without a limit, then somebody has a
//    limit, or a named worker is on its way to give one to a sleeper. Three versions of
//    the rules broke that claim.
// 2. The event queue: while nobody waits in it, some worker is not parked. It takes the
//    free role when it parks. If all of those have a long turn, then a parked worker has a
//    limit or will get one by 1, and it parks again after the limit. So it takes the role.
//    This does not need the wake that the eager variant sends.
//
//
// Assumed: sequential consistency, which the code asks for with SeqCst. A sleep with a
// limit ends, a worker that is on its way gets the processor, and a token ends the sleep
// of its owner. The steps are a transcript. No text is shared with the code.
use vstd::prelude::*;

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
}

pub struct State {
    pub n: nat,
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

pub open spec fn sleeps(pc: Pc) -> bool { pc is Limited || pc is Watch || pc is Deep || pc is Rest }

pub enum Step {
    // Take the free role and wait in the queue, or wait for the bell.
    Park,
    Unpark,
    // A busy worker looks into the queue without waiting.
    Look, LookEnds,
    Enter, FoundWork, Count, LimitOver, SleepDeep, DeepEnds, WokenStays, WokenLeaves,
    StayLimited, GoDirect, DirectSleeps, DirectBack, Establish, WatchEnds, WriteResting, AllAsleep, NotAll, RestEnds,
    ClearResting, Leave, Uncount, ClearBit, SeeResting, SeeNoResting, DoPoke,
    SeeLimited, SeeNoLimited, SeeDeep(nat), SeeNoDeep, DoWake,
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
            Step::LimitOver => pc is Limited,
            Step::SleepDeep => pc is DeepSet && self.limited > 1,
            // Its attempt failed, whatever the count is now.
            Step::StayLimited => pc is DeepSet,
            Step::GoDirect => pc is Entering || pc is Woken,
            Step::DirectSleeps => pc is Direct && self.watcher is Some,
            Step::DirectBack => pc is Direct,
            Step::Establish => pc is Limited && self.watcher is None,
            Step::WatchEnds => pc is Watch,
            // By a token or an event of its own.
            Step::DeepEnds => pc is Deep,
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
            Step::DeepEnds => State { deep: self.deep.remove(w), token: self.token.insert(w, false), ..self.go(w, Pc::Woken) },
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
            Step::SeeLimited => self.go(w, Pc::Awake),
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
            Pc::Direct | Pc::Woken | Pc::Exit1 | Pc::Exit2 | Pc::Poke(_) | Pc::Exit3 | Pc::Exit4 => true,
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
        &&& forall|w: nat| w < self.n ==> (#[trigger] self.deep.contains(w) <==> (self.pc[w] is DeepSet || self.pc[w] is Deep || self.pc[w] is Direct))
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
        } else if s.pc[e] is Direct { assert(t.pc[e] == s.pc[e]); assert(t.pending(e)); }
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
        s.inv(), s.role is None, z < s.n, s.place[z] != Place::Out,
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
pub proof fn start(n: nat)
    ensures ({
        let s = State { n, pc: Map::new(Set::<nat>::range(0, n), |w: nat| Pc::Awake), token: Map::new(Set::<nat>::range(0, n), |w: nat| false),
            limited: 0, watcher: None, deep: Set::empty(), resting: None, asleep: Set::empty(),
            place: Map::new(Set::<nat>::range(0, n), |w: nat| Place::Out), role: None };
        s.inv()
    }),
{
    let place = Map::new(Set::<nat>::range(0, n), |w: nat| Place::Out);
    if n > 0 { assert(place[0] == Place::Out); }
    let pc = Map::new(Set::<nat>::range(0, n), |w: nat| Pc::Awake);
    assert(members(n, pc) =~= Set::empty());
}

fn main() {}
}
