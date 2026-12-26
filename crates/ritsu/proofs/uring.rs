//! The CAS decision is shared with the Linux file driver. A successful CAS
//! linearizes one change. A failed CAS retries from the observed phase.
use vstd::prelude::*;
include!("../src/uring_transition.rs");

macro_rules! checked {
    ($action:item fn transition($b:ident: u8, $a:ident: Action) -> Option<u8> $body:block) => {
        verus! {
            $action
            spec fn decide($b:u8, $a:Action) -> Option<u8> $body
            fn transition($b:u8, $a:Action) -> (out:Option<u8>)
                ensures out == decide($b,$a),
                    out == Some(1u8) <==> ($b == 0 && $a == Action::Start),
                    out == Some(2u8) <==> ($b == 0 && $a == Action::Cancel),
                    out == Some(3u8) <==> (($b == 1 || $b == 2) && $a == Action::Finish),
                    out == Some(4u8) <==> ($b <= 2 && $a == Action::Lose),
                    out.is_some() ==> out.unwrap() > $b && out.unwrap() <= 4,
            $body
        }
    }
}
gate_transition!(checked);

verus! {
struct History {
    phase: u8,
    starts: nat,
    cancellations: nat,
    finishes: nat,
    losses: nat,
}

spec fn valid(h: History) -> bool {
    &&& h.phase <= 4
    &&& h.starts + h.cancellations <= 1
    &&& (h.phase == 0 ==> h.starts + h.cancellations == 0)
    &&& (h.phase == 3 ==> h.starts + h.cancellations == 1)
    &&& h.losses == (if h.phase == 4 { 1nat } else { 0nat })
    &&& (h.phase == 1 ==> h.starts == 1)
    &&& (h.phase == 2 ==> h.cancellations == 1)
    &&& h.finishes == (if h.phase == 3 { 1nat } else { 0nat })
}

spec fn advance(h: History, a: Action) -> History {
    match decide(h.phase, a) {
        None => h,
        Some(p) => History {
            phase: p,
            starts: h.starts + if a == Action::Start {1nat} else {0nat},
            cancellations: h.cancellations + if a == Action::Cancel {1nat} else {0nat},
            losses: h.losses + if a == Action::Lose {1nat} else {0nat},
            finishes: h.finishes + if a == Action::Finish {1nat} else {0nat},
        }
    }
}

proof fn initial()
    ensures valid(History{phase:0, starts:0, cancellations:0, finishes:0, losses:0}),
{}

proof fn preserve(h: History, a: Action)
    requires valid(h),
    ensures valid(advance(h,a)),
        h.starts == 1 ==> advance(h,a).cancellations == 0,
        h.cancellations == 1 ==> advance(h,a).starts == 0,
        h.finishes + h.losses == 1 ==> advance(h,a) == h,
        advance(h,a).finishes + advance(h,a).losses <= 1,
        advance(h,a).finishes > h.finishes ==> h.starts + h.cancellations == 1,
{}

proof fn owner_lost(h: History)
    requires valid(h), h.phase <= 2,
    ensures
        advance(h, Action::Lose).losses == 1,
        advance(h, Action::Lose).finishes == 0,
        advance(h, Action::Lose).starts == h.starts,
        advance(h, Action::Lose).cancellations == h.cancellations,
        forall |a: Action| advance(advance(h, Action::Lose), a) == advance(h, Action::Lose),
{}
}
fn main() {}

include!("../src/ring_steps.rs");
macro_rules! checked_claim {
    (fn claim_completion<T>($s:ident: &mut Option<T>, $e:ident: u64, $r:ident: u64) -> Option<T> $body:block) => {
        verus! {
            fn claim_completion<T>($s: &mut Option<T>, $e: u64, $r: u64) -> (out: Option<T>)
                ensures
                    $e == $r ==> out == *old($s) && final($s).is_none(),
                    $e != $r ==> out.is_none() && *final($s) == *old($s),
            $body
        }
    }
}
ring_steps!(checked_claim);
verus! {
// The kernel returns exactly one final CQE per unlinked, single-shot SQE.
// A cancellation racing a started request cannot release its bytes.
fn owned_cqe<T>(value: T, tag: u64, wrong: u64) -> (out: Option<T>)
    requires tag != wrong,
    ensures out == Some(value),
{
    let mut flight = Some(value);
    let phase = transition(0, Action::Start).unwrap();
    let cancelled = transition(phase, Action::Cancel);
    assert(cancelled.is_none());
    let rejected = claim_completion(&mut flight, tag, wrong);
    assert(rejected.is_none());
    let result = claim_completion(&mut flight, tag, tag);
    let duplicate = claim_completion(&mut flight, tag, tag);
    assert(duplicate.is_none() && flight.is_none());
    let done = transition(phase, Action::Finish);
    assert(done == Some(3u8));
    result
}
}

macro_rules! checked_recovery {
    (fn consumed_prefix($n:ident: usize, $p:ident: usize) -> usize $cut:block
     fn withdraw<T>($s:ident: &mut Option<T>, $i:ident: usize, $k:ident: usize) -> Option<T> $take:block) => {
        verus! {
            fn consumed_prefix($n:usize, $p:usize) -> (out:usize)
                ensures out <= $n,
                    $p <= $n ==> out + $p == $n,
                    $p > $n ==> out == $n,
            $cut
            fn withdraw<T>($s:&mut Option<T>, $i:usize, $k:usize) -> (out:Option<T>)
                ensures
                    $i >= $k ==> out == *old($s) && final($s).is_none(),
                    $i < $k ==> out.is_none() && *final($s) == *old($s),
            $take
        }
    }
}
recovery_steps!(checked_recovery);
verus! {
// One arbitrary slot at a frozen SQ head. A cancellation or a lost
// receiver cannot make a consumed slot part of the unsubmitted suffix.
fn recover_once<T>(v:T, n:usize, pending:usize, i:usize, token:u64, lose:bool) -> (out:T)
    requires i < n,
    ensures out == v,
{
    let k = consumed_prefix(n,pending);
    let mut slot = Some(v);
    let started = transition(0,Action::Start).unwrap();
    let refused = transition(started,Action::Cancel);
    assert(refused.is_none());
    let early = withdraw(&mut slot,i,k);
    if i >= k {
        assert(pending <= n && i + pending >= n);
        assert(slot.is_none());
        early.unwrap()
    } else {
        assert(early.is_none());
        if lose {
            let lost = transition(started,Action::Lose).unwrap();
            assert(lost == 4);
        }
        let value = claim_completion(&mut slot,token,token).unwrap();
        let repeat = claim_completion(&mut slot,token,token);
        assert(repeat.is_none());
        value
    }
}
}

macro_rules! checked_fence {
    (fn can_fence($n:ident: usize, $k:ident: usize, $p:ident: usize) -> bool $arm:block
     fn witnessed($a:ident: bool, $t:ident: u64, $r:ident: i32) -> bool $ack:block
     fn after_drain<T>($s:ident: &mut Option<T>, $c:ident: bool) -> Option<T> $take:block) => {
        verus! {
            fn can_fence($n:usize, $k:usize, $p:usize) -> (ok:bool)
                ensures ok <==> $k == $n && $p == 0,
            $arm
            fn witnessed($a:bool, $t:u64, $r:i32) -> (ok:bool)
                ensures ok <==> $a && $t == u64::MAX && $r == 0,
            $ack
            fn after_drain<T>($s:&mut Option<T>, $c:bool) -> (out:Option<T>)
                ensures
                    $c ==> out == *old($s) && final($s).is_none(),
                    !$c ==> out.is_none() && *final($s) == *old($s),
            $take
        }
    }
}
fence_steps!(checked_fence);
verus! {
// Arbitrary history of normal CQEs, wrong tokens and failed markers.
// Kernel assumption: an acknowledged IO_DRAIN orders the consumed prefix.
fn drain_history<T>(v:T, n:usize, pending:usize, id:u64, submitted:bool,
                    events:Vec<(u64,i32)>) -> (out:Option<T>)
    requires id < u64::MAX, id % 256 < n <= 256,
    ensures
        out.is_some() ==> out == Some(v),
        out.is_some() ==> exists|j:int| 0 <= j < events@.len() &&
            (events@[j].0 == id ||
             (pending == 0 && submitted && events@[j] == (u64::MAX,0i32))),
{
    let k = consumed_prefix(n,pending);
    let armed = can_fence(n,k,pending) && submitted;
    let mut slot = Some(v);
    let mut i = 0usize;
    while i < events.len()
        invariant
            slot == Some(v), i <= events@.len(), id < u64::MAX, id % 256 < n <= 256,
            armed ==> pending == 0 && submitted,
        decreases events.len() - i,
    {
        let (token,rc) = events[i];
        let ack = witnessed(armed,token,rc);
        let value = if ack {
            after_drain(&mut slot,ack)
        } else {
            claim_completion(&mut slot,id,token)
        };
        if value.is_some() {
            assert(events@[i as int].0 == id || events@[i as int] == (u64::MAX,0i32));
            assert(slot.is_none());
            let duplicate = after_drain(&mut slot,true);
            assert(duplicate.is_none());
            return value;
        }
        i += 1;
    }
    None
}
}

macro_rules! generation {
    (fn data_tag($e:ident:u64,$i:ident:usize)->Option<u64> $tag:block
     fn data_index($t:ident:u64)->usize $index:block) => {
        verus! {
            fn data_tag($e:u64,$i:usize)->(out:Option<u64>)
                ensures out.is_some() <==> $e < u64::MAX / 256 && $i < 256,
                    out.is_some() ==> out.unwrap() == $e * 256 + $i && out.unwrap() < u64::MAX,
            $tag
            fn data_index($t:u64)->(out:usize)
                ensures out == $t % 256, out<256,
            $index
        }
    }
}
generation_steps!(generation);

verus! {
fn stale_completion<T>(owner:T,earlier:u64,current:u64,i:usize,j:usize)
    ->(out:Option<T>)
    requires earlier < current, current < u64::MAX / 256, i<256, j<256,
    ensures out == Some(owner),
{
    let stale=data_tag(earlier,i).unwrap();
    let live=data_tag(current,j).unwrap();
    assert(stale < live);
    assert(live % 256 == j) by(nonlinear_arith)
        requires live == current * 256 + j, j < 256;
    let slot=data_index(live);
    assert(slot==j);
    let mut data=Some(owner);
    let old=claim_completion(&mut data,live,stale);
    assert(old.is_none());
    let marker=claim_completion(&mut data,live,u64::MAX);
    assert(marker.is_none());
    claim_completion(&mut data,live,live)
}
}
