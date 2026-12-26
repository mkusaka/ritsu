// A fixed admitted key bounds the prefix. New admissions are always
// younger. The registry proof supplies both the executable updates
// and the predicates for successful, blocked and failed polls.
include!("../../ritsu/proofs/ordered_set.rs");
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;
mod progress { include!("role_progress.rs"); }

verus! {
struct Prefix {
    live:Set<u64>,
    held:Set<u64>,
}
enum Event { Other, Ready(u64), Failed(u64), Deliver(u64), Blocked }
struct Turn { keys:Prefix,last:Event }
enum Role { Child(u64), Parent }

spec fn prefix<E,T>(live:Map<u64,E>,held:Map<u64,T>,bound:u64)->Prefix {
    Prefix{live:live.dom().filter(|k:u64|k<=bound),held:held.dom().filter(|k:u64|k<=bound)}
}

spec fn step(s:Prefix,t:Prefix,input:Event)->bool {
    match input {
        Event::Other=>s==t,
        Event::Ready(k)=>s.live.contains(k) && !s.held.contains(k)
            && t.live==s.live.remove(k) && t.held==s.held.insert(k),
        Event::Failed(k)=>s.live.contains(k) && t.live==s.live.remove(k) && t.held==s.held,
        Event::Deliver(k)=>s.held.contains(k) && t.live==s.live && t.held==s.held.remove(k),
        Event::Blocked=>s==t && (!s.live.is_empty() || s.held.is_empty()),
    }
}

fn admit_cut<E,T>(live:&mut BTreeMap<u64,E>,held:&BTreeMap<u64,T>,next:&mut u64,
    limit:usize,entry:E,bound:u64)->(out:Result<(),E>)
    requires ordered_state(old(live)@,held@,*old(next),limit),bound<*old(next),*old(next)<u64::MAX,
        btree_map_wf(old(live)),btree_map_wf(held),
    ensures step(prefix(old(live)@,held@,bound),prefix(final(live)@,held@,bound),Event::Other),
        ordered_state(final(live)@,held@,*final(next),limit),bound<*final(next),
        if old(live)@.dom().len()+held@.dom().len()==limit {
            out==Err::<(),E>(entry) && final(live)@==old(live)@
        } else {
            out.is_ok() && final(live)@.dom().len()==old(live)@.dom().len()+1
        },
{
    let result=try_admit(live,held,next,limit,entry);
    if result.is_ok() {
        assert(!old(live)@.contains_key(*old(next)));
        assert(live@.dom() =~= old(live)@.dom().insert(*old(next)));
    }
    assert(prefix(live@,held@,bound).live =~= prefix(old(live)@,held@,bound).live);
    result
}

fn ready_cut<E,T>(live:&mut BTreeMap<u64,E>,held:&mut BTreeMap<u64,T>,
    next:u64,limit:usize,k:u64,value:T,bound:u64)
    requires ordered_state(old(live)@,old(held)@,next,limit),old(live)@.contains_key(k),
        btree_map_wf(old(live)),btree_map_wf(old(held)),
    ensures step(prefix(old(live)@,old(held)@,bound),prefix(final(live)@,final(held)@,bound),
            if k<=bound {Event::Ready(k)} else {Event::Other}),
        ordered_state(final(live)@,final(held)@,next,limit),
        final(live)@.dom().len()+final(held)@.dom().len()==old(live)@.dom().len()+old(held)@.dom().len(),
{
    ready_order(live,held,next,limit,k,value);
    let ghost s=prefix(old(live)@,old(held)@,bound);
    let ghost t=prefix(live@,held@,bound);
    if k<=bound {
        assert(!old(held)@.contains_key(k));
        assert(t.live =~= s.live.remove(k));
        assert(t.held =~= s.held.insert(k));
    } else {
        assert(t.live =~= s.live);
        assert(t.held =~= s.held);
    }
}

fn fail_cut<E,T>(live:&mut BTreeMap<u64,E>,held:&BTreeMap<u64,T>,
    next:u64,limit:usize,k:u64,bound:u64)->(out:E)
    requires ordered_state(old(live)@,held@,next,limit),old(live)@.contains_key(k),
        btree_map_wf(old(live)),
    ensures step(prefix(old(live)@,held@,bound),prefix(final(live)@,held@,bound),
            if k<=bound {Event::Failed(k)} else {Event::Other}),
        ordered_state(final(live)@,held@,next,limit),out==old(live)@[k],
        final(live)@.dom().len()+held@.dom().len()<limit,
{
    let item=failed_poll(live,held,next,limit,k);
    let ghost s=prefix(old(live)@,held@,bound);
    let ghost t=prefix(live@,held@,bound);
    if k<=bound {assert(t.live =~= s.live.remove(k));}
    else {assert(t.live =~= s.live);}
    item
}

fn output_cut<E,T>(live:&BTreeMap<u64,E>,held:&mut BTreeMap<u64,T>,
    next:u64,limit:usize,first:u64,pending:Option<u64>,bound:u64)->(out:Option<T>)
    requires ordered_state(live@,old(held)@,next,limit),
        btree_map_wf(old(held)),oldest(old(held)@,Some(first)),oldest(live@,pending),
    ensures ordered_state(live@,final(held)@,next,limit),
        step(prefix(live@,old(held)@,bound),prefix(live@,final(held)@,bound),
            if out.is_none() {Event::Blocked} else if first<=bound {Event::Deliver(first)} else {Event::Other}),
        out.is_some() ==> live@.dom().len()+final(held)@.dom().len()<limit,
{
    let result=deliver_order(live,held,next,limit,first,pending);
    let ghost s=prefix(live@,old(held)@,bound);
    let ghost t=prefix(live@,held@,bound);
    if result.is_some() {
        if first<=bound {assert(t.held =~= s.held.remove(first));}
        else {assert(t.held =~= s.held);}
    } else if first<=bound {
        assert(live@.contains_key(pending.unwrap()));
        assert(s.live.contains(pending.unwrap()));
        assert(!s.live.is_empty());
    } else {
        assert(s.held =~= Set::empty());
    }
    result
}
}

verus! {
spec fn order_next()->ActionPred<Turn> {
    |s:Turn,t:Turn|step(s.keys,t.keys,t.last)
}

spec fn backlog(s:Turn)->nat {
    if cfg!(overcharge_output) {s.keys.live.len()+2*s.keys.held.len()}
    else {2*s.keys.live.len()+s.keys.held.len()}
}

spec fn responsible(keys:Set<u64>)->u64 {
    choose|k:u64|keys.contains(k)
}

spec fn role(s:Turn)->Role {
    if s.keys.live.is_empty() {Role::Parent}
    else {Role::Child(responsible(s.keys.live))}
}

spec fn service()->ActionPred<Turn> {
    |s:Turn,t:Turn|match role(s) {
        Role::Child(k)=>t.last==Event::Ready(k) || t.last==Event::Failed(k)
            || (cfg!(idle_child_control) && t.last==Event::Other),
        Role::Parent=>t.last is Deliver || t.last==Event::Blocked,
    }
}

spec fn duties()->progress::Duties<Turn,Role> {
    progress::Duties{next:order_next(),service:service(),
        role:|s:Turn|role(s),rank:|s:Turn|backlog(s)}
}

spec fn drained()->StatePred<Turn> {
    |s:Turn|s.keys.live.is_empty() && s.keys.held.is_empty()
}

proof fn descent(s:Turn,t:Turn)
    requires order_next()(s,t),
    ensures backlog(t)<=backlog(s),
        service()(s,t) && backlog(s)>0 ==> backlog(t)<backlog(s),
        backlog(t)==backlog(s) ==> role(s)==role(t),
        drained()(s)==(backlog(s)==0),drained()(t)==(backlog(t)==0),
{
    match t.last {
        Event::Ready(k)=>{assert(s.keys.live.contains(k) && !s.keys.held.contains(k));},
        Event::Failed(k)=>{assert(s.keys.live.contains(k));},
        Event::Deliver(k)=>{assert(s.keys.held.contains(k));},
        _=>{},
    }
}

proof fn admitted_prefix_drains(model:TempPred<Turn>)
    requires model.entails(always(lift_action(order_next()))),
        forall|r:Role| #[trigger] model.entails(weak_fairness(duties().duty(r))),
    ensures model.entails(lift_state(|s:Turn|!drained()(s)).leads_to(always(lift_state(drained())))),
{
    assert forall|s:Turn| #[trigger] enabled(service())(s) by {
        let last=match role(s) {
            Role::Child(k)=>Event::Ready(k),
            Role::Parent=>Event::Blocked,
        };
        assert(service()(s,Turn{last,..s}));
    }
    assert forall|s:Turn,t:Turn| #[trigger] order_next()(s,t) implies {
        &&& backlog(t)<=backlog(s)
        &&& service()(s,t) && backlog(s)>0 ==> backlog(t)<backlog(s)
        &&& backlog(t)==backlog(s) ==> role(s)==role(t)
        &&& drained()(s)==(backlog(s)==0) && drained()(t)==(backlog(t)==0)
    } by {descent(s,t);}
    duties().settle(model,|s:Turn|!drained()(s),drained());
}
}
