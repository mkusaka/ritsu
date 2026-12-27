// Executable handshake for a single poller and a single completion.
// A wake obligation persists until delivered or the receiver stops waiting.
use vstd::prelude::*;

verus! {
enum Phase { Idle, Checking, Waiting, Done }
struct Handshake {
    phase: Phase,
    registered: bool,
    resolved: bool,
    notified: bool,
    owed: bool,
    in_flight: bool,
}

spec fn valid(s: Handshake) -> bool {
    &&& (s.owed || s.in_flight) ==> s.resolved
    &&& !(s.owed && s.in_flight)
    &&& s.phase == Phase::Waiting ==> s.registered || s.in_flight || s.notified
    &&& (s.phase == Phase::Checking || s.phase == Phase::Waiting)
          && !s.registered ==> s.resolved && (s.in_flight || s.notified)
    &&& s.resolved && s.phase == Phase::Waiting ==> s.owed || s.in_flight || s.notified
}

spec fn transition(s: Handshake, t: Handshake) -> bool {
    // A new poll consumes previous notifications and replaces the waker.
    ||| ((s.phase == Phase::Idle || s.phase == Phase::Waiting)
         && t == (Handshake { phase: Phase::Checking, registered: true, notified: false, ..s }))
    ||| (s.phase == Phase::Checking && !s.resolved
         && t == (Handshake { phase: Phase::Waiting, ..s }))
    ||| (s.phase == Phase::Checking && s.resolved
         && t == (Handshake { phase: Phase::Done, registered: false, ..s }))
    // Publish or abandon, then separately take and wake the waiter.
    ||| (!s.resolved && t == (Handshake { resolved: true, owed: true, ..s }))
    ||| (s.owed && t == (Handshake {
         owed: false, registered: false, in_flight: s.registered, ..s }))
    ||| (s.in_flight && t == (Handshake { in_flight: false, notified: true, ..s }))
    ||| (t == (Handshake { phase: Phase::Done, registered: false, ..s }))
}

proof fn initial()
    ensures valid(Handshake { phase: Phase::Idle, registered: false,
        resolved: false, notified: false, in_flight: false, owed: false }),
{}

proof fn preservation(s: Handshake, t: Handshake)
    requires valid(s), transition(s,t),
    ensures valid(t),
        t.phase == Phase::Waiting && t.resolved && !t.owed && !t.in_flight ==> t.notified,
{}
}
include!("../src/waiter.rs");

macro_rules! checked_waiter {
    (pub fn register<W>($c:ident:&mut Option<W>, $w:ident:W)->Option<W> $register:block
     pub fn claim<W>($q:ident:&mut Option<W>)->Option<W> $claim:block) => {
        verus! {
            fn register<W>($c:&mut Option<W>, $w:W)->(old_observer:Option<W>)
                ensures old_observer==*old($c), *final($c)==Some($w),
            $register
            fn claim<W>($q:&mut Option<W>)->(out:Option<W>)
                ensures out==*old($q), final($q).is_none(),
            $claim
        }
    }
}
waiter_transitions!(checked_waiter);

verus! {
// The physical observer slot and the abstract registration flag relate
// at mutex cuts. Replacement returns the previous observer to the caller.
fn start_poll<W>(cell:&mut Option<W>, w:W, Ghost(s):Ghost<Handshake>)
    -> (out:Option<W>)
    requires valid(s), s.registered==old(cell).is_some(),
        s.phase==Phase::Idle || s.phase==Phase::Waiting,
    ensures out==*old(cell), *final(cell)==Some(w),
        ({
            let t=Handshake{phase:Phase::Checking,registered:final(cell).is_some(),notified:false,..s};
            transition(s,t) && valid(t)
        }),
{
    let prior=register(cell,w);
    proof { preservation(s,Handshake{phase:Phase::Checking,registered:true,notified:false,..s}); }
    prior
}

// Both successful poll cleanup and cancellation retire the current
// observer. A callback may already have been taken by the publisher.
fn unregister<W>(cell:&mut Option<W>,Ghost(s):Ghost<Handshake>)
    -> (out:Option<W>)
    requires valid(s),s.registered==old(cell).is_some(),
    ensures out==*old(cell),final(cell).is_none(),
        ({
            let t=Handshake{phase:Phase::Done,registered:final(cell).is_some(),..s};
            transition(s,t) && valid(t)
        }),
{
    let out=claim(cell);
    proof { preservation(s,Handshake{phase:Phase::Done,registered:false,..s}); }
    out
}

fn claim_observer<W>(cell:&mut Option<W>,Ghost(s):Ghost<Handshake>)->(out:Option<W>)
    requires valid(s),s.owed,s.registered==old(cell).is_some(),
    ensures out==*old(cell),final(cell).is_none(),
        ({
            let t=Handshake{owed:false,registered:false,in_flight:out.is_some(),..s};
            transition(s,t) && valid(t)
        }),
{
    let out=claim(cell);
    proof {preservation(s,Handshake{owed:false,registered:false,in_flight:s.registered,..s});}
    out
}

// Resolution is already visible. A spurious repoll can install the
// replacement either before or after the publisher takes the callback.
// The first and second resources are arbitrary and need not be Copy.
fn replacement_race<W>(first:W,second:W,claim_first:bool)
    ->(out:(Option<W>,W,Option<W>))
    ensures if claim_first {
        out==(None::<W>,first,Some(second))
    } else {out==(Some(first),second,None::<W>)},
{
    let ghost start=Handshake{phase:Phase::Waiting,registered:true,resolved:true,
        notified:false,owed:true,in_flight:false};
    let mut slot=Some(first);
    if claim_first {
        let callback=claim_observer(&mut slot,Ghost(start));
        let ghost claimed=Handshake{registered:false,owed:false,in_flight:true,..start};
        let prior=start_poll(&mut slot,second,Ghost(claimed));
        let ghost poll=Handshake{phase:Phase::Checking,registered:true,..claimed};
        let local=unregister(&mut slot,Ghost(poll));
        assert(slot.is_none());
        (prior,callback.unwrap(),local)
    } else {
        let prior=start_poll(&mut slot,second,Ghost(start));
        let ghost poll=Handshake{phase:Phase::Checking,..start};
        let callback=claim_observer(&mut slot,Ghost(poll));
        let ghost claimed=Handshake{registered:false,owed:false,in_flight:true,..poll};
        let local=unregister(&mut slot,Ghost(claimed));
        assert(slot.is_none());
        (prior,callback.unwrap(),local)
    }
}
}
fn main() {}
