// Count each removed slot as one service edge, even when the owner
// coalesces several removals into a single report.
include!("service.rs");
mod ring {include!("../../ritsu/proofs/uring.rs");}
include!("../../ritsu/proofs/retirement_wait.rs");

verus! {
spec fn phase(n:nat)->Wait {
    if n==0 {Wait::Selected} else {Wait::Queued((n-1) as nat)}
}

proof fn remove_slot<T>(v:Seq<Option<T>>,end:nat,i:int)
    requires end<=v.len(),0<=i<v.len(),v[i].is_some(),
    ensures remaining(v,end)==remaining(v.update(i,None),end)+if i<end {1nat}else{0nat},
    decreases end,
{
    if end>0 {
        remove_slot(v,(end-1) as nat,i);
        if i==end-1 {assert(v.update(i,None)[end-1].is_none());}
        else {assert(v.update(i,None)[end-1]==v[end-1]);}
    }
}

enum Cause { Tail, Data(u64,u64), Marker(bool,u64,i32) }

spec fn permits(c:Cause,i:usize,k:usize)->bool {
    match c {
        Cause::Tail=>i>=k,
        Cause::Data(expected,got)=>i<k && expected==got,
        Cause::Marker(armed,id,rc)=>i<k && armed && id==u64::MAX && rc==0,
    }
}

fn retire_one<T>(v:&mut [Option<T>],i:usize,k:usize,c:Cause,Ghost(ahead):Ghost<nat>)->(out:Option<T>)
    requires i<old(v)@.len(),
    ensures permits(c,i,k) ==> (out==old(v)@[i as int] && final(v)@==old(v)@.update(i as int,None)),
        !permits(c,i,k) ==> (out.is_none() && final(v)@==old(v)@),
        next()(phase(remaining(old(v)@,old(v)@.len())),phase(remaining(final(v)@,final(v)@.len()))),
        out.is_some() ==> delivery_turn()(Delivery::Pending(remaining(old(v)@,old(v)@.len()),ahead),
            Delivery::Pending(remaining(final(v)@,final(v)@.len()),ahead)),
        out.is_some() ==> handoff()(phase(remaining(old(v)@,old(v)@.len())),phase(remaining(final(v)@,final(v)@.len()))),
{
    let ghost before=v@;
    let item=match c {
        Cause::Tail=>ring::withdraw(&mut v[i],i,k),
        Cause::Data(expected,got)=>if i<k {ring::claim_completion(&mut v[i],expected,got)} else {None},
        Cause::Marker(armed,id,rc)=>if i<k {
            ring::after_drain(&mut v[i],ring::witnessed(armed,id,rc))
        } else {None},
    };
    if item.is_some() {
        proof {remove_slot(before,before.len(),i as int);}
    }else{
        assert(v@ =~= before);
    }
    item
}

// Weak service requires a terminal witness for some remaining slot,
// not a guarantee that Linux will produce it. Observation additionally
// requires terminal publication, callback delivery and fair repoll.
proof fn eventual_retirement<T>(model:TempPred<Wait>,v:Seq<Option<T>>)
    requires model.entails(always(lift_action(next()))),
        model.entails(weak_fairness(handoff())),
        model.entails(weak_fairness(observe())),
        exists|i:int| 0<=i<v.len() && (#[trigger] v[i]).is_some(),
    ensures model.entails(lift_state(|w:Wait|w==phase(remaining(v,v.len()))).leads_to(lift_state(consumed()))),
{
    no_hidden(v,v.len());
    let r=(remaining(v,v.len())-1) as nat;
    assert((|w:Wait|w==phase(remaining(v,v.len()))) =~= queued(r));
    eventual_observation(model,r);
}
}

verus! {
// Conditional on the second snapshot returning unresolved work. A
// physical slot may retire before the publisher acquires the status
// mutex. Separate the zero publication, detach, predecessor callbacks,
// target callback and repoll so none is hidden in a slot-removal step.
enum Delivery {
    Pending(nat,nat),
    Published(nat),
    Batch(nat),
    Woken,
    Ready,
}
spec fn delivery_rank(s:Delivery)->nat {
    match s {
        Delivery::Pending(slots,ahead)=>slots+ahead+4,
        Delivery::Published(ahead)=>ahead+3,
        Delivery::Batch(ahead)=>ahead+2,
        Delivery::Woken=>1,
        Delivery::Ready=>0,
    }
}
spec fn advance_delivery(s:Delivery)->Delivery {
    match s {
        Delivery::Pending(slots,ahead) if slots==0=>Delivery::Published(ahead),
        Delivery::Pending(slots,ahead)=>Delivery::Pending((slots-1) as nat,ahead),
        Delivery::Published(ahead)=>Delivery::Batch(ahead),
        Delivery::Batch(ahead) if ahead==0=>Delivery::Woken,
        Delivery::Batch(ahead)=>Delivery::Batch((ahead-1) as nat),
        _=>Delivery::Ready,
    }
}
spec fn delivery_turn()->ActionPred<Delivery> {
    |s:Delivery,t:Delivery|t==advance_delivery(s)
}
spec fn delivery_next()->ActionPred<Delivery> {
    |s:Delivery,t:Delivery|{
        ||| t==s
        ||| delivery_turn()(s,t)
        ||| match (s,t) {
            (Delivery::Pending(n,a),Delivery::Pending(m,b))=>m==n && b<=a,
            (Delivery::Published(a),Delivery::Published(b))=>b<=a,
            // A spontaneous poll observes a detached ticket immediately.
            (Delivery::Batch(_),Delivery::Ready)=>true,
            _=>false,
        }
    }
}
spec fn at_most(n:nat)->StatePred<Delivery>{
    |s:Delivery|delivery_rank(s)<=n
}
spec fn before<W>(q:Map<u128,W>,target:u128)->nat {
    q.dom().filter(|j:u128|j<target).len()
}

fn enroll<W>(head:&mut Head<Option<W>>,tail:&mut Tail<Option<W>>,counter:&mut u128,reported:usize)
    ->(out:Option<u128>)
    requires btree_map_wf(old(tail)),fifo(*old(head),old(tail)@),
        fresh(members(*old(head),old(tail)@),*old(counter)),*old(counter)<u128::MAX,
    ensures out.is_some()==(reported>0),
        out.is_none() ==> members(*final(head),final(tail)@)==members(*old(head),old(tail)@),
        out.is_some() ==> {
            &&& members(*final(head),final(tail)@).contains_key(out.unwrap())
            &&& before(members(*final(head),final(tail)@),out.unwrap())==members(*old(head),old(tail)@).dom().len()
        },
{
    let ticket=enroll_monitor(head,tail,counter);
    let wait=pending_report(reported,ticket);
    if wait.is_none() {
        let _=cancel_event(head,tail,ticket);
        assert(!members(*old(head),old(tail)@).contains_key(ticket));
        assert(members(*head,tail@) =~= members(*old(head),old(tail)@));
    }
    wait
}

fn arm_monitor<W>(head:&mut Head<Option<W>>,tail:&mut Tail<Option<W>>,id:&mut u128,w:W)
    ->(out:Result<Option<W>,Option<W>>)
    requires btree_map_wf(old(tail)),fifo(*old(head),old(tail)@),*old(id)<u128::MAX,
    ensures btree_map_wf(final(tail)),fifo(*final(head),final(tail)@),
        out.is_ok() ==> {
            &&& *final(id)==*old(id)
            &&& members(*final(head),final(tail)@).contains_key(*old(id))
            &&& members(*final(head),final(tail)@)[*old(id)]==Some(w)
            &&& before(members(*final(head),final(tail)@),*old(id))==before(members(*old(head),old(tail)@),*old(id))
        },
        out.is_err() ==> *final(id)==u128::MAX && out==Err::<Option<W>,_>(Some(w)),
{
    refresh_event(head,tail,id,Some(w))
}

fn cancel_peer<W>(head:&mut Head<W>,tail:&mut Tail<W>,target:u128,other:u128,Ghost(n):Ghost<nat>)->(out:Option<W>)
    requires btree_map_wf(old(tail)),fifo(*old(head),old(tail)@),other!=target,
        members(*old(head),old(tail)@).contains_key(target),
    ensures members(*final(head),final(tail)@).contains_key(target),
        delivery_next()(Delivery::Pending(n,before(members(*old(head),old(tail)@),target)),
            Delivery::Pending(n,before(members(*final(head),final(tail)@),target))),
        delivery_next()(Delivery::Published(before(members(*old(head),old(tail)@),target)),
            Delivery::Published(before(members(*final(head),final(tail)@),target))),
{
    let out=independent_drop(head,tail,other,target);
    proof {
        let a=members(*old(head),old(tail)@).dom().filter(|j:u128|j<target);
        let b=members(*head,tail@).dom().filter(|j:u128|j<target);
        assert(b.subset_of(a));
        vstd::set_lib::lemma_len_subset(b,a);
    }
    out
}

fn retire_detach<W>(head:&mut Head<W>,tail:&mut Tail<W>,target:u128)->(out:(Head<W>,Tail<W>))
    requires btree_map_wf(old(tail)),fifo(*old(head),old(tail)@),
        members(*old(head),old(tail)@).contains_key(target),
    ensures members(out.0,out.1@).contains_key(target),
        members(out.0,out.1@)[target]==members(*old(head),old(tail)@)[target],
        delivery_turn()(Delivery::Published(before(members(*old(head),old(tail)@),target)),
            Delivery::Batch(before(members(out.0,out.1@),target))),
{
    detach_event(head,tail)
}

// Ordered extraction is a specification of the inline head then the
// standard tree's into_values iterator. A missing waker costs one turn.
fn retire_callback<W>(head:&mut Head<Option<W>>,tail:&mut Tail<Option<W>>,target:u128)->(out:(u128,Option<W>))
    requires btree_map_wf(old(tail)),fifo(*old(head),old(tail)@),
        members(*old(head),old(tail)@).contains_key(target),
        members(*old(head),old(tail)@)[target].is_some(),
    ensures delivery_turn()(Delivery::Batch(before(members(*old(head),old(tail)@),target)),
            if out.0==target {Delivery::Woken} else {Delivery::Batch(before(members(*final(head),final(tail)@),target))}),
        out.0==target ==> out.1.is_some() && out.1==members(*old(head),old(tail)@)[target],
        out.0!=target ==> members(*final(head),final(tail)@).contains_key(target)
            && members(*final(head),final(tail)@)[target]==members(*old(head),old(tail)@)[target],
{
    let (key,w)=select_event(head,tail).unwrap();
    proof {
        let a=members(*old(head),old(tail)@).dom().filter(|j:u128|j<target);
        let b=members(*head,tail@).dom().filter(|j:u128|j<target);
        if key==target {
            assert(a =~= Set::<u128>::empty()) by {
                assert forall|j:u128| #[trigger] a.contains(j) implies false by {
                    assert(members(*old(head),old(tail)@).contains_key(j));
                }
            }
        } else {
            assert(a.contains(key));
            assert(b =~= a.remove(key));
        }
    }
    (key,w)
}

fn publish_terminal<T>(v:&[Option<T>],Ghost(ahead):Ghost<nat>)->(count:usize)
    ensures count==remaining(v@,v@.len()),
        delivery_turn()(Delivery::Pending(remaining(v@,v@.len()),ahead),Delivery::Published(ahead))
            <==> count==0,
{
    outstanding(v)
}

fn repoll_monitor<W>(head:&mut Head<W>,tail:&mut Tail<W>,id:&mut u128,w:W,Ghost(ahead):Ghost<nat>)->(out:Result<W,W>)
    requires btree_map_wf(old(tail)),fifo(*old(head),old(tail)@),*old(id)<u128::MAX,
        !members(*old(head),old(tail)@).contains_key(*old(id)),
    ensures out==Err::<W,W>(w),*final(id)==u128::MAX,
        delivery_turn()(Delivery::Woken,if out.is_err() {Delivery::Ready} else {Delivery::Woken}),
        delivery_next()(Delivery::Batch(ahead),if out.is_err() {Delivery::Ready} else {Delivery::Woken}),
{
    refresh_event(head,tail,id,w)
}

proof fn delivery_progress(model:TempPred<Delivery>,slots:nat,ahead:nat)
    requires model.entails(always(lift_action(delivery_next()))),
        model.entails(weak_fairness(delivery_turn())),
    ensures model.entails(lift_state(at_most(slots+ahead+4)).leads_to(lift_state(at_most(0)))),
        at_most(slots+ahead+4)(Delivery::Pending(slots,ahead)),
        forall|s:Delivery| #[trigger] at_most(0)(s)==(s==Delivery::Ready),
{
    let p=|n:nat|lift_state(at_most(n));
    assert forall|n:nat| #![trigger p(n)] n>0 implies model.entails(p(n).leads_to(p((n-1) as nat))) by {
        assert forall|s:Delivery| #[trigger] at_most(n)(s) implies enabled(delivery_turn())(s) by {
            assert(delivery_turn()(s,advance_delivery(s)));
        }
        wf1(model,delivery_next(),delivery_turn(),at_most(n),at_most((n-1) as nat));
    }
    leads_to_rank_step_one(model,p);
    assert(model.entails(p(slots+ahead+4).leads_to(p(0))));
}
}

verus! {
// A drain first observes owner exit. Reaper registration happens later
// and can find an arbitrarily large, but finite, callback prefix.
enum Shutdown {Owner(Delivery),Retiring(Delivery)}

spec fn drain_turn()->ActionPred<Shutdown> {
    |s:Shutdown,t:Shutdown| match (s,t) {
        (Shutdown::Owner(Delivery::Ready),Shutdown::Retiring(_))=>true,
        (Shutdown::Owner(a),Shutdown::Owner(b))=>a!=Delivery::Ready && delivery_turn()(a,b),
        (Shutdown::Retiring(a),Shutdown::Retiring(b))=>delivery_turn()(a,b),
        _=>false,
    }
}
spec fn drain_next()->ActionPred<Shutdown> {
    |s:Shutdown,t:Shutdown| drain_turn()(s,t) || match (s,t) {
        (Shutdown::Retiring(_),Shutdown::Owner(_))=>cfg!(reopen_exit_control),
        (Shutdown::Owner(a),Shutdown::Owner(b))
        | (Shutdown::Retiring(a),Shutdown::Retiring(b))=>delivery_next()(a,b),
        _=>false,
    }
}
spec fn phase_bound(second:bool,n:nat)->StatePred<Shutdown> {
    |s:Shutdown| match s {
        Shutdown::Owner(a)=> !second && delivery_rank(a)+1<=n,
        Shutdown::Retiring(b)=> !second || delivery_rank(b)<=n,
    }
}
proof fn drain_phase(model:TempPred<Shutdown>,second:bool)
    requires model.entails(always(lift_action(drain_next()))),
        model.entails(weak_fairness(drain_turn())),
    ensures forall|n:nat| model.entails(#[trigger] lift_state(phase_bound(second,n))
        .leads_to(lift_state(phase_bound(second,0)))),
{
    let p=|n:nat|lift_state(phase_bound(second,n));
    assert forall|n:nat| #![trigger p(n)] n>0 implies model.entails(p(n).leads_to(p((n-1) as nat))) by {
        assert forall|s:Shutdown| #[trigger] phase_bound(second,n)(s) implies enabled(drain_turn())(s) by {
            match s {
                Shutdown::Owner(Delivery::Ready)=>assert(drain_turn()(s,Shutdown::Retiring(Delivery::Ready))),
                Shutdown::Owner(a)=>assert(drain_turn()(s,Shutdown::Owner(advance_delivery(a)))),
                Shutdown::Retiring(b)=>assert(drain_turn()(s,Shutdown::Retiring(advance_delivery(b)))),
            }
        }
        wf1(model,drain_next(),drain_turn(),phase_bound(second,n),phase_bound(second,(n-1) as nat));
    }
    leads_to_rank_step_one(model,p);
    assert forall|n:nat| #[trigger] model.entails(lift_state(phase_bound(second,n)).leads_to(lift_state(phase_bound(second,0)))) by {assert(model.entails(p(n).leads_to(p(0))));}
}

proof fn drain_progress(model:TempPred<Shutdown>,owner_rank:nat)
    requires model.entails(always(lift_action(drain_next()))),
        model.entails(weak_fairness(drain_turn())),
    ensures model.entails(lift_state(phase_bound(false,owner_rank)).leads_to(lift_state(phase_bound(true,0)))),
        forall|s:Shutdown| #[trigger] phase_bound(true,0)(s)==(s==Shutdown::Retiring(Delivery::Ready)),
{
    drain_phase(model,false);
    drain_phase(model,true);
    let entered=lift_state(phase_bound(false,0));
    let by_rank=|n:nat|lift_state(phase_bound(true,n));
    let done=by_rank(0);
    leads_to_exists_intro(model,by_rank,done);
    assert forall|e:Execution<Shutdown>| #[trigger] entered.satisfied_by(e)
        implies tla_exists(by_rank).satisfied_by(e) by {
        if let Shutdown::Retiring(b)=e.head() {assert(by_rank(delivery_rank(b)).satisfied_by(e));}
    }
    entails_implies_leads_to(model,entered,tla_exists(by_rank));
    leads_to_trans(model,entered,tla_exists(by_rank),done);
    leads_to_trans(model,lift_state(phase_bound(false,owner_rank)),entered,done);
}
}
