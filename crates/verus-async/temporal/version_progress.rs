// One non-cancelled changed() after budget admission. The two locks can
// interleave at every boundary. A delayed older detach may wake a cursor
// even if the newer revision has already been consumed.
mod revisions {
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;
use super::{Head, Tail, members, fifo, fresh, subscribe_event, refresh_event, detach_event, cancel_event};
use vstd::std_specs::btree::btree_map_wf;
include!("../../ritsu/proofs/versioned.rs");

verus! {
enum Phase { Check, Initialize, Subscribe, Recheck(bool), Poll(bool), Waiting, Notified, Done }
struct Cursor { phase:Phase, dirty:bool }
spec fn dirty(revision:u64,closed:bool,seen:u64)->bool {
    closed || seen<revision
}

spec fn turn(s:Cursor)->Cursor {
    match s.phase {
        Phase::Check => if s.dirty {Cursor{phase:Phase::Done,..s}} else {Cursor{phase:Phase::Initialize,..s}},
        Phase::Initialize => Cursor{phase:Phase::Subscribe,..s},
        Phase::Subscribe => Cursor{phase:Phase::Recheck(true),..s},
        Phase::Recheck(present) => if s.dirty {Cursor{phase:Phase::Done,..s}} else {Cursor{phase:Phase::Poll(present),..s}},
        Phase::Poll(present) => Cursor{phase:if present {Phase::Waiting} else {Phase::Check},..s},
        Phase::Notified => Cursor{phase:Phase::Check,..s},
        _ => s,
    }
}

spec fn detach(s:Cursor)->Cursor {
    match s.phase {
        Phase::Recheck(_) => Cursor{phase:Phase::Recheck(false),..s},
        Phase::Poll(_) => Cursor{phase:Phase::Poll(false),..s},
        Phase::Waiting => Cursor{phase:Phase::Notified,..s},
        _ => s,
    }
}

spec fn next()->ActionPred<Cursor>{
    |s:Cursor,t:Cursor| t==s || t==Cursor{dirty:true,..s} || t==turn(s) || t==detach(s)
}

// Once sticky publication is visible the effective fair action is the
// publisher's detach for a sleeping task, or a consumer step otherwise.
spec fn service()->ActionPred<Cursor>{
    |s:Cursor,t:Cursor| s.dirty && t==if s.phase==Phase::Waiting {detach(s)} else {turn(s)}
}
spec fn distance(s:Cursor)->nat {
    match s.phase {
        Phase::Done=>0,
        Phase::Check | Phase::Recheck(_)=>1,
        Phase::Subscribe | Phase::Notified | Phase::Poll(false)=>2,
        Phase::Initialize | Phase::Waiting=>3,
        Phase::Poll(true)=>4,
    }
}
spec fn bound(n:nat)->StatePred<Cursor>{
    |s:Cursor|s.dirty && distance(s)<=n
}
proof fn progress(model:TempPred<Cursor>)
    requires model.entails(always(lift_action(next()))),
        model.entails(weak_fairness(service())),
    ensures model.entails(lift_state(bound(4)).leads_to(lift_state(bound(0)))),
        forall|s:Cursor| #[trigger] bound(4)(s)==s.dirty,
        forall|s:Cursor| #[trigger] bound(0)(s)==(s.dirty && s.phase==Phase::Done),
{
    let p=|n:nat|lift_state(bound(n));
    assert forall|n:nat| #![trigger p(n)] n>0 implies model.entails(p(n).leads_to(p((n-1) as nat))) by {
        assert forall|s:Cursor| #[trigger] bound(n)(s) implies enabled(service())(s) by {
            let t=if s.phase==Phase::Waiting {detach(s)} else {turn(s)};
            assert(service()(s,t));
        }
        wf1(model,next(),service(),bound(n),bound((n-1) as nat));
    }
    leads_to_rank_step_one(model,p);
    assert(model.entails(p(4).leads_to(p(0))));
}

// A publisher may observe an empty OnceLock even while the consumer
// initializes it. Missing a broadcast cannot strand this changed() if
// publication linearized before the recheck. After a clean recheck, the
// state mutex publishes registry initialization to later publishers.
// Mutex and OnceLock synchronization remain library contracts.
spec fn before_recheck(s:Cursor)->bool {
    match s.phase {
        Phase::Check | Phase::Initialize | Phase::Subscribe | Phase::Recheck(_) => true,
        _ => false,
    }
}
spec fn no_queue_needed(s:Cursor)->bool {
    s.dirty && (before_recheck(s) || s.phase==Phase::Done)
}
proof fn skip_cold_publication(s:Cursor)
    requires before_recheck(s),
    ensures next()(s,Cursor{dirty:true,..s}),
        no_queue_needed(Cursor{dirty:true,..s}),
{
}
proof fn cold_invariant(s:Cursor,t:Cursor)
    requires no_queue_needed(s),next()(s,t),
    ensures no_queue_needed(t),
        t.phase!=Phase::Waiting,
        service()(s,t) && s.phase!=Phase::Done ==> distance(t)<distance(s),
{
}
proof fn cold_progress(model:TempPred<Cursor>)
    requires model.entails(always(lift_action(next()))),
        model.entails(weak_fairness(service())),
    ensures model.entails(lift_state(|s:Cursor|no_queue_needed(s)).leads_to(lift_state(bound(0)))),
{
    let p=|n:nat|lift_state(|s:Cursor|no_queue_needed(s) && distance(s)<=n);
    assert forall|n:nat| #![trigger p(n)] n>0 implies model.entails(p(n).leads_to(p((n-1) as nat))) by {
        let a=|s:Cursor|no_queue_needed(s) && distance(s)<=n;
        let b=|s:Cursor|no_queue_needed(s) && distance(s)<n;
        assert forall|s:Cursor| #[trigger] a(s) implies enabled(service())(s) by {
            assert(service()(s,turn(s)));
        }
        assert forall|s:Cursor,t:Cursor| a(s) && #[trigger] next()(s,t) implies
            (a(t) || b(t)) && (service()(s,t) ==> b(t)) by {
            cold_invariant(s,t);
        }
        wf1(model,next(),service(),a,b);
        assert(p((n-1) as nat)==lift_state(b)) by {
            assert(b =~= (|s:Cursor|no_queue_needed(s) && distance(s)<=(n-1) as nat));
        }
    }
    leads_to_rank_step_one(model,p);
    assert(model.entails(p(3).leads_to(p(0))));
    assert((|s:Cursor|no_queue_needed(s)) =~= (|s:Cursor|no_queue_needed(s) && distance(s)<=3));
    assert(bound(0) =~= (|s:Cursor|no_queue_needed(s) && distance(s)<=0));
}

// Publication and observation linearize independently from wake delivery.
fn publish(rev:u64,closed:bool,seen:u64,closing:bool,Ghost(phase):Ghost<Phase>)->(out:(u64,bool,bool))
    requires seen<=rev,
    ensures dirty(out.0,out.1,seen),
        next()(Cursor{phase,dirty:dirty(rev,closed,seen)},Cursor{phase,dirty:dirty(out.0,out.1,seen)}),
        !dirty(rev,closed,seen) && rev<u64::MAX ==> out.2,
{
    if closing {(rev,true,!closed)} else {advance(rev,closed)}
}

fn check(rev:u64,closed:bool,seen:&mut u64,Ghost(phase):Ghost<Phase>)->(out:Option<Option<u64>>)
    requires *old(seen)<=rev,phase==Phase::Check || phase is Recheck,
    ensures out.is_some()==dirty(rev,closed,*old(seen)),
        out.is_none() ==> *final(seen)==*old(seen),
        turn(Cursor{phase,dirty:dirty(rev,closed,*old(seen))}).phase==
            if out.is_some(){Phase::Done} else if phase==Phase::Check {Phase::Initialize} else {Phase::Poll(phase->Recheck_0)},
{
    observe(rev,closed,seen)
}

fn enroll<W>(h:&mut Head<Option<W>>,t:&mut Tail<Option<W>>,n:&mut u128,Ghost(d):Ghost<bool>)->(id:u128)
    requires btree_map_wf(old(t)),fifo(*old(h),old(t)@),fresh(members(*old(h),old(t)@),*old(n)),*old(n)<u128::MAX,
    ensures fifo(*final(h),final(t)@),btree_map_wf(final(t)),
        turn(Cursor{phase:Phase::Subscribe,dirty:d}).phase==Phase::Recheck(members(*final(h),final(t)@).contains_key(id)),
{
    subscribe_event(h,t,n,None)
}

fn poll<W>(h:&mut Head<Option<W>>,t:&mut Tail<Option<W>>,id:&mut u128,w:W,Ghost(d):Ghost<bool>)
    ->(out:Result<Option<W>,Option<W>>)
    requires btree_map_wf(old(t)),fifo(*old(h),old(t)@),*old(id)<u128::MAX,
    ensures fifo(*final(h),final(t)@),btree_map_wf(final(t)),
        turn(Cursor{phase:Phase::Poll(members(*old(h),old(t)@).contains_key(*old(id))),dirty:d}).phase
            ==if out.is_ok(){Phase::Waiting}else{Phase::Check},
        out.is_ok() ==> members(*final(h),final(t)@)[*old(id)]==Some(w),
        out.is_err() ==> *final(id)==u128::MAX,
{
    refresh_event(h,t,id,Some(w))
}

fn broadcast<W>(h:&mut Head<W>,t:&mut Tail<W>,id:u128,Ghost(s):Ghost<Cursor>)->(out:(Head<W>,Tail<W>))
    requires btree_map_wf(old(t)),fifo(*old(h),old(t)@),members(*old(h),old(t)@).contains_key(id),
    ensures fifo(*final(h),final(t)@),btree_map_wf(final(t)),
        members(out.0,out.1@)[id]==members(*old(h),old(t)@)[id],
        !members(*final(h),final(t)@).contains_key(id),
        s.phase==Phase::Waiting ==> detach(s).phase==Phase::Notified,
        s.phase==Phase::Poll(true) ==> detach(s).phase==Phase::Poll(false),
        s.phase==Phase::Recheck(true) ==> detach(s).phase==Phase::Recheck(false),
{
    detach_event(h,t)
}

fn cancel<W>(h:&mut Head<W>,t:&mut Tail<W>,id:u128,seen:u64)->(out:(Option<W>,u64))
    requires btree_map_wf(old(t)),fifo(*old(h),old(t)@),
    ensures out.1==seen,members(*final(h),final(t)@)==members(*old(h),old(t)@).remove(id),
        out.0.is_some()==members(*old(h),old(t)@).contains_key(id),
{
    (cancel_event(h,t,id),seen)
}
}
include!("mailbox_progress.rs");
}
