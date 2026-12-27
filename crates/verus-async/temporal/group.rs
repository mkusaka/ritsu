// Project a TaskGroup cleanup epoch onto the reservations still held at
// withdrawal. Service is a real release on either owner. Other work may
// stutter on this projection. Selected jobs can be claimed locally or stolen.
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;
include!("../proofs/group.rs");

verus! {
struct Epoch {
    a: Inbox,
    b: Inbox,
    due: Set<Job>,
    cap: nat,
}

spec fn coherent(s:Epoch)->bool {
    &&& valid(s.a,s.cap) && valid(s.b,s.cap)
    &&& s.a.held.disjoint(s.b.held)
    &&& s.due.subset_of(s.a.held.union(s.b.held))
}

spec fn discharge(s:Epoch,j:Job)->Epoch {
    let left=s.a.held.contains(j);
    Epoch {
        a:if left {remove(s.a,j)} else {s.a},
        b:if left {s.b} else {remove(s.b,j)},
        due:if cfg!(keep_group_due_control) {s.due} else {s.due.remove(j)},
        ..s
    }
}

proof fn pay_group(s:Epoch,j:Job)
    requires coherent(s),s.due.contains(j),
    ensures ({
        let t=discharge(s,j);
        &&& coherent(t)
        &&& t.due.len()+1==s.due.len()
        &&& cleaned(t.a,t.due)==cleaned(s.a,s.due)
        &&& cleaned(t.b,t.due)==cleaned(s.b,s.due)
    }),
{
    let t=discharge(s,j);
    assert(t.due.len()+1==s.due.len());
    first(s.a,s.due,j);
    first(s.b,s.due,j);
    if s.a.held.contains(j) {
        release(s.a,j,s.cap);
        assert(!s.b.held.contains(j) && !s.b.queued.contains(j));
    } else {
        assert(s.b.held.contains(j) && !s.a.queued.contains(j));
        release(s.b,j,s.cap);
    }
    assert(t.due.subset_of(t.a.held.union(t.b.held)));
    assert(t.a.held.disjoint(t.b.held));
}

spec fn paid(s:Epoch,t:Epoch)->bool {
    exists|j:Job| #[trigger] s.due.contains(j) && t==discharge(s,j)
}
spec fn group_service()->ActionPred<Epoch> {
    |s:Epoch,t:Epoch|paid(s,t) || (s.due.len()==0 && t==s)
}
// A queued child can move to either local set even after withdrawal.
// Its debt is not forgiven until the new owner actually releases it.
spec fn dispatched(a:Inbox,b:Inbox,x:Inbox,y:Inbox,j:Job,cap:nat)->bool {
    ||| (!a.closed && a.queued.contains(j) && x==claim(a,j) && y==b)
    ||| (eligible(a,b,j,cap) && x==remove(a,j) && y==receive(b,j))
}

proof fn preserve_dispatch(a:Inbox,b:Inbox,x:Inbox,y:Inbox,j:Job,cap:nat,due:Set<Job>)
    requires valid(a,cap),valid(b,cap),a.held.disjoint(b.held),
        due.contains(j),dispatched(a,b,x,y,j,cap),
    ensures valid(x,cap),valid(y,cap),x.held.disjoint(y.held),
        x.held.union(y.held)==a.held.union(b.held),
        cleaned(x,due)==cleaned(a,due),cleaned(y,due)==cleaned(b,due),
{
    if x==claim(a,j) && y==b && !a.closed && a.queued.contains(j) {
        local_claim(a,j,cap);
    } else {
        transfer(a,b,j,cap);
    }
    assert(x.held.difference(due) =~= a.held.difference(due));
    assert(x.queued.difference(due) =~= a.queued.difference(due));
    assert(y.held.difference(due) =~= b.held.difference(due));
    assert(y.queued.difference(due) =~= b.queued.difference(due));
}

spec fn moved(s:Epoch,t:Epoch,j:Job)->bool {
    &&& s.cap==t.cap && s.due==t.due && s.due.contains(j)
    &&& dispatched(s.a,s.b,t.a,t.b,j,s.cap) || dispatched(s.b,s.a,t.b,t.a,j,s.cap)
}

proof fn after_dispatch(s:Epoch,t:Epoch,j:Job)
    requires coherent(s),moved(s,t,j),
    ensures coherent(t),s.cap==t.cap,s.due==t.due,
        cleaned(t.a,t.due)==cleaned(s.a,s.due),
        cleaned(t.b,t.due)==cleaned(s.b,s.due),
{
    if dispatched(s.a,s.b,t.a,t.b,j,s.cap) {
        preserve_dispatch(s.a,s.b,t.a,t.b,j,s.cap,s.due);
    } else {
        assert(s.b.held.disjoint(s.a.held));
        preserve_dispatch(s.b,s.a,t.b,t.a,j,s.cap,s.due);
        assert(t.a.held.disjoint(t.b.held));
        assert(t.a.held.union(t.b.held) =~= s.a.held.union(s.b.held));
    }
}

// Closing stops claims and transfers on the affected lane. Reservations
// stay charged while their worker disposes of the remaining children.
spec fn same_or_closed(old_lane:Inbox,lane:Inbox)->bool {
    &&& old_lane.closed ==> lane.closed
    &&& lane.worker==old_lane.worker && lane.live==old_lane.live
    &&& lane.held==old_lane.held && lane.queued==old_lane.queued
}

spec fn stopping(s:Epoch,t:Epoch)->bool {
    &&& t.cap==s.cap && t.due==s.due
    &&& same_or_closed(s.a,t.a) && same_or_closed(s.b,t.b)
}

proof fn preserve_stop(s:Epoch,t:Epoch)
    requires coherent(s),stopping(s,t),
    ensures coherent(t),same_or_closed(cleaned(s.a,s.due),cleaned(t.a,t.due)),
        same_or_closed(cleaned(s.b,s.due),cleaned(t.b,t.due)),
{}

spec fn group_next()->ActionPred<Epoch> {
    |s:Epoch,t:Epoch|stopping(s,t) || paid(s,t) || (exists|j:Job| #[trigger] moved(s,t,j))
}
spec fn bound(start:Epoch,n:nat)->StatePred<Epoch> {
    |s:Epoch| {
        &&& coherent(s)
        &&& s.cap==start.cap
        &&& s.due.len()<=n
        &&& same_or_closed(cleaned(start.a,start.due),cleaned(s.a,s.due))
        &&& same_or_closed(cleaned(start.b,start.due),cleaned(s.b,s.due))
    }
}

proof fn drain_group(model:TempPred<Epoch>,start:Epoch)
    requires coherent(start),model.entails(always(lift_action(group_next()))),
        model.entails(weak_fairness(group_service())),
    ensures model.entails(lift_state(|s:Epoch|s==start).leads_to(lift_state(bound(start,0)))),
{
    let p=|n:nat|lift_state(bound(start,n));
    assert forall|n:nat| #![trigger p(n)] n>0 implies model.entails(p(n).leads_to(p((n-1) as nat))) by {
        let a=bound(start,n);
        let b=bound(start,(n-1) as nat);
        assert forall|s:Epoch|#[trigger] a(s) implies enabled(group_service())(s) by {
            if s.due.len()>0 {
                let j=s.due.choose();
                assert(s.due.contains(j));
                assert(paid(s,discharge(s,j)));
                assert(group_service()(s,discharge(s,j)));
            } else {assert(group_service()(s,s));}
        }
        assert forall|s:Epoch,t:Epoch|a(s) && #[trigger] group_next()(s,t)
            implies a(t) && (group_service()(s,t) ==> b(t)) by {
            if paid(s,t) {
                let j=choose|j:Job| #[trigger] s.due.contains(j) && t==discharge(s,j);
                pay_group(s,j);
            } else if stopping(s,t) {
                preserve_stop(s,t);
            } else {
                let j=choose|j:Job| #[trigger] moved(s,t,j);
                after_dispatch(s,t,j);
            }
        }
        wf1(model,group_next(),group_service(),a,b);
    }
    leads_to_rank_step_one(model,p);
    let init=|s:Epoch|s==start;
    entails_implies_leads_to(model,lift_state(init),p(start.due.len()));
    leads_to_trans(model,lift_state(init),p(start.due.len()),p(0));
}

spec fn returned(start:Epoch)->StatePred<Epoch> {
    |s:Epoch| {
        &&& s.due==Set::<Job>::empty()
        &&& same_or_closed(cleaned(start.a,start.due),s.a)
        &&& same_or_closed(cleaned(start.b,start.due),s.b)
        &&& s.a.live+s.b.live+start.due.len()==start.a.live+start.b.live
    }
}

proof fn withdrawn_group<H>(model:TempPred<Epoch>,log:Seq<(H,Ghost<Job>)>,start:Epoch)
    requires valid(start.a,start.cap),valid(start.b,start.cap),start.a.held.disjoint(start.b.held),
        start.due==reservations(log,start.a.held.union(start.b.held)),
        model.entails(always(lift_action(group_next()))),model.entails(weak_fairness(group_service())),
    ensures model.entails(lift_state(|s:Epoch|s==start).leads_to(lift_state(returned(start)))),
{
    only_held(log,start.a.held.union(start.b.held));
    discharge_epoch(model,start);
}

proof fn discharge_epoch(model:TempPred<Epoch>,start:Epoch)
    requires coherent(start),
        model.entails(always(lift_action(group_next()))),model.entails(weak_fairness(group_service())),
    ensures model.entails(lift_state(|s:Epoch|s==start).leads_to(lift_state(returned(start)))),
{
    cleanup(start.a,start.b,start.due,start.cap);
    drain_group(model,start);
    assert forall|s:Epoch|#[trigger] bound(start,0)(s) implies returned(start)(s) by {
        assert(s.due =~= Set::<Job>::empty());
        assert(s.a.held.difference(s.due) =~= s.a.held);
        assert(s.b.held.difference(s.due) =~= s.b.held);
        assert(s.a.queued.difference(s.due) =~= s.a.queued);
        assert(s.b.queued.difference(s.due) =~= s.b.queued);
    }
    let init=lift_state(|s:Epoch|s==start);
    let done=lift_state(bound(start,0));
    let target=lift_state(returned(start));
    entails_implies_leads_to(model,done,target);
    leads_to_trans(model,init,done,target);
}
}

use group_drop::{Member,Retired,complete,accounts,retire_members};
verus! {
// Both obligations refer to the same supplied deque. The temporal argument
// consequently cannot change the membership snapshot after withdrawal.
#[verifier::spinoff_prover]
fn withdraw_and_drain<B,R,O>(handles:&mut VecDeque<Member<B,R,O>>,
        Ghost(model):Ghost<TempPred<Epoch>>,Ghost(start):Ghost<Epoch>)
        ->(out:Vec<Retired<B,R,O>>)
    requires valid(start.a,start.cap),valid(start.b,start.cap),start.a.held.disjoint(start.b.held),
        start.due==reservations(old(handles)@,start.a.held.union(start.b.held)),
        forall|i:int|0<=i<old(handles)@.len() ==> #[trigger] complete(old(handles)@[i]),
        model.entails(always(lift_action(group_next()))),model.entails(weak_fairness(group_service())),
    ensures final(handles)@.len()==0,out.len()==old(handles)@.len(),
        forall|i:int|0<=i<out.len() ==> #[trigger] accounts(old(handles)@[i],out@[i]),
        start.due==reservations(out@,start.a.held.union(start.b.held)),
        model.entails(lift_state(|s:Epoch|s==start).leads_to(lift_state(returned(start)))),
{
    let log=retire_members(handles,Ghost(start.a),Ghost(start.b),Ghost(start.cap));
    proof {withdrawn_group(model,log@,start);}
    log
}
}

include!("../../ritsu/src/runtime/cleanup_steps.rs");
include!("../../ritsu/proofs/support/collected.rs");

verus! {
// Filter both parts at the cut. On the default worker, publication follows
// release and a completed prefix contributes no further charge.
spec fn charges<R,H>(items:Seq<(R,Ghost<Job>)>,tail:Seq<(H,Ghost<Job>)>,held:Set<Job>)->Set<Job> {
    reservations(items,held).union(reservations(tail,held))
}

spec fn released_prefix<R>(items:Seq<(R,Ghost<Job>)>,held:Set<Job>)->bool {
    forall|i:int| #![trigger items[i]] 0<=i<items.len() ==> !held.contains(items[i].1@)
}

proof fn no_prefix_charge<R>(items:Seq<(R,Ghost<Job>)>,held:Set<Job>)
    requires released_prefix(items,held),
    ensures reservations(items,held)==Set::<Job>::empty(),
    decreases items.len(),
{
    if items.len()>0 {
        let rest=items.drop_first();
        assert(!held.contains(items[0].1@));
        assert forall|i:int| #![trigger rest[i]] 0<=i<rest.len() implies !held.contains(rest[i].1@) by {
            assert(rest[i]==items[i+1]);
            assert(!held.contains(items[i+1].1@));
        }
        no_prefix_charge(rest,held);
    }
}

#[verifier::spinoff_prover]
fn abandon_join_all<B,R,O,D:Fn((R,Ghost<Job>))>(items:Vec<(R,Ghost<Job>)>,
        handles:&mut VecDeque<Member<B,R,O>>,dispose:D,
        Ghost(model):Ghost<TempPred<Epoch>>,Ghost(start):Ghost<Epoch>)
        ->(out:(Ghost<Seq<(R,Ghost<Job>)>>,Vec<Retired<B,R,O>>))
    requires valid(start.a,start.cap),valid(start.b,start.cap),start.a.held.disjoint(start.b.held),
        start.due==charges(items@,old(handles)@,start.a.held.union(start.b.held)),
        forall|i:int|0<=i<old(handles)@.len() ==> #[trigger] complete(old(handles)@[i]),
        forall|v:(R,Ghost<Job>)| #[trigger] dispose.requires((v,)),
        model.entails(always(lift_action(group_next()))),model.entails(weak_fairness(group_service())),
    ensures final(handles)@.len()==0,out.1.len()==old(handles)@.len(),
        out.0@==items@,
        forall|i:int| #![trigger out.0@[i]] 0<=i<out.0@.len() ==> dispose.ensures((out.0@[i],),()),
        forall|i:int|0<=i<out.1.len() ==> #[trigger] accounts(old(handles)@[i],out.1@[i]),
        start.due==charges(out.0@,out.1@,start.a.held.union(start.b.held)),
        released_prefix(items@,start.a.held.union(start.b.held)) ==>
            start.due==reservations(out.1@,start.a.held.union(start.b.held)),
        model.entails(lift_state(|s:Epoch|s==start).leads_to(lift_state(returned(start)))),
{
    let prefix=leave_group(items,cfg!(hand_off_abandoned_control),dispose);
    assert(prefix.1@==items@);
    let tail=retire_members(handles,Ghost(start.a),Ghost(start.b),Ghost(start.cap));
    proof {
        let held=start.a.held.union(start.b.held);
        assert(start.due==charges(prefix.1@,tail@,held));
        only_held(prefix.1@,held);
        only_held(tail@,held);
        if released_prefix(items@,held) {
            no_prefix_charge(items@,held);
            assert(start.due =~= reservations(tail@,held));
        }
        assert(start.due.subset_of(held));
        discharge_epoch(model,start);
    }
    (prefix.1,tail)
}
}

use group_drop::{ready,observed_job,collect_prefix};
verus! {
proof fn split_charges<B,R,O>(source:Seq<Member<B,R,O>>,items:Seq<(R,Ghost<Job>)>,
        tail:Seq<Member<B,R,O>>,held:Set<Job>)
    requires items.len()+tail.len()==source.len(),
        forall|i:int|0<=i<items.len() ==> #[trigger] observed_job(source[i],items[i]),
        forall|i:int|0<=i<tail.len() ==> #[trigger] tail[i]==source[items.len()+i],
    ensures charges(items,tail,held)==reservations(source,held),
    decreases items.len(),
{
    if items.len()==0 {
        assert(source =~= tail);
        assert(charges(items,tail,held) =~= reservations(tail,held));
    } else {
        let rest=source.drop_first();
        let done=items.drop_first();
        assert(observed_job(source[0],items[0]));
        assert forall|i:int|0<=i<done.len() implies #[trigger] observed_job(rest[i],done[i]) by {
            assert(observed_job(source[i+1],items[i+1]));
        }
        assert forall|i:int|0<=i<tail.len() implies #[trigger] tail[i]==rest[done.len()+i] by {
            assert(tail[i]==source[items.len()+i]);
        }
        split_charges(rest,done,tail,held);
        assert(charges(items,tail,held) =~= reservations(source,held));
    }
}

// A completed prefix and an abandoned suffix are derived from one deque.
// Each input index is disposed of in the first phase or withdrawn in the second.
#[verifier::spinoff_prover]
fn cancel_after_prefix<B,R,O,D:Fn((R,Ghost<Job>))>(
        handles:&mut VecDeque<Member<B,R,O>>,count:usize,dispose:D,
        Ghost(model):Ghost<TempPred<Epoch>>,Ghost(start):Ghost<Epoch>)
        ->(out:(Ghost<Seq<(R,Ghost<Job>)>>,Vec<Retired<B,R,O>>))
    requires valid(start.a,start.cap),valid(start.b,start.cap),start.a.held.disjoint(start.b.held),
        start.due==reservations(old(handles)@,start.a.held.union(start.b.held)),
        count < old(handles)@.len(),
        forall|i:int|0<=i<count ==> #[trigger] ready(old(handles)@[i]),
        forall|i:int|count<=i<old(handles)@.len() ==> #[trigger] complete(old(handles)@[i]),
        forall|v:(R,Ghost<Job>)| #[trigger] dispose.requires((v,)),
        model.entails(always(lift_action(group_next()))),model.entails(weak_fairness(group_service())),
    ensures final(handles)@.len()==0,out.0@.len()==count,count+out.1.len()==old(handles)@.len(),
        forall|i:int|0<=i<count ==> #[trigger] observed_job(old(handles)@[i],out.0@[i])
            && dispose.ensures((out.0@[i],),()),
        forall|i:int|0<=i<out.1.len() ==> #[trigger] accounts(old(handles)@[count+i],out.1@[i]),
        start.due==charges(out.0@,out.1@,start.a.held.union(start.b.held)),
        model.entails(lift_state(|s:Epoch|s==start).leads_to(lift_state(returned(start)))),
{
    let ghost source=handles@;
    let items=collect_prefix(handles,count);
    let ghost tail=handles@;
    proof {
        split_charges(source,items@,tail,start.a.held.union(start.b.held));
        assert forall|i:int|0<=i<tail.len() implies #[trigger] complete(tail[i]) by {
            assert(tail[i]==source[count+i]);
            assert(complete(source[count+i]));
        }
    }
    let out=abandon_join_all(items,handles,dispose,Ghost(model),Ghost(start));
    proof {
        assert forall|i:int|0<=i<count implies #[trigger] observed_job(source[i],out.0@[i])
            && dispose.ensures((out.0@[i],),()) by {
            assert(observed_job(source[i],items@[i]));
        }
        assert forall|i:int|0<=i<out.1.len() implies #[trigger] accounts(source[count+i],out.1@[i]) by {
            assert(tail[i]==source[count+i]);
            assert(accounts(tail[i],out.1@[i]));
        }
    }
    out
}
}
