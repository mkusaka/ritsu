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

spec fn group_next()->ActionPred<Epoch> {
    |s:Epoch,t:Epoch|s==t || paid(s,t) || (exists|j:Job| #[trigger] moved(s,t,j))
}
spec fn bound(start:Epoch,n:nat)->StatePred<Epoch> {
    |s:Epoch| {
        &&& coherent(s)
        &&& s.cap==start.cap
        &&& s.due.len()<=n
        &&& cleaned(s.a,s.due)==cleaned(start.a,start.due)
        &&& cleaned(s.b,s.due)==cleaned(start.b,start.due)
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
            } else if s!=t {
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
        &&& s.a==cleaned(start.a,start.due)
        &&& s.b==cleaned(start.b,start.due)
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
