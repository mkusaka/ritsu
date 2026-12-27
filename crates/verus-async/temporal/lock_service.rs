// A persistent future owns its ticket even after dispatch removed the
// corresponding map entry. Only observation spends that selected ticket.
include!("../../ritsu/proofs/lock_handles.rs");
use super::Wait;
use verus_temporal_logic::defs::*;
use verus_temporal_logic::rules::*;

verus! {
spec fn watching<W>(q:Map<u128,W>,k:u128)->Wait {
    if q.contains_key(k) {Wait::Queued(ahead(q,k).len())} else {Wait::Selected}
}

proof fn oldest<W>(q:Map<u128,W>,after:Map<u128,W>,out:Option<(u128,W)>,k:u128)
    requires q.contains_key(k),selected(q,after,out),
    ensures super::handoff()(watching(q,k),watching(after,k)),
        !after.contains_key(k) ==> out==Some((k,q[k])),
{
    let id=out.unwrap().0;
    assert(id<=k);
    if id==k {
        assert(ahead(q,k) =~= Set::<u128>::empty());
    } else {
        rank_after_removal(q,id,k);
    }
}

proof fn present<T,W>(q:&Protected<T,W>,target:&WaitToken)
    requires q.inv(),q.live@.id()==target.id(),q.live@@.contains_key(target.key()),
    ensures q.live@@.contains_key(target.key()),target.key()<q.next,
        !q.queue@.contains_key(target.key()) ==> q.value.is_some() && q.reserved,
{
    if !q.queue@.contains_key(target.key()) {
        selected_owner(q.queue@,q.live@@.dom(),q.next,q.value.is_some(),q.reserved,target.key());
    }
}

fn release_cut<T,W>(q:&mut Protected<T,W>,guard:Held<T>,Tracked(target):Tracked<&WaitToken>)
    ->(out:Option<(u128,W)>)
    requires old(q).inv(),old(q).live@.id()==target.id(),guard.belongs(old(q)),
    ensures event(watching(old(q).queue@,target.key()),
            watching(final(q).queue@,target.key()),
            Input::Unlock),
        final(q).inv(),same_mutex(old(q),final(q)),
        super::handoff()(watching(old(q).queue@,target.key()),watching(final(q).queue@,target.key())),
        !final(q).queue@.contains_key(target.key()) ==>
            out==Some((target.key(),old(q).queue@[target.key()])),
        final(q).owner@==Some(guard.owner@),
{
    proof {target.agree(q.live.borrow());present(q,target);}
    let out=q.unlock(guard);
    proof {oldest(old(q).queue@,q.queue@,out,target.key());}
    out
}

fn cancel_cut<T,W>(q:&mut Protected<T,W>,id:u128,Tracked(peer):Tracked<WaitToken>,
    Tracked(target):Tracked<&WaitToken>)->(out:(Option<W>,Option<(u128,W)>))
    requires old(q).inv(),old(q).live@.id()==target.id(),peer.id()==target.id(),peer.key()==id,
    ensures event(watching(old(q).queue@,target.key()),
            watching(final(q).queue@,target.key()),
            if old(q).queue@.contains_key(id) {Input::Other} else {Input::CancelSelected}),
        final(q).inv(),same_mutex(old(q),final(q)),
        super::next()(watching(old(q).queue@,target.key()),watching(final(q).queue@,target.key())),
        !old(q).queue@.contains_key(id) ==> super::handoff()(watching(old(q).queue@,target.key()),watching(final(q).queue@,target.key())),
        old(q).queue@.contains_key(target.key()) && !final(q).queue@.contains_key(target.key()) ==>
            out.1==Some((target.key(),old(q).queue@[target.key()])),
{
    let tracked mut other=peer;
    proof {target.agree(q.live.borrow());present(q,target);unique_pending(&mut other,target);}
    let out=q.cancel(id,Tracked(other));
    proof {
        let k=target.key();
        if old(q).queue@.contains_key(id) {
            if old(q).queue@.contains_key(k) {
                rank_after_removal(old(q).queue@,id,k);
            }
        } else {
            selected_owner(old(q).queue@,old(q).live@@.dom(),old(q).next,
                old(q).value.is_some(),old(q).reserved,id);
            assert(old(q).queue@.contains_key(k));
            oldest(old(q).queue@,q.queue@,out.1,k);
        }
    }
    out
}

fn try_cut<T,W>(q:&mut Protected<T,W>,Tracked(target):Tracked<&WaitToken>)->(out:Option<Held<T>>)
    requires old(q).inv(),old(q).live@.id()==target.id(),
    ensures final(q).inv(),same_mutex(old(q),final(q)),out.is_none(),
        event(watching(old(q).queue@,target.key()),watching(final(q).queue@,target.key()),Input::Other),
{
    proof {target.agree(q.live.borrow());present(q,target);}
    q.try_lock()
}

// A new arrival, granted rival or refresh cannot move the target back.
fn rival_cut<T,W>(q:&mut Protected<T,W>,ticket:&mut Option<u128>,Tracked(h):Tracked<Option<WaitToken>>,
    wake:W,Tracked(target):Tracked<&WaitToken>)->(out:(Option<Held<T>>,Tracked<Option<WaitToken>>,Option<W>))
    requires old(q).inv(),old(q).live@.id()==target.id(),ticket_owner(&old(q).live@,*old(ticket),h),
        old(ticket).is_some() || old(q).next<u128::MAX,
    ensures event(watching(old(q).queue@,target.key()),
            watching(final(q).queue@,target.key()),
            Input::Other),
        final(q).inv(),same_mutex(old(q),final(q)),
        watching(old(q).queue@,target.key())==watching(final(q).queue@,target.key()),
        ticket_owner(&final(q).live@,*final(ticket),out.1@),
        out.0.is_some() ==> out.0.unwrap().belongs(final(q)),
{
    proof {target.agree(q.live.borrow());present(q,target);}
    let out=q.poll(ticket,Tracked(h),wake);
    proof {
        let k=target.key();
        assert(ahead(old(q).queue@,k) =~= ahead(q.queue@,k));
    }
    out
}

fn target_cut<T,W>(q:&mut Protected<T,W>,ticket:&mut Option<u128>,Tracked(target):Tracked<WaitToken>,wake:W)
    ->(out:(Option<Held<T>>,Tracked<Option<WaitToken>>,Option<W>))
    requires old(q).inv(),old(q).live@.id()==target.id(),*old(ticket)==Some(target.key()),
    ensures event(watching(old(q).queue@,target.key()),
            if out.0.is_some() {Wait::Observed} else {watching(final(q).queue@,target.key())},
            Input::PollTarget),
        final(q).inv(),same_mutex(old(q),final(q)),
        ticket_owner(&final(q).live@,*final(ticket),out.1@),
        if let Some(g)=out.0 {
            &&& super::observe()(watching(old(q).queue@,target.key()),Wait::Observed)
            &&& g.belongs(final(q)) && Some(g.owner@)==old(q).owner@
            &&& out.1@.is_none() && out.2==Some(wake)
        } else {
            &&& old(q).queue@.contains_key(target.key()) && *final(ticket)==*old(ticket)
            &&& watching(final(q).queue@,target.key())==watching(old(q).queue@,target.key())
        },
{
    let out=q.poll(ticket,Tracked(Some(target)),wake);
    proof {assert(ahead(old(q).queue@,target.key()) =~= ahead(q.queue@,target.key()));}
    out
}
}

// Fairness names inputs. While queued we need an eventual unlock or
// cancellation of a selected predecessor, while selected only a poll of
// this target is needed. A poll of a queued target is permitted to stutter.
verus! {
enum Input { Unlock, CancelSelected, PollTarget, Other }
struct Frame { state:Wait,last:Input }

spec fn event(start:Wait,finish:Wait,last:Input)->bool {
    forall|prev:Input| #[trigger] legal()(Frame{state:start,last:prev},Frame{state:finish,last})
}
spec fn enabled_input()->ActionPred<Frame> {
    |s:Frame,t:Frame|match s.state {
        Wait::Queued(_)=>t.last==Input::Unlock || t.last==Input::CancelSelected,
        Wait::Selected=>t.last==Input::PollTarget,
        Wait::Observed=>true,
    }
}
spec fn legal()->ActionPred<Frame> {
    |s:Frame,t:Frame|match t.last {
        Input::Unlock|Input::CancelSelected=>super::handoff()(s.state,t.state),
        Input::PollTarget=>if s.state==Wait::Selected {super::observe()(s.state,t.state)}
            else {s.state==t.state},
        Input::Other=>s.state==t.state || super::handoff()(s.state,t.state),
    }
}
spec fn distance(s:Wait)->nat {
    match s {
        Wait::Queued(n)=>n+2,
        Wait::Selected=>1,
        Wait::Observed=>0,
    }
}
spec fn near(n:nat)->StatePred<Frame>{|s:Frame|distance(s.state)<=n}

proof fn guard_eventually_received(model:TempPred<Frame>,rank:nat)
    requires model.entails(always(lift_action(legal()))),model.entails(weak_fairness(enabled_input())),
    ensures model.entails(lift_state(near(rank+2)).leads_to(lift_state(near(0)))),
        forall|s:Frame| #[trigger] near(0)(s)==(s.state==Wait::Observed),
{
    assert forall|s:Frame,t:Frame| #[trigger] legal()(s,t) implies
        distance(t.state)<=distance(s.state) &&
        (enabled_input()(s,t) && distance(s.state)>0 ==> distance(t.state)<distance(s.state)) by {
        match s.state {Wait::Queued(_)=>{},Wait::Selected=>{},Wait::Observed=>{}}
    }
    let p=|k:nat|lift_state(near(k));
    assert forall|k:nat| #![trigger p(k)] k>0 implies model.entails(p(k).leads_to(p((k-1) as nat))) by {
        assert forall|s:Frame| #[trigger] near(k)(s) implies enabled(enabled_input())(s) by {
            let t=match s.state {
                Wait::Queued(n)=>Frame{state:if n==0 {Wait::Selected} else {Wait::Queued((n-1) as nat)},
                    last:Input::Unlock},
                Wait::Selected=>Frame{state:Wait::Observed,last:Input::PollTarget},
                Wait::Observed=>Frame{state:Wait::Observed,last:Input::Other},
            };
            assert(enabled_input()(s,t) && legal()(s,t));
        }
        wf1(model,legal(),enabled_input(),near(k),near((k-1) as nat));
    }
    leads_to_rank_step_one(model,p);
    assert(model.entails(p(rank+2).leads_to(p(0))));
}
}

include!("../../ritsu/proofs/shared/observer_cut.rs");
include!("registered_observers.rs");

verus! {
fn poll_registered<T,W>(q:&mut Protected<T,PPtr<W>>,Tracked(r):Tracked<&mut WakeRights<W>>,
        id:&mut Option<u128>,Tracked(token):Tracked<Option<WaitToken>>,wake:W)
    ->(out:(Option<Held<T>>,Tracked<Option<WaitToken>>,Option<W>))
    requires old(q).inv(),witnesses(old(q).queue@,*old(r)),
        ticket_owner(&old(q).live@,*old(id),token),
        old(id).is_some() || old(q).next<u128::MAX ||
            (old(q).value.is_some() && !old(q).reserved),
    ensures final(q).inv(),same_mutex(old(q),final(q)),witnesses(final(q).queue@,*final(r)),
        old(q).next<=final(q).next,
        out.0.is_none() ==> final(q).owner@==old(q).owner@,
        out.0.is_some() ==> final(q).owner@.is_none(),
        ticket_owner(&final(q).live@,*final(id),out.1@),
        final(q).live@@.dom()==rights(old(q).live@@.dom(),*old(id),*final(id)),
        final(r).dom()==if old(id).is_none() && out.0.is_none() {old(r).dom().insert(old(q).next)} else {old(r).dom()},
        old(id).is_some() ==> out.0.is_some()==!old(r).contains_key(old(id).unwrap()),
        out.0.is_none() ==> *final(id)==if old(id).is_some() {*old(id)} else {Some(old(q).next)},
        if let Some(g)=out.0 {
            &&& g.belongs(final(q)) && Some(g.owner@)==old(q).owner@
            &&& at_front(old(q).live@@.dom(),*old(id))
            &&& out.2==Some(wake) && *final(r)==*old(r) && final(id).is_none()
        } else {
            let k=final(id).unwrap();
            &&& final(id).is_some() && final(r).contains_key(k) && final(r)[k].value()==wake
            &&& out.2==value_of(right_at(*old(r),k))
            &&& final(r).remove(k)==old(r).remove(k)
        },
        old(id).is_some() ==> event(watching(old(q).queue@,old(id).unwrap()),
            if out.0.is_some() {Wait::Observed} else {watching(final(q).queue@,old(id).unwrap())},
            Input::PollTarget),
{
    let (ptr,Tracked(owner))=PPtr::new(wake);
    let (guard,handle,retired)=q.poll(id,Tracked(token),ptr);
    proof {
        if old(id).is_some() {
            let k=old(id).unwrap();
            assert(ahead(old(q).queue@,k) =~= ahead(q.queue@,k));
        } else {assert(!old(q).queue@.contains_key(old(q).next));}
    }
    let (old_wake,_)=apply_change(Ghost(old(q).queue@),Ghost(q.queue@),Tracked(r),
        Ghost(*id),Ghost(Some(ptr)),Tracked(Some(owner)),retired,None);
    assert(r.dom() =~= if old(id).is_none() && guard.is_none() {old(r).dom().insert(old(q).next)} else {old(r).dom()});
    (guard,handle,old_wake)
}

fn unlock_registered<T,W>(q:&mut Protected<T,PPtr<W>>,Tracked(r):Tracked<&mut WakeRights<W>>,
        guard:Held<T>)->(out:Option<W>)
    requires old(q).inv(),witnesses(old(q).queue@,*old(r)),guard.belongs(old(q)),
    ensures final(q).inv(),same_mutex(old(q),final(q)),witnesses(final(q).queue@,*final(r)),
        old(q).owner@.is_none(),
        final(q).owner@==Some(guard.owner@),out.is_some()==!old(r).is_empty(),
        final(q).live==old(q).live,first_removed(*old(r),*final(r),out),
        forall|k:u128| #[trigger] old(r).contains_key(k) ==> {
            &&& event(watching(old(q).queue@,k),watching(final(q).queue@,k),Input::Unlock)
            &&& !final(r).contains_key(k) ==> out==Some(old(r)[k].value()) && *final(r)==old(r).remove(k)
        },
{
    let selected=q.unlock(guard);
    let (_,out)=apply_change(Ghost(old(q).queue@),Ghost(q.queue@),Tracked(r),
        Ghost(None),Ghost(None),Tracked(None),None,selected);
    proof {
        if let Some((i,_))=selected {
            assert(old(r).contains_key(i));
            assert(forall|j:u128| #[trigger] old(r).contains_key(j) ==> i<=j);
        }
        assert forall|k:u128| #[trigger] old(r).contains_key(k) implies {
            &&& event(watching(old(q).queue@,k),watching(q.queue@,k),Input::Unlock)
            &&& !r.contains_key(k) ==> out==Some(old(r)[k].value()) && *r==old(r).remove(k)
        } by {oldest(old(q).queue@,q.queue@,selected,k);}
    }
    out
}
}

verus! {
fn cancel_registered<T,W>(q:&mut Protected<T,PPtr<W>>,Tracked(r):Tracked<&mut WakeRights<W>>,
        id:u128,Tracked(token):Tracked<WaitToken>)->(out:(Option<W>,Option<W>))
    requires old(q).inv(),witnesses(old(q).queue@,*old(r)),
        token.id()==old(q).live@.id(),token.key()==id,
    ensures final(q).inv(),same_mutex(old(q),final(q)),witnesses(final(q).queue@,*final(r)),
        final(q).next==old(q).next,final(q).live@@==old(q).live@@.remove(id),
        final(q).owner==old(q).owner,final(q).lease==old(q).lease,
        out.0==value_of(right_at(*old(r),id)),
        if old(r).contains_key(id) {out.1.is_none() && *final(r)==old(r).remove(id)}
        else {
            &&& first_removed(*old(r),*final(r),out.1)
            &&& out.1.is_some()==!old(r).is_empty()
            &&& forall|k:u128| #[trigger] old(r).contains_key(k) ==> {
                &&& event(watching(old(q).queue@,k),watching(final(q).queue@,k),Input::CancelSelected)
                &&& !final(r).contains_key(k) ==> out.1==Some(old(r)[k].value())
                    && *final(r)==old(r).remove(k)
            }
        },
{
    let (removed,forward)=q.cancel(id,Tracked(token));
    let out=apply_change(Ghost(old(q).queue@),Ghost(q.queue@),Tracked(r),
        Ghost(Some(id)),Ghost(None),Tracked(None),removed,forward);
    proof {
        if !old(r).contains_key(id) {
            if let Some((i,_))=forward {
                assert(old(r).contains_key(i));
                assert(forall|j:u128| #[trigger] old(r).contains_key(j) ==> i<=j);
            }
            assert forall|k:u128| #[trigger] old(r).contains_key(k) implies {
                &&& event(watching(old(q).queue@,k),watching(q.queue@,k),Input::CancelSelected)
                &&& !r.contains_key(k) ==> out.1==Some(old(r)[k].value()) && *r==old(r).remove(k)
            } by {oldest(old(q).queue@,q.queue@,forward,k);}
        }
    }
    out
}
}

include!("mutex_history.rs");

include!("mutex_physical.rs");
include!("mutex_inputs.rs");
