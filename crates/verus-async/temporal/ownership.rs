// A live target is either in the physical map or already owns a grant.
// Exclude its own cancellation. Other parties may cancel at any point.
include!("service.rs");
fn main(){}

verus! {
spec fn position(keys:Set<u128>,id:u128)->Wait {
    if keys.contains(id) {Wait::Queued(keys.filter(|k:u128|k<id).len())}
    else {Wait::Selected}
}

proof fn removal(keys:Set<u128>,id:u128,key:u128,service:bool)
    requires keys.contains(key),!service ==> key!=id,
        service ==> forall|j:u128| #[trigger] keys.contains(j) ==> key<=j,
    ensures next()(position(keys,id),position(keys.remove(key),id)),
        service && keys.contains(id) ==> handoff()(position(keys,id),position(keys.remove(key),id)),
{
    let ahead=keys.filter(|k:u128|k<id);
    assert(keys.remove(key).filter(|k:u128|k<id) =~= ahead.remove(key));
    if key==id {
        assert(ahead =~= Set::<u128>::empty());
    }
}

spec fn after_poll(keys:Set<u128>,id:u128,ticket:Option<u128>,owns:bool)->Wait {
    if ticket==Some(id) && owns {Wait::Observed} else {position(keys,id)}
}

proof fn poll_step(before:Set<u128>,after:Set<u128>,id:u128,ticket:Option<u128>,new:u128,owns:bool)
    requires id<new, if ticket.is_some() {
        before==after && owns==!before.contains(ticket.unwrap())
    } else {after==if owns {before} else {before.insert(new)}},
    ensures next()(position(before,id),after_poll(after,id,ticket,owns)),
        ticket==Some(id) && !before.contains(id) ==>
            observe()(position(before,id),after_poll(after,id,ticket,owns)),
{
    assert(after.filter(|k:u128|k<id) =~= before.filter(|k:u128|k<id));
}

// Every non-cancelled queued target reaches the observed state if
// service continues while queued and selected targets are repolled.
proof fn target_progress(model:TempPred<Wait>,keys:Set<u128>,target:u128)
    requires keys.contains(target),model.entails(always(lift_action(next()))),
        model.entails(weak_fairness(handoff())),model.entails(weak_fairness(observe())),
    ensures model.entails(lift_state(|s:Wait|s==position(keys,target)).leads_to(lift_state(consumed()))),
{
    let rank=keys.filter(|k:u128|k<target).len();
    assert((|s:Wait|s==position(keys,target)) =~= queued(rank));
    eventual_observation(model,rank);
}
}

mod exclusive {
use super::{position,after_poll,removal,poll_step,next as step,handoff as service_action};
include!("../../ritsu/proofs/mutex.rs");

verus! {
proof fn grant<W>(q:Map<u128,W>,after:Map<u128,W>,out:Option<(u128,W)>,target:u128)
    requires selected(q,after,out),
    ensures step()(position(q.dom(),target),position(after.dom(),target)),
        q.contains_key(target) ==> service_action()(position(q.dom(),target),position(after.dom(),target)),
{
    if let Some((key,_))=out {
        assert(after.dom() =~= q.dom().remove(key));
        removal(q.dom(),target,key,true);
    }
}

fn unlock<T,W>(slot:&mut Option<T>,value:T,q:&mut BTreeMap<u128,W>,reserved:&mut bool,
    next:u128,Ghost(live):Ghost<Set<u128>>,target:u128)->(out:Option<(u128,W)>)
    requires old(slot).is_none(),btree_map_wf(old(q)),valid(old(q)@,live,next,false,*old(reserved)),
        live.contains(target),
    ensures valid(final(q)@,live,next,true,*final(reserved)),*final(slot)==Some(value),
        service_action()(position(old(q)@.dom(),target),position(final(q)@.dom(),target)),
{
    let out=return_guard(slot,value,q,reserved,next,Ghost(live));
    proof {grant(old(q)@,q@,out,target);}
    out
}

fn poll<T,W>(slot:&mut Option<T>,reserved:&mut bool,q:&mut BTreeMap<u128,W>,
    next:&mut u128,ticket:&mut Option<u128>,wake:W,empty:bool,Ghost(live):Ghost<Set<u128>>,target:u128)
    -> (out:(Option<T>,Option<W>))
    requires btree_map_wf(old(q)),valid(old(q)@,live,*old(next),old(slot).is_some(),*old(reserved)),
        *old(next)<u128::MAX,old(ticket).is_some() ==> live.contains(old(ticket).unwrap()),
        live.contains(target),
    ensures valid(final(q)@,rights(live,*old(ticket),*final(ticket)),*final(next),
            final(slot).is_some(),*final(reserved)),
        step()(position(old(q)@.dom(),target),after_poll(final(q)@.dom(),target,*old(ticket),out.0.is_some())),
        *old(ticket)==Some(target) && !old(q)@.contains_key(target) ==> out.0==*old(slot) && out.0.is_some(),
{
    // The live target excludes the free unreserved state. A fresh
    // arrival therefore queues even when the budget is exhausted.
    assert(slot.is_none() || *reserved);
    let out=metered_observe(slot,reserved,q,next,ticket,wake,empty,Ghost(live));
    proof {poll_step(old(q)@.dom(),q@.dom(),target,*old(ticket),*old(next),out.0.is_some());}
    out
}

fn cancel<W>(q:&mut BTreeMap<u128,W>,reserved:&mut bool,ticket:&mut Option<u128>,
    stored:bool,next:u128,Ghost(live):Ghost<Set<u128>>,target:u128)->(out:(Option<W>,Option<(u128,W)>))
    requires btree_map_wf(old(q)),valid(old(q)@,live,next,stored,*old(reserved)),live.contains(target),
        old(ticket).is_some(),live.contains(old(ticket).unwrap()),*old(ticket)!=Some(target),
    ensures valid(final(q)@,live.remove(old(ticket).unwrap()),next,stored,*final(reserved)),
        step()(position(old(q)@.dom(),target),position(final(q)@.dom(),target)),
        out.0.is_none() ==> service_action()(position(old(q)@.dom(),target),position(final(q)@.dom(),target)),
{
    let out=drop_future(q,reserved,ticket,stored,next,Ghost(live));
    proof {
        let key=old(ticket).unwrap();
        if out.0.is_some() {
            assert(q@.dom() =~= old(q)@.dom().remove(key));
            removal(old(q)@.dom(),target,key,false);
        } else {
            selected_owner(old(q)@,live,next,stored,*old(reserved),key);
            grant(old(q)@,q@,out.1,target);
        }
    }
    out
}
}
}

mod credits {
include!("loans.rs");
use super::{position,after_poll,removal,poll_step,next as step,handoff as service_action};
include!("../../ritsu/proofs/notify.rs");

verus! {
proof fn transfer<W>(q:Map<u128,W>,free:usize,after:Map<u128,W>,current:usize,
    wake:Option<(u128,W)>,merge:bool,target:u128)
    requires given(q,free,after,current,wake,merge),free>0 ==> q.is_empty(),
    ensures step()(position(q.dom(),target),position(after.dom(),target)),
        q.contains_key(target) ==> service_action()(position(q.dom(),target),position(after.dom(),target)),
{
    if let Some((key,_))=wake {
        assert(after.dom() =~= q.dom().remove(key));
        removal(q.dom(),target,key,true);
    }
}

fn release<W>(q:&mut BTreeMap<u128,W>,free:&mut usize,next:u128,cap:usize,
    Ghost(live):Ghost<Set<u128>>,Ghost(held):Ghost<nat>,target:u128)->(wake:Option<(u128,W)>)
    requires btree_map_wf(old(q)),balanced(old(q)@,live,next,*old(free),held,cap),
        held>0,live.contains(target),
    ensures balanced(final(q)@,live,next,*final(free),(held-1) as nat,cap),
        step()(position(old(q)@.dom(),target),position(final(q)@.dom(),target)),
        old(q)@.contains_key(target) ==>
            service_action()(position(old(q)@.dom(),target),position(final(q)@.dom(),target)),
{
    let wake=release_owned(q,free,next,cap,Ghost(live),Ghost(held));
    proof {transfer(old(q)@,*old(free),q@,*free,wake,false,target);}
    wake
}

// A fresh take can yield without changing any existing waiter's rank.
// At zero budget, a queued request still refreshes and a selected one
// completes. The unused observer on the deferred path is retired outside
// the queue lock, before the self-wake.
fn poll<W>(q:&mut BTreeMap<u128,W>,next:&mut u128,ticket:&mut Option<u128>,free:&mut usize,
    wake:W,empty:bool,Ghost(live):Ghost<Set<u128>>,Ghost(held):Ghost<nat>,cap:usize,target:u128)->(out:(bool,Option<W>))
    requires btree_map_wf(old(q)),live.contains(target),
        *old(next)<u128::MAX || old(ticket).is_some() || *old(free)>0,
        balanced(old(q)@,live,*old(next),*old(free),held,cap),
        old(ticket).is_some() ==> live.contains(old(ticket).unwrap()),
    ensures balanced(final(q)@,advance(live,*old(ticket),*final(ticket)),*final(next),
            *final(free),if out.0 {held+1} else {held},cap),
        step()(position(old(q)@.dom(),target),after_poll(final(q)@.dom(),target,*old(ticket),out.0)),
        *old(ticket)==Some(target) && !old(q)@.contains_key(target) ==> out.0,
        old(ticket).is_some() ==> out.0==!old(q)@.contains_key(old(ticket).unwrap()),
        old(ticket).is_none() ==> out.0==(!empty && *old(free)>0),
        empty && old(ticket).is_none() && *old(free)>0 ==>
            out==(false,Some(wake)) && final(ticket).is_none() && *final(free)==*old(free)
            && *final(next)==*old(next) && final(q)@==old(q)@,
{
    if empty && needs_budget(*ticket,*free) { return (false,Some(wake)); }
    let out=attempt(q,next,ticket,free,wake,Ghost(live),Ghost(held),cap);
    proof {poll_step(old(q)@.dom(),q@.dom(),target,*old(ticket),*old(next),out.0);}
    out
}

fn cancel<W>(q:&mut BTreeMap<u128,W>,ticket:&mut Option<u128>,free:&mut usize,next:u128,cap:usize,
    Ghost(live):Ghost<Set<u128>>,Ghost(held):Ghost<nat>,target:u128)->(out:(Option<W>,Option<(u128,W)>))
    requires btree_map_wf(old(q)),balanced(old(q)@,live,next,*old(free),held,cap),live.contains(target),
        old(ticket).is_some(),live.contains(old(ticket).unwrap()),*old(ticket)!=Some(target),
    ensures balanced(final(q)@,live.remove(old(ticket).unwrap()),next,*final(free),held,cap),
        step()(position(old(q)@.dom(),target),position(final(q)@.dom(),target)),
        out.0.is_none() && old(q)@.contains_key(target) ==>
            service_action()(position(old(q)@.dom(),target),position(final(q)@.dom(),target)),
{
    let out=drop_credit(q,ticket,free,next,cap,Ghost(live),Ghost(held));
    proof {
        let key=old(ticket).unwrap();
        if out.0.is_some() {
            assert(q@.dom() =~= old(q)@.dom().remove(key));
            removal(old(q)@.dom(),target,key,false);
        } else {
            transfer(old(q)@,*old(free),q@,*free,out.1,false,target);
        }
    }
    out
}

// Notify coalesces only a stored, unreserved signal. While any target
// is queued, publishing must service the oldest remaining ticket.
fn notify<W>(q:&mut BTreeMap<u128,W>,free:&mut usize,target:u128,next:u128,
    Ghost(live):Ghost<Set<u128>>,Ghost(p):Ghost<nat>,Ghost(c):Ghost<nat>,Ghost(m):Ghost<nat>)
    ->(wake:Option<(u128,W)>)
    requires btree_map_wf(old(q)),accounted(old(q)@,live,next,*old(free),p,c,m),old(q)@.contains_key(target),
    ensures accounted(final(q)@,live,next,*final(free),p+1,c,m),
        service_action()(position(old(q)@.dom(),target),position(final(q)@.dom(),target)),
{
    let wake=issue(q,free,next,Ghost(live),Ghost(p),Ghost(c),Ghost(m));
    proof {transfer(old(q)@,*old(free),q@,*free,wake,true,target);}
    wake
}

fn redirect<W>(q:&mut BTreeMap<u128,W>,ticket:&mut Option<u128>,free:&mut usize,target:u128,next:u128,
    Ghost(live):Ghost<Set<u128>>,Ghost(p):Ghost<nat>,Ghost(c):Ghost<nat>,Ghost(m):Ghost<nat>)
    ->(out:(Option<W>,Option<(u128,W)>))
    requires btree_map_wf(old(q)),accounted(old(q)@,live,next,*old(free),p,c,m),old(ticket).is_some(),
        *old(ticket)!=Some(target),old(q)@.contains_key(target),live.contains(old(ticket).unwrap()),
    ensures accounted(final(q)@,live.remove(old(ticket).unwrap()),next,*final(free),p,c,m),
        step()(position(old(q)@.dom(),target),position(final(q)@.dom(),target)),
        out.0.is_none() ==> service_action()(position(old(q)@.dom(),target),position(final(q)@.dom(),target)),
{
    let out=withdraw_signal(q,ticket,free,next,Ghost(live),Ghost(p),Ghost(c),Ghost(m));
    proof {
        let key=old(ticket).unwrap();
        if out.0.is_some() {
            assert(q@.dom() =~= old(q)@.dom().remove(key));
            removal(old(q)@.dom(),target,key,false);
        } else {
            transfer(old(q)@,*old(free),q@,*free,out.1,true,target);
        }
    }
    out
}

fn poll_signal<W>(q:&mut BTreeMap<u128,W>,next:&mut u128,ticket:&mut Option<u128>,free:&mut usize,
    wake:W,empty:bool,target:u128,Ghost(live):Ghost<Set<u128>>,Ghost(p):Ghost<nat>,Ghost(c):Ghost<nat>,Ghost(m):Ghost<nat>)
    ->(out:(bool,Option<W>))
    requires btree_map_wf(old(q)),live.contains(target),
        *old(next)<u128::MAX || old(ticket).is_some() || *old(free)>0,
        accounted(old(q)@,live,*old(next),*old(free),p,c,m),
        old(ticket).is_some() ==> live.contains(old(ticket).unwrap()),
    ensures accounted(final(q)@,advance(live,*old(ticket),*final(ticket)),*final(next),
            *final(free),p,if out.0 {c+1} else {c},m),
        step()(position(old(q)@.dom(),target),after_poll(final(q)@.dom(),target,*old(ticket),out.0)),
        *old(ticket)==Some(target) && !old(q)@.contains_key(target) ==> out.0,
        old(ticket).is_some() ==> out.0==!old(q)@.contains_key(old(ticket).unwrap()),
        old(ticket).is_none() ==> out.0==(!empty && *old(free)>0),
        empty && old(ticket).is_none() && *old(free)>0 ==>
            out==(false,Some(wake)) && final(ticket).is_none() && *final(free)==*old(free)
            && *final(next)==*old(next) && final(q)@==old(q)@,
{
    if empty && needs_budget(*ticket,*free) { return (false,Some(wake)); }
    let out=wait_signal(q,next,ticket,free,wake,Ghost(live),Ghost(p),Ghost(c),Ghost(m));
    proof {poll_step(old(q)@.dom(),q@.dom(),target,*old(ticket),*old(next),out.0);}
    out
}
}
}
