// The FIFO semaphore and reader retirement use the same local handoff
// relation with different ranks. At admission the number of prior readers
// is sampled, so it need not be bounded at the time the writer queued
// beyond the representable machine count.
verus! {
enum Writer {
    Gate(Wait),
    Readers(Wait),
}

spec fn weight(w:Wait)->nat {
    match w {
        Wait::Queued(k)=>k+2,
        Wait::Selected=>1,
        Wait::Observed=>0,
    }
}
spec fn remaining(s:Writer)->nat {
    match s {
        Writer::Gate(w)=>weight(w)+2*(usize::MAX as nat)+1,
        Writer::Readers(w)=>weight(w),
    }
}
spec fn advance_wait(s:Wait,t:Wait)->bool {
    handoff()(s,t) || observe()(s,t)
}
spec fn writer_service()->ActionPred<Writer>{
    |s:Writer,t:Writer|match (s,t) {
        (Writer::Gate(a),Writer::Gate(b))=>advance_wait(a,b),
        (Writer::Gate(Wait::Observed),Writer::Readers(b))=>weight(b)<=2*(usize::MAX as nat),
        (Writer::Readers(a),Writer::Readers(b))=>advance_wait(a,b) ||
            (a==Wait::Observed && b==Wait::Observed),
        _=>false,
    }
}
spec fn writer_next()->ActionPred<Writer>{
    |s:Writer,t:Writer|s==t || writer_service()(s,t)
}
spec fn bounded(n:nat)->StatePred<Writer>{
    |s:Writer|remaining(s)<=n
}
spec fn serve(w:Wait)->Wait {
    match w {
        Wait::Queued(n)=>if n==0 {Wait::Selected}else{Wait::Queued((n-1) as nat)},
        Wait::Selected=>Wait::Observed,
        Wait::Observed=>Wait::Observed,
    }
}

proof fn writer_descent(s:Writer,t:Writer)
    requires writer_service()(s,t),
    ensures remaining(t)<remaining(s) || remaining(t)==0,
{
    match (s,t) {
        (Writer::Gate(a),Writer::Gate(b))=>{assert(weight(a)>weight(b));}
        (Writer::Readers(a),Writer::Readers(b))=>{assert(weight(a)>weight(b) || weight(b)==0);}
        _=>{}
    }
}

// Weak fairness of the active phase requires continued FIFO service,
// repoll of a selected target, a drain check after admission, retirement
// of existing readers and final writer repoll. No target cancellation.
proof fn eventual_writer(model:TempPred<Writer>,bound:nat)
    requires model.entails(always(lift_action(writer_next()))),
        model.entails(weak_fairness(writer_service())),
    ensures model.entails(lift_state(bounded(bound)).leads_to(lift_state(bounded(0)))),
        forall|s:Writer| #[trigger] bounded(0)(s)==(s==Writer::Readers(Wait::Observed)),
{
    assert forall|s:Writer,t:Writer| #[trigger] writer_service()(s,t) implies
        remaining(t)<remaining(s) || remaining(t)==0 by {
        writer_descent(s,t);
    }
    assert forall|s:Writer| #[trigger] enabled(writer_service())(s) by {
        let t=match s {
            Writer::Gate(Wait::Observed)=>Writer::Readers(Wait::Observed),
            Writer::Gate(w)=>Writer::Gate(serve(w)),
            Writer::Readers(w)=>Writer::Readers(serve(w)),
        };
        assert(writer_service()(s,t));
    }
    let p=|n:nat|lift_state(bounded(n));
    assert forall|n:nat| #![trigger p(n)] n>0 implies model.entails(p(n).leads_to(p((n-1) as nat))) by {
        wf1(model,writer_next(),writer_service(),bounded(n),bounded((n-1) as nat));
    }
    leads_to_rank_step_one(model,p);
    assert(model.entails(p(bound).leads_to(p(0))));
}

// The first probe after gate acquisition either obtains the protected
// value immediately or begins retirement at the current reader count.
fn admitted<T>(slot:&mut Option<T>,Ghost(strong):Ghost<usize>,reports:usize)->(out:Option<T>)
    requires old(slot).is_some(),1<=strong<=reports,
    ensures writer_service()(Writer::Gate(Wait::Observed),Writer::Readers(
        if out.is_some() {Wait::Observed}else{drain_view(strong,reports)})),
        if out.is_some() {strong==1 && reports==1 && final(slot).is_none() && out==*old(slot)}
            else {reports>1 && *final(slot)==*old(slot)},
{
    reserve(slot,reports)
}
}

mod admission {
use super::{Writer,Wait,writer_next,writer_service,remaining};
include!("../../ritsu/proofs/lease.rs");

verus! {
spec fn queued<W>(q:Map<u128,W>,target:u128)->Writer {
    Writer::Gate(if q.contains_key(target) {Wait::Queued(ahead(q,target).len())}
        else {Wait::Selected})
}

// A fresh writer either takes the sole free permit or starts behind
// exactly the current set of live registrations. Its bound leaves room
// for readers arriving before the turnstile is acquired.
fn start<W,P>(q:&mut BTreeMap<u128,W>,next:&mut u128,free:&mut usize,
    wake:W,source:&mut Option<P>,Ghost(live):Ghost<Set<u128>>,Ghost(held):Ghost<nat>)
    ->(out:(Option<P>,Option<u128>,Option<W>))
    requires btree_map_wf(old(q)),*old(next)<u128::MAX || *old(free)>0,old(source).is_some(),
        balanced(old(q)@,live,*old(next),*old(free),held,1),
    ensures balanced(final(q)@,advance(live,None,out.1),*final(next),
            *final(free),held+if out.0.is_some(){1nat}else{0nat},1),
        if out.0.is_some() {
            out.1.is_none() && out.0==*old(source) && held==0
            && remaining(Writer::Gate(Wait::Observed))==2*(usize::MAX as nat)+1
        } else {
            out.1==Some(*old(next)) && *final(source)==*old(source)
            && remaining(queued(final(q)@,*old(next)))==2*(usize::MAX as nat)+3+old(q)@.dom().len()
        },
{
    let id=*next;
    let mut ticket=None;
    let (permit,retired)=acquire_lease(q,next,&mut ticket,free,wake,source,Ghost(live),Ghost(held),1);
    proof {
        if permit.is_some() {
            vstd::set_lib::lemma_len_subset(old(q)@.dom(),live);
        } else {
            assert(ahead(q@,id) =~= old(q)@.dom());
        }
    }
    (permit,ticket,retired)
}

proof fn leave<W>(q:Map<u128,W>,key:u128,target:u128,selected:bool)
    requires q.contains_key(key),!selected ==> key!=target,
        selected ==> forall|k:u128| #[trigger] q.contains_key(k) ==> key<=k,
    ensures writer_next()(queued(q,target),queued(q.remove(key),target)),
        selected && q.contains_key(target) ==> writer_service()(queued(q,target),queued(q.remove(key),target)),
{
    let before=ahead(q,target);
    assert(ahead(q.remove(key),target) =~= before.remove(key));
    if key==target {assert(before =~= Set::<u128>::empty());}
}

proof fn handoff<W>(q:Map<u128,W>,after:Map<u128,W>,free:usize,current:usize,
    out:Option<(u128,W)>,target:u128)
    requires given(q,free,after,current,out,false),
    ensures writer_next()(queued(q,target),queued(after,target)),
        q.contains_key(target) ==> writer_service()(queued(q,target),queued(after,target)),
{
    if let Some((key,_))=out {leave(q,key,target,true);}
}

fn release<W,P>(q:&mut BTreeMap<u128,W>,free:&mut usize,next:u128,
    permit:P,Ghost(live):Ghost<Set<u128>>,target:u128)->(out:(P,Option<(u128,W)>))
    requires btree_map_wf(old(q)),balanced(old(q)@,live,next,*old(free),1,1),live.contains(target),
    ensures balanced(final(q)@,live,next,*final(free),0,1),
        writer_service()(queued(old(q)@,target),queued(final(q)@,target)),
{
    proof {
        if !q@.contains_key(target) {
            assert(q@.dom().subset_of(live.remove(target)));
            vstd::set_lib::lemma_len_subset(q@.dom(),live.remove(target));
        }
    }
    let out=release_lease(q,free,next,1,permit,Ghost(live),Ghost(1));
    proof {handoff(old(q)@,q@,*old(free),*free,out.1,target);}
    out
}

fn cancel<W>(q:&mut BTreeMap<u128,W>,ticket:&mut Option<u128>,free:&mut usize,next:u128,
    Ghost(live):Ghost<Set<u128>>,Ghost(held):Ghost<nat>,target:u128)
    ->(out:(Option<W>,Option<(u128,W)>))
    requires btree_map_wf(old(q)),balanced(old(q)@,live,next,*old(free),held,1),live.contains(target),
        old(ticket).is_some(),live.contains(old(ticket).unwrap()),*old(ticket)!=Some(target),
    ensures balanced(final(q)@,live.remove(old(ticket).unwrap()),next,*final(free),held,1),
        writer_next()(queued(old(q)@,target),queued(final(q)@,target)),
        out.0.is_none() && old(q)@.contains_key(target) ==>
            writer_service()(queued(old(q)@,target),queued(final(q)@,target)),
{
    let key=ticket.unwrap();
    let out=drop_credit(q,ticket,free,next,1,Ghost(live),Ghost(held));
    proof {
        if out.0.is_some() {leave(old(q)@,key,target,false);}
        else {handoff(old(q)@,q@,*old(free),*free,out.1,target);}
    }
    out
}

fn poll<W,P>(q:&mut BTreeMap<u128,W>,next:&mut u128,ticket:&mut Option<u128>,
    free:&mut usize,wake:W,source:&mut Option<P>,Ghost(live):Ghost<Set<u128>>,
    Ghost(held):Ghost<nat>,target:u128)->(out:(Option<P>,Option<W>))
    requires btree_map_wf(old(q)),*old(next)<u128::MAX || old(ticket).is_some() || *old(free)>0,old(source).is_some(),
        balanced(old(q)@,live,*old(next),*old(free),held,1),live.contains(target),
        old(ticket).is_some() ==> live.contains(old(ticket).unwrap()),
    ensures balanced(final(q)@,advance(live,*old(ticket),*final(ticket)),*final(next),
            *final(free),held+if out.0.is_some(){1nat}else{0nat},1),
        if *old(ticket)==Some(target) && !old(q)@.contains_key(target) {
            writer_service()(queued(old(q)@,target),Writer::Gate(Wait::Observed))
                && out.0==*old(source) && final(source).is_none() && held==0
        } else {queued(old(q)@,target)==queued(final(q)@,target)},
{
    let prior=*ticket;
    let out=acquire_lease(q,next,ticket,free,wake,source,Ghost(live),Ghost(held),1);
    proof {
        if prior==Some(target) && !old(q)@.contains_key(target) {
            assert(old(q)@.dom().subset_of(live.remove(target)));
            vstd::set_lib::lemma_len_subset(old(q)@.dom(),live.remove(target));
        } else {
            assert(target<*old(next));
            assert(ahead(q@,target) =~= ahead(old(q)@,target));
        }
    }
    out
}
}
}
