use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;
include!("../../ritsu/proofs/listener.rs");

verus! {
struct Interest {
    keys:Set<u128>,
    target:u128,
}
spec fn visible<W>(q:Map<u128,W>,target:u128)->Interest {
    Interest{keys:q.dom(),target}
}
spec fn rank(s:Interest)->nat {
    if s.target==u128::MAX {0}
    else if s.keys.contains(s.target) {s.keys.filter(|k:u128|k<s.target).len()+2}
    else {1}
}
// Notification selects the oldest pending key or detaches the batch.
spec fn notify()->ActionPred<Interest>{
    |s:Interest,t:Interest|t.target==s.target && (t.keys==Set::<u128>::empty() ||
        exists|id:u128| #[trigger] s.keys.contains(id) && t.keys==s.keys.remove(id)
            && forall|j:u128| #[trigger] s.keys.contains(j) ==> id<=j)
}
// Fairness places no further publication obligation after detachment.
spec fn serve()->ActionPred<Interest>{
    |s:Interest,t:Interest|if s.keys.contains(s.target) {notify()(s,t)} else {s==t}
}
spec fn repolled()->ActionPred<Interest>{
    |s:Interest,t:Interest|t.keys==s.keys
        && t.target==if s.target==u128::MAX || !s.keys.contains(s.target) {u128::MAX} else {s.target}
}
spec fn next()->ActionPred<Interest>{
    |s:Interest,t:Interest| {
        ||| notify()(s,t)
        ||| repolled()(s,t)
        ||| s.target==t.target && s.keys.contains(s.target)==t.keys.contains(t.target)
            && t.keys.filter(|k:u128|k<t.target).subset_of(s.keys.filter(|k:u128|k<s.target))
    }
}
spec fn within(bound:nat)->StatePred<Interest>{
    |s:Interest|rank(s)<=bound
}
proof fn monotone(s:Interest,t:Interest)
    requires next()(s,t),
    ensures rank(t)<=rank(s),
        rank(s)>1 && notify()(s,t) ==> rank(t)<rank(s),
        rank(s)<=1 && repolled()(s,t) ==> rank(t)==0,
{
    let a=s.keys.filter(|k:u128|k<s.target);
    let b=t.keys.filter(|k:u128|k<t.target);
    if rank(t)>1 {
        assert(b.subset_of(a));
        vstd::set_lib::lemma_len_subset(b,a);
        if notify()(s,t) {
            assert(!t.keys.is_empty());
            let id=choose|id:u128| #[trigger] s.keys.contains(id) && t.keys==s.keys.remove(id)
                && forall|j:u128| #[trigger] s.keys.contains(j) ==> id<=j;
            assert(a.contains(id));
            assert(b =~= a.remove(id));
        }
    }
}

// Zero is the ready sentinel, one a detached ticket. A subscribed
// listener still needs service for itself and for each predecessor.
spec fn remaining<W>(q:Map<u128,W>,ticket:u128)->nat {
    rank(visible(q,ticket))
}

fn subscribe<W>(q:&mut BTreeMap<u128,Option<W>>,next:&mut u128,Ghost(target):Ghost<u128>)->(id:u128)
    requires btree_map_wf(old(q)),fresh(old(q)@,*old(next)),*old(next)<u128::MAX,target<*old(next),
    ensures btree_map_wf(final(q)),fresh(final(q)@,*final(next)),
        id==*old(next),remaining(final(q)@,id)==old(q)@.dom().len()+2,
        remaining(final(q)@,target)==remaining(old(q)@,target),
        crate::next()(visible(old(q)@,target),visible(final(q)@,target)),
{
    let id=book(q,next,None);
    assert(q@.dom().filter(|k:u128|k<id) =~= old(q)@.dom());
    assert(q@.dom().filter(|k:u128|k<target) =~= old(q)@.dom().filter(|k:u128|k<target));
    id
}

fn wake_one<W>(q:&mut BTreeMap<u128,W>,target:u128)->(out:Option<(u128,W)>)
    requires btree_map_wf(old(q)),target<u128::MAX,
    ensures btree_map_wf(final(q)),
        crate::next()(visible(old(q)@,target),visible(final(q)@,target)),
        notify()(visible(old(q)@,target),visible(final(q)@,target)),
        remaining(final(q)@,target)==1 && old(q)@.contains_key(target)
            ==> out==Some((target,old(q)@[target])),
{
    let out=extract(q);
    if let Some((id,_))=out {
        proof {
            assert(q@.dom() =~= old(q)@.dom().remove(id));
            assert(old(q)@.dom().contains(id));
            assert forall|j:u128| #[trigger] old(q)@.dom().contains(j) implies id<=j by { assert(old(q)@.contains_key(j)); }
        }
    } else {
        assert(q@.dom() =~= Set::<u128>::empty());
    }
    out
}

fn broadcast<W>(q:&mut BTreeMap<u128,W>,target:u128)->(batch:BTreeMap<u128,W>)
    requires btree_map_wf(old(q)),target<u128::MAX,
    ensures btree_map_wf(final(q)),batch@==old(q)@,remaining(final(q)@,target)==1,
        notify()(visible(old(q)@,target),visible(final(q)@,target)),
{
    let batch=detach(q);
    assert(q@.dom() =~= Set::<u128>::empty());
    batch
}

fn other_cancel<W>(q:&mut BTreeMap<u128,W>,next:u128,other:u128,target:u128)->(out:Option<W>)
    requires btree_map_wf(old(q)),fresh(old(q)@,next),target<next,other!=target,
    ensures btree_map_wf(final(q)),fresh(final(q)@,next),
        crate::next()(visible(old(q)@,target),visible(final(q)@,target)),
        old(q)@.contains_key(target) ==> final(q)@.contains_key(target),
{
    let removed=cancel(q,other,next);
    let ghost earlier=old(q)@.dom().filter(|k:u128|k<target);
    assert(q@.dom().filter(|k:u128|k<target) =~= earlier.remove(other));
    removed
}

fn repoll<W>(q:&mut BTreeMap<u128,Option<W>>,ticket:&mut u128,wake:W)->(out:Result<Option<W>,Option<W>>)
    requires btree_map_wf(old(q)),*old(ticket)<u128::MAX,
    ensures btree_map_wf(final(q)),
        repolled()(visible(old(q)@,*old(ticket)),visible(final(q)@,*final(ticket))),
        out.is_err()==(remaining(final(q)@,*final(ticket))==0),
        if remaining(old(q)@,*old(ticket))==1 {
            remaining(final(q)@,*final(ticket))<remaining(old(q)@,*old(ticket))
                && out==Err::<Option<W>,_>(Some(wake))
        } else {
            remaining(final(q)@,*final(ticket))==remaining(old(q)@,*old(ticket))
                && out==Ok::<_,Option<W>>(old(q)@[*old(ticket)])
        },
{
    poll_listener(q,ticket,Some(wake))
}

proof fn listener_progress(model:TempPred<Interest>,bound:nat)
    requires model.entails(always(lift_action(next()))),
        model.entails(weak_fairness(serve())),model.entails(weak_fairness(repolled())),
    ensures model.entails(lift_state(within(bound)).leads_to(lift_state(within(0)))),
        forall|s:Interest| #[trigger] within(0)(s)==(s.target==u128::MAX),
{
    let p=|n:nat|lift_state(within(n));
    assert forall|n:nat| #![trigger p(n)] n>0 implies model.entails(p(n).leads_to(p((n-1) as nat))) by {
        let a=within(n);
        let b=within((n-1) as nat);
        if n==1 {
            assert forall|s:Interest| #[trigger] a(s) implies enabled(repolled())(s) by {
                assert(repolled()(s,Interest{target:u128::MAX,..s}));
            }
            assert forall|s:Interest,t:Interest|a(s) && #[trigger] next()(s,t)
                implies a(t) && (repolled()(s,t) ==> b(t)) by {monotone(s,t);}
            wf1(model,next(),repolled(),a,b);
        } else {
            assert forall|s:Interest| #[trigger] a(s) implies enabled(serve())(s) by {
                let t=if s.keys.contains(s.target) {Interest{keys:Set::<u128>::empty(),..s}} else {s};
                assert(serve()(s,t));
            }
            assert forall|s:Interest,t:Interest|a(s) && #[trigger] next()(s,t)
                implies a(t) && (serve()(s,t) ==> b(t)) by {monotone(s,t);}
            wf1(model,next(),serve(),a,b);
        }
    }
    leads_to_rank_step_one(model,p);
    assert(model.entails(p(bound).leads_to(p(0))));
}
}
