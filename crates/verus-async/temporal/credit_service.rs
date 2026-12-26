// A selected ticket may be one of several grants. Other permit returns
// cannot undo its selection. Completion includes unwinding the delivery
// guard, which may itself cause a service step for another target.
include!("../../ritsu/proofs/signal_handles.rs");
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;

verus! {
enum Phase { Queued(nat),Selected,Delivering,Complete(bool) }
enum Input { Offer,WithdrawEarlier,Poll,Return(bool),Other }
struct Sample { phase:Phase,last:Input }

spec fn position<W>(q:Map<u128,W>,k:u128)->Phase {
    if q.contains_key(k) {Phase::Queued(ahead(q,k).len())} else {Phase::Selected}
}
spec fn transition(s:Phase,input:Input)->Phase {
    match (s,input) {
        (Phase::Queued(n),Input::Offer)=>if n==0 {Phase::Selected} else {Phase::Queued((n-1) as nat)},
        (Phase::Queued(n),Input::WithdrawEarlier)=>if n==0 {s} else {Phase::Queued((n-1) as nat)},
        (Phase::Selected,Input::Poll)=>Phase::Delivering,
        (Phase::Delivering,Input::Return(ok))=>Phase::Complete(ok),
        _=>s,
    }
}
spec fn inputs()->ActionPred<Sample>{
    |s:Sample,t:Sample|match s.phase {
        Phase::Queued(n)=>t.last==Input::Offer || (n>0 && t.last==Input::WithdrawEarlier),
        Phase::Selected=>t.last==Input::Poll,
        Phase::Delivering=>match t.last {Input::Return(_)=>true,_=>false},
        Phase::Complete(_)=>true,
    }
}
spec fn steps()->ActionPred<Sample>{
    |s:Sample,t:Sample|t.phase==transition(s.phase,t.last)
}
spec fn remaining(s:Phase)->nat{
    match s {Phase::Queued(n)=>n+3,Phase::Selected=>2,Phase::Delivering=>1,Phase::Complete(_)=>0}
}
spec fn below(n:nat)->StatePred<Sample>{|s:Sample|remaining(s.phase)<=n}

proof fn eventual_resolution(model:TempPred<Sample>,rank:nat)
    requires model.entails(always(lift_action(steps()))),model.entails(weak_fairness(inputs())),
    ensures model.entails(lift_state(below(rank+3)).leads_to(lift_state(below(0)))),
        forall|s:Sample| #[trigger] below(0)(s)==(s.phase==Phase::Complete(true) || s.phase==Phase::Complete(false)),
{
    assert forall|s:Sample,t:Sample| #[trigger] steps()(s,t) implies
        remaining(t.phase)<=remaining(s.phase) &&
        (inputs()(s,t) && remaining(s.phase)>0 ==> remaining(t.phase)<remaining(s.phase)) by {
        match s.phase {Phase::Queued(_)=>{},Phase::Selected=>{},Phase::Delivering=>{},Phase::Complete(_)=>{}}
    }
    let p=|k:nat|lift_state(below(k));
    assert forall|k:nat| #![trigger p(k)] k>0 implies model.entails(p(k).leads_to(p((k-1) as nat))) by {
        assert forall|s:Sample| #[trigger] below(k)(s) implies enabled(inputs())(s) by {
            let last=match s.phase {
                Phase::Queued(_)=>Input::Offer,Phase::Selected=>Input::Poll,
                Phase::Delivering=>Input::Return(true),Phase::Complete(_)=>Input::Other,
            };
            let t=Sample{phase:transition(s.phase,last),last};
            assert(inputs()(s,t) && steps()(s,t));
        }
        wf1(model,steps(),inputs(),below(k),below((k-1) as nat));
    }
    leads_to_rank_step_one(model,p);
    assert(model.entails(p(rank+3).leads_to(p(0))));
}

proof fn offer<W>(q:Map<u128,W>,after:Map<u128,W>,free:usize,current:usize,wake:Option<(u128,W)>,k:u128)
    requires given(q,free,after,current,wake,false),
    ensures position(after,k)==transition(position(q,k),Input::Offer),
        q.contains_key(k) && !after.contains_key(k) ==> wake==Some((k,q[k])),
{
    if q.contains_key(k) {
        let id=wake.unwrap().0;
        assert(id<=k);
        if id==k {assert(ahead(q,k) =~= Set::<u128>::empty());}
        else {rank_after_removal(q,id,k);}
    }
}

fn offer_cut<P,W>(pool:&mut Pool<P,W>,p:P,Tracked(h):Tracked<Charged<P>>,Tracked(target):Tracked<&Waiting<P>>)
    ->(out:(P,Option<(u128,W)>))
    requires old(pool).inv(),old(pool).held@.id()==h.id(),h.value()==p,old(pool).live@.id()==target.id(),
    ensures final(pool).inv(),same_pool(old(pool),final(pool)),out.0==p,
        position(final(pool).queue@,target.key())==transition(position(old(pool).queue@,target.key()),Input::Offer),
        old(pool).queue@.contains_key(target.key()) && !final(pool).queue@.contains_key(target.key())
            ==> out.1==Some((target.key(),old(pool).queue@[target.key()])),
{
    let out=pool.return_charge(p,Tracked(h));
    proof {offer(old(pool).queue@,pool.queue@,old(pool).free,pool.free,out.1,target.key());}
    out
}

spec fn withdraw_input<W>(q:Map<u128,W>,id:u128,target:u128)->Input {
    if !q.contains_key(id) {Input::Offer}
    else if id<target {Input::WithdrawEarlier}
    else {Input::Other}
}

fn withdraw_cut<P,W>(pool:&mut Pool<P,W>,p:P,id:u128,Tracked(h):Tracked<Waiting<P>>,
    Tracked(target):Tracked<&Waiting<P>>)->(out:(P,Option<W>,Option<(u128,W)>))
    requires old(pool).inv(),old(pool).live@.id()==target.id(),h.id()==target.id(),h.key()==id,h.value()==p,
    ensures final(pool).inv(),same_pool(old(pool),final(pool)),out.0==p,
        position(final(pool).queue@,target.key())==transition(position(old(pool).queue@,target.key()),
            withdraw_input(old(pool).queue@,id,target.key())),
        old(pool).queue@.contains_key(target.key()) && !final(pool).queue@.contains_key(target.key())
            ==> out.2==Some((target.key(),old(pool).queue@[target.key()])),
{
    let tracked mut peer=h;
    proof {peer.disjoint(target);}
    let out=pool.withdraw_waiter(p,id,Tracked(peer));
    proof {
        let k=target.key();
        if !old(pool).queue@.contains_key(id) {
            offer(old(pool).queue@,pool.queue@,old(pool).free,pool.free,out.2,k);
        } else if old(pool).queue@.contains_key(k) {
            rank_after_removal(old(pool).queue@,id,k);
        }
    }
    out
}
}

verus! {
spec fn status<P,W>(q:Map<u128,W>,d:Option<Staged<P>>,ticket:Option<u128>)->Phase {
    if d.is_some() {Phase::Delivering} else {position(q,ticket.unwrap())}
}

}

// Both clients run the same registration and delivery bodies. They
// differ in what happens after normal completion or observer unwind.
macro_rules! project_waiter {
    ($pool_type:ident,$link:ident,$armed:ident,$initial:ident,$peer:ident,$repoll:ident) => {
        verus! {
            fn $initial<P,W>(pool:&mut $pool_type<P,W>,source:&mut Option<P>,wake:W)
                ->(out:(Option<Staged<P>>,Option<u128>,Tracked<Option<Waiting<P>>>,Option<W>))
                requires old(pool).inv(),old(source).is_some(),old(pool).free>0 || old(pool).next<u128::MAX,
                ensures final(pool).inv(),$link(old(pool),final(pool)),
                    pending_handle(&final(pool).live@,out.2@,out.1,old(source).unwrap()),
                    if old(pool).free>0 {
                        out.0.is_some() && final(pool).$armed(&out.0.unwrap()) && out.0.unwrap().pool==*old(source)
                            && status(final(pool).queue@,out.0,out.1)==Phase::Delivering
                    } else {
                        out.0.is_none() && *final(source)==*old(source) && out.1==Some(old(pool).next)
                            && status(final(pool).queue@,out.0,out.1)==Phase::Queued(old(pool).queue@.dom().len())
                    },
            {
                let mut ticket=None;
                let (d,h,w)=pool.poll(source,&mut ticket,Tracked(None),wake);
                if d.is_none() {
                    assert(ahead(pool.queue@,old(pool).next) =~= old(pool).queue@.dom());
                }
                (d,ticket,h,w)
            }

            fn $peer<P,W>(pool:&mut $pool_type<P,W>,source:&mut Option<P>,ticket:&mut Option<u128>,
                Tracked(peer):Tracked<Option<Waiting<P>>>,wake:W,Tracked(target):Tracked<&Waiting<P>>)
                ->(out:(Option<Staged<P>>,Tracked<Option<Waiting<P>>>,Option<W>))
                requires old(pool).inv(),old(source).is_some(),old(pool).live@.id()==target.id(),
                    pending_handle(&old(pool).live@,peer,*old(ticket),old(source).unwrap()),
                    old(ticket).is_some() || old(pool).next<u128::MAX || old(pool).free>0,
                ensures final(pool).inv(),$link(old(pool),final(pool)),
                    pending_handle(&final(pool).live@,out.1@,*final(ticket),old(source).unwrap()),
                    position(final(pool).queue@,target.key())==transition(position(old(pool).queue@,target.key()),Input::Other),
                    out.0.is_some() ==> final(pool).$armed(&out.0.unwrap()),
            {
                proof {target.agree(pool.live.borrow());}
                let out=pool.poll(source,ticket,Tracked(peer),wake);
                proof {
                    assert(target.key()<old(pool).next);
                    assert(ahead(pool.queue@,target.key()) =~= ahead(old(pool).queue@,target.key()));
                }
                out
            }

            fn $repoll<P,W>(pool:&mut $pool_type<P,W>,source:&mut Option<P>,ticket:&mut Option<u128>,
                Tracked(target):Tracked<Waiting<P>>,wake:W)->(out:(Option<Staged<P>>,Tracked<Option<Waiting<P>>>,Option<W>))
                requires old(pool).inv(),old(pool).live@.id()==target.id(),
                    *old(source)==Some(target.value()),*old(ticket)==Some(target.key()),
                ensures final(pool).inv(),$link(old(pool),final(pool)),
                    pending_handle(&final(pool).live@,out.1@,*final(ticket),target.value()),
                    status(final(pool).queue@,out.0,*final(ticket))==transition(position(old(pool).queue@,target.key()),Input::Poll),
                    if let Some(d)=out.0 {
                        final(pool).$armed(&d) && d.pool==*old(source) && final(source).is_none() && out.2==Some(wake)
                    } else {*final(ticket)==*old(ticket) && *final(source)==*old(source)},
            {
                let out=pool.poll(source,ticket,Tracked(Some(target)),wake);
                assert(ahead(pool.queue@,target.key()) =~= ahead(old(pool).queue@,target.key()));
                out
            }
        }
    };
}
project_waiter!(Pool,same_pool,staged,initial_cut,peer_cut,repoll_cut);
project_waiter!(Signals,linked,armed,signal_initial,signal_peer,signal_repoll);

verus! {
fn disposal_cut<P,W>(pool:&mut Pool<P,W>,delivery:Staged<P>,ok:bool)
    ->(out:Result<Permit<P>,(P,Option<(u128,W)>)>)
    requires old(pool).inv(),old(pool).staged(&delivery),
    ensures final(pool).inv(),same_pool(old(pool),final(pool)),
        transition(Phase::Delivering,Input::Return(ok))==Phase::Complete(out.is_ok()),
        match out {
            Ok(permit)=>final(pool).owns(&permit) && permit.grant@==delivery.grant@
                && Some(permit.pool)==delivery.pool && *final(pool)==*old(pool),
            Err((p,wake))=>Some(p)==delivery.pool &&
                final(pool).held@@.dom().len()+1==old(pool).held@@.dom().len()
                && given(old(pool).queue@,old(pool).free,final(pool).queue@,final(pool).free,wake,false),
        },
{
    if ok {Ok(pool.expose(delivery))} else {Err(pool.unwind(delivery))}
}
}

verus! {
// Merging an offer requires a buffered signal, which implies no queued
// target. In particular a selected target can coexist with that buffer.
proof fn merge_offer<W>(q:Map<u128,W>,after:Map<u128,W>,free:usize,current:usize,wake:Option<(u128,W)>,k:u128)
    requires notified(q,free),given(q,free,after,current,wake,true),
    ensures position(after,k)==transition(position(q,k),Input::Offer),
        q.contains_key(k) && !after.contains_key(k) ==> wake==Some((k,q[k])),
{
    if free==0 {offer(q,after,free,current,wake,k);}
}

fn signal_publish<P,W>(s:&mut Signals<P,W>,Tracked(target):Tracked<&Waiting<P>>)->(out:Option<(u128,W)>)
    requires old(s).inv(),old(s).live@.id()==target.id(),
    ensures final(s).inv(),linked(old(s),final(s)),final(s).published@==old(s).published@+1,
        position(final(s).queue@,target.key())==transition(position(old(s).queue@,target.key()),Input::Offer),
        old(s).queue@.contains_key(target.key()) && !final(s).queue@.contains_key(target.key())
            ==> out==Some((target.key(),old(s).queue@[target.key()])),
{
    let out=s.set();
    proof {merge_offer(old(s).queue@,s.queue@,old(s).free,s.free,out,target.key());}
    out
}

fn signal_withdraw<P,W>(s:&mut Signals<P,W>,id:u128,Tracked(h):Tracked<Waiting<P>>,
    Tracked(target):Tracked<&Waiting<P>>)->(out:(Option<W>,Option<(u128,W)>))
    requires old(s).inv(),old(s).live@.id()==target.id(),h.id()==target.id(),h.key()==id,
    ensures final(s).inv(),linked(old(s),final(s)),
        position(final(s).queue@,target.key())==transition(position(old(s).queue@,target.key()),
            withdraw_input(old(s).queue@,id,target.key())),
        old(s).queue@.contains_key(target.key()) && !final(s).queue@.contains_key(target.key())
            ==> out.1==Some((target.key(),old(s).queue@[target.key()])),
{
    let tracked mut peer=h;
    proof {peer.disjoint(target);}
    let out=s.cancel(id,Tracked(peer));
    proof {
        let k=target.key();
        if !old(s).queue@.contains_key(id) {
            merge_offer(old(s).queue@,s.queue@,old(s).free,s.free,out.1,k);
        } else if old(s).queue@.contains_key(k) {
            rank_after_removal(old(s).queue@,id,k);
        }
    }
    out
}

// Closing one disposal interval is simultaneously an offer to any
// pending peer on failure, or a stutter on normal consumption.
fn signal_return<P,W>(s:&mut Signals<P,W>,d:Staged<P>,ok:bool)->(out:(P,Option<(u128,W)>))
    requires old(s).inv(),old(s).armed(&d),
    ensures final(s).inv(),linked(old(s),final(s)),Some(out.0)==d.pool,
        final(s).published@==old(s).published@,
        transition(Phase::Delivering,Input::Return(ok))==Phase::Complete(final(s).consumed@>old(s).consumed@),
        forall|k:u128| #[trigger] position(final(s).queue@,k)==
            transition(position(old(s).queue@,k),if ok {Input::Other}else{Input::Offer}),
{
    let out=s.resolve(d,ok);
    proof {
        assert forall|k:u128| #[trigger] position(s.queue@,k)==
            transition(position(old(s).queue@,k),if ok {Input::Other}else{Input::Offer}) by {
            if !ok {merge_offer(old(s).queue@,s.queue@,old(s).free,s.free,out.1,k);}
        }
    }
    out
}
}

include!("registered_credit.rs");
include!("inventory.rs");
include!("credit_history.rs");
include!("credit_calls.rs");
include!("credit_peers.rs");
