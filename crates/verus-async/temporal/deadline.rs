// The first driver sample at or past the target fixes a finite due
// prefix. Subsequent update/cancel steps cannot enlarge it.
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;
include!("../../ritsu/proofs/deadline.rs");

verus! {
spec fn budget<W>(q:Map<K,W>,key:K)->nat {
    if q.contains_key(key) {due_set(q,key.0).len()+1} else {1nat}
}
spec fn monotonic()->ActionPred<nat>{|a:nat,b:nat|b<=a}
spec fn work()->ActionPred<nat>{|a:nat,b:nat|b<a || (a==0 && b==0)}
spec fn bound(n:nat)->StatePred<nat>{|s:nat|s<=n}

fn driver<W>(q:&mut BTreeMap<K,W>,now:u64,key:K)->(out:(bool,W))
    requires btree_map_wf(old(q)),old(q)@.contains_key(key),key.0<=now,
    ensures work()(budget(old(q)@,key),budget(final(q)@,key)),
        out.0 ==> out.1==old(q)@[key],
        !out.0 ==> final(q)@.contains_key(key),
{
    fire(q,now,key)
}
fn concurrent<W>(q:&mut BTreeMap<K,W>,now:u64,key:K,other:K,w:W,cancel:bool)
    requires btree_map_wf(old(q)),old(q)@.contains_key(key),key.0<=now,other!=key,
    ensures monotonic()(budget(old(q)@,key),budget(final(q)@,key)),
        final(q)@.contains_key(key),final(q)@[key]==old(q)@[key],
{
    if cancel {
        let _=remove_timer(q,other);
        assert(due_set(q@,key.0).subset_of(due_set(old(q)@,key.0)));
    }else{admission(q,other,w,now,key);}
    proof {vstd::set_lib::lemma_len_subset(due_set(q@,key.0),due_set(old(q)@,key.0));}
}
fn observe<T>(value:Option<T>,now:u64,due:u64)->(out:Option<Result<T,()>>)
    requires now>=due,
    ensures work()(1,if out.is_some(){0nat}else{1nat}),
        value.is_some() ==> out==Some(Ok::<T,()>(value.unwrap())),
        value.is_none() ==> out==Some(Err::<T,()>(())),
{
    let expired=value.is_none() && elapsed(due,now);
    resolve(value,expired,())
}

// At rank one, a driver wake must reach the task and the operation
// poll must terminate. This is not a bound on wall-clock latency.
proof fn timeout_service(model:TempPred<nat>,n:nat)
    requires model.entails(always(lift_action(monotonic()))),
        model.entails(weak_fairness(work())),
    ensures model.entails(lift_state(bound(n)).leads_to(lift_state(bound(0)))),
{
    let p=|m:nat|lift_state(bound(m));
    assert forall|m:nat| #![trigger p(m)] m>0 implies model.entails(p(m).leads_to(p((m-1) as nat))) by {
        let a=bound(m);
        let b=bound((m-1) as nat);
        assert forall|s:nat| #[trigger] a(s) implies enabled(work())(s) by {assert(work()(s,0));}
        wf1(model,monotonic(),work(),a,b);
    }
    leads_to_rank_step_one(model,p);
    assert(model.entails(p(n).leads_to(p(0))));
}
}
