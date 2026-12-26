// A retained generation in a JoinSet. New arrivals can be unbounded.
// The first probe either consumes a result or installs one callback.
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;
include!("../proofs/completion_queue.rs");

verus! {
enum Member { Queued(bool,nat), Waiting, Callback, Taken }

spec fn probe()->ActionPred<Member> {
    |s:Member,t:Member|match s {
        Member::Queued(second,n)=>if n>0 {t==Member::Queued(second,(n-1) as nat)}
            else {t==Member::Taken || (!second && t==Member::Waiting)},
        _=>false,
    }
}
spec fn resolve()->ActionPred<Member> {
    |s:Member,t:Member|s==Member::Waiting && t==Member::Callback
}
spec fn post_key()->ActionPred<Member> {
    |s:Member,t:Member|s==Member::Callback && match t {
        Member::Queued(second,_)=>second,
        _=>false,
    }
}
spec fn advance()->ActionPred<Member> {
    |s:Member,t:Member|s==t || probe()(s,t) || resolve()(s,t) || post_key()(s,t)
}
spec fn waiting()->StatePred<Member>{ |s:Member|s==Member::Waiting }
spec fn callback()->StatePred<Member>{ |s:Member|s==Member::Callback }
spec fn collected()->StatePred<Member>{ |s:Member|s==Member::Taken }
spec fn queued(second:bool)->StatePred<Member>{
    |s:Member|match s {Member::Queued(b,_)=>b==second,_=>false}
}
spec fn position(second:bool,n:nat)->StatePred<Member>{
    |s:Member|s==Member::Queued(second,n)
}
spec fn after_probe(second:bool)->StatePred<Member>{
    |s:Member|s==Member::Taken || (!second && s==Member::Waiting)
}

proof fn prefix(model:TempPred<Member>,second:bool,n:nat)
    requires model.entails(always(lift_action(advance()))),model.entails(weak_fairness(probe())),
    ensures model.entails(lift_state(position(second,n)).leads_to(lift_state(after_probe(second)))),
    decreases n,
{
    let p=position(second,n);
    assert forall|s:Member| #[trigger] p(s) implies enabled(probe())(s) by {
        let next=if n>0 {Member::Queued(second,(n-1) as nat)} else {Member::Taken};
        assert(probe()(s,next));
    }
    if n==0 {
        wf1(model,advance(),probe(),p,after_probe(second));
    } else {
        let smaller=(n-1) as nat;
        wf1(model,advance(),probe(),p,position(second,smaller));
        prefix(model,second,smaller);
        leads_to_trans(model,lift_state(p),lift_state(position(second,smaller)),lift_state(after_probe(second)));
    }
}

proof fn sweep(model:TempPred<Member>,second:bool)
    requires model.entails(always(lift_action(advance()))),model.entails(weak_fairness(probe())),
    ensures model.entails(lift_state(queued(second)).leads_to(lift_state(after_probe(second)))),
{
    let by_rank=|n:nat|lift_state(position(second,n));
    let done=lift_state(after_probe(second));
    assert forall|n:nat| #[trigger] model.entails(by_rank(n).leads_to(done)) by {
        prefix(model,second,n);
    }
    leads_to_exists_intro(model,by_rank,done);
    assert forall|e:Execution<Member>| #[trigger] lift_state(queued(second)).satisfied_by(e)
        implies tla_exists(by_rank).satisfied_by(e) by {
        if let Member::Queued(_,n)=e.head() {assert(by_rank(n).satisfied_by(e));}
    }
    entails_implies_leads_to(model,lift_state(queued(second)),tla_exists(by_rank));
    leads_to_trans(model,lift_state(queued(second)),tla_exists(by_rank),done);
}

proof fn join_progress(model:TempPred<Member>)
    requires model.entails(always(lift_action(advance()))),
        model.entails(weak_fairness(probe())),model.entails(weak_fairness(resolve())),
        model.entails(weak_fairness(post_key())),
    ensures model.entails(lift_state(queued(false)).leads_to(lift_state(collected()))),
{
    sweep(model,true);
    sweep(model,false);
    assert(resolve()(Member::Waiting,Member::Callback));
    assert(post_key()(Member::Callback,Member::Queued(true,0)));
    wf1(model,advance(),resolve(),waiting(),callback());
    wf1(model,advance(),post_key(),callback(),queued(true));
    let w=lift_state(waiting());
    let c=lift_state(callback());
    let q=lift_state(queued(true));
    let d=lift_state(collected());
    assert(after_probe(true) =~= collected());
    leads_to_trans(model,w,c,q);
    leads_to_trans(model,w,q,d);
    entails_implies_leads_to(model,d,d);
    or_leads_to(model,w,d,d);
    entails_implies_leads_to(model,lift_state(after_probe(false)),w.or(d));
    leads_to_trans(model,lift_state(queued(false)),lift_state(after_probe(false)),w.or(d));
    leads_to_trans(model,lift_state(queued(false)),w.or(d),d);
}
}

verus! {
// A later append stutters in the tracked projection. Each successful
// take ahead of the selected key reduces its rank by exactly one.
fn before_key<K:Copy,W>(q:&mut VecDeque<K>,waiter:&mut Option<W>,key:K,
        later:Option<K>,second:bool,Ghost(i):Ghost<nat>)
    requires i<old(q)@.len(),old(q)@[i as int]==key,
        later.is_none() ==> i>0,
    ensures match later {
        Some(_)=>final(q)@[i as int]==key &&
            advance()(Member::Queued(second,i),Member::Queued(second,i)),
        None=>final(q)@[i-1]==key &&
            probe()(Member::Queued(second,i),Member::Queued(second,(i-1) as nat)),
    },
{
    if let Some(peer)=later {
        let _=publish(q,waiter,peer);
    } else {
        let _=take_ready(q);
        assert(q@[i-1]==old(q)@[i as int]);
    }
}

// Polling the selected member never suspends between removing its key
// and moving either its result or its completion registration.
fn head_probe<T,K:Copy>(q:&mut VecDeque<K>,slot:&mut Slot<T,K>,
        handle:&mut Option<K>,second:bool)->(out:Option<T>)
    requires old(q)@.len()>0,*old(handle)==Some(old(q)@[0]),
        *old(slot)==Slot::<T,K>::Waiting(None) && !second || (*old(slot)) is Finished,
    ensures final(q)@==old(q)@.subrange(1,old(q)@.len() as int),
        match *old(slot) {
            Slot::Waiting(_)=>out.is_none() && *final(slot)==Slot::<T,K>::Waiting(*old(handle))
                && *final(handle)==*old(handle)
                && probe()(Member::Queued(second,0),Member::Waiting),
            Slot::Finished(v)=>out==Some(v) && *final(slot)==Slot::<T,K>::Taken
                && final(handle).is_none() && probe()(Member::Queued(second,0),Member::Taken),
            _=>false,
        },
{
    let key=take_ready(q).unwrap();
    let next=if matches!(slot,Slot::Waiting(_)) {Some(key)} else {None};
    let (prior,_)=observe(slot,next);
    let _=release_receipt(handle,&prior);
    match prior { Slot::Finished(value)=>Some(value),_=>None }
}

// The observer is consumed once. The completion may be delayed until an
// arbitrary finite queue prefix has accumulated. The output cannot move
// to the parent until the second key has reached the head.
fn delayed_key<T,K:Copy,W>(value:T,key:K,q:&mut VecDeque<K>,waiter:&mut Option<W>,
        slot:&mut Slot<T,K>)->(out:Option<W>)
    requires *old(slot)==Slot::<T,K>::Waiting(Some(key)),
    ensures *final(slot)==Slot::<T,K>::Finished(value),
        out==*old(waiter),final(waiter).is_none(),
        final(q)@==old(q)@.push(key),resolve()(Member::Waiting,Member::Callback),
        post_key()(Member::Callback,Member::Queued(true,old(q)@.len())),
{
    let callback=match finish(slot,value) {
        Ok(Some(k))=>k,
        _=>{assert(false);key}
    };
    publish(q,waiter,callback)
}
}
