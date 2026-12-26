// The target was enrolled by an actual pending poll. Its callback can
// still be detached when a spurious repoll has delivered the guard.
// Keep this obligation separate from both registration and delivery.
verus! {
enum Action { Unlock,Forward,Poll,Resolved,Other }
struct Cut<W> {
    queue:WakeRights<W>,
    key:u128,
    callback:Option<W>,
    delivered:bool,
    last:Action,
}

spec fn sound<W>(s:Cut<W>)->bool {
    s.queue.contains_key(s.key) ==> !s.delivered && s.callback.is_none()
}
spec fn first_removed<W>(before:WakeRights<W>,after:WakeRights<W>,out:Option<W>)->bool {
    if before.is_empty() {out.is_none() && after==before}
    else {
        exists|i:u128| #[trigger] before.contains_key(i) && after==before.remove(i)
            && out==Some(before[i].value())
            && forall|j:u128| #[trigger] before.contains_key(j) ==> i<=j
    }
}

spec fn history<W>()->ActionPred<Cut<W>>{
    |s:Cut<W>,t:Cut<W>| {
        &&& s.key==t.key && sound(s) && sound(t)
        &&& match t.last {
            Action::Unlock|Action::Forward=>{
                &&& s.queue.contains_key(s.key)
                &&& !t.delivered
                &&& exists|w:W| #[trigger] first_removed(s.queue,t.queue,Some(w))
                    && t.callback==if t.queue.contains_key(s.key) {None} else {Some(w)}
            },
            Action::Poll=>{
                &&& !s.delivered && t.callback==s.callback
                &&& t.queue.dom()==s.queue.dom() && t.queue.remove(s.key)==s.queue.remove(s.key)
                &&& t.delivered==!s.queue.contains_key(s.key)
            },
            Action::Resolved=>{
                &&& s.callback.is_some() && t.callback.is_none()
                &&& s.delivered==t.delivered && s.queue==t.queue
            },
            Action::Other=>{
                &&& s.delivered==t.delivered && t.callback==s.callback
                &&& !s.delivered ==> {
                    &&& t.queue.contains_key(s.key)==s.queue.contains_key(s.key)
                    &&& s.queue.contains_key(s.key) ==> t.queue[s.key]==s.queue[s.key]
                    &&& forall|i:u128| #[trigger] t.queue.contains_key(i)
                        && !s.queue.contains_key(i) ==> s.key<i
                }
            },
        }
    }
}

spec fn obligation<W>(s:Cut<W>)->nat {
    if s.queue.contains_key(s.key) {ahead(s.queue,s.key).len()+3}
    else {(if s.delivered {0nat}else{1nat})+(if s.callback.is_some() {1nat}else{0nat})}
}
#[cfg(queued_repoll_control)]
spec fn release_service(last:Action)->bool { last==Action::Poll || last==Action::Forward }
#[cfg(not(queued_repoll_control))]
spec fn release_service(last:Action)->bool { last==Action::Unlock || last==Action::Forward }

spec fn serviced<W>()->ActionPred<Cut<W>>{
    |s:Cut<W>,t:Cut<W>| {
        if s.queue.contains_key(s.key) {release_service(t.last)}
        else if s.callback.is_some() {t.last==Action::Resolved}
        else {s.delivered || t.last==Action::Poll}
    }
}
spec fn within<W>(n:nat)->StatePred<Cut<W>>{|s:Cut<W>|obligation(s)<=n}
spec fn complete_cut<W>()->StatePred<Cut<W>>{|s:Cut<W>|s.delivered && s.callback.is_none()
    && !s.queue.contains_key(s.key)}

proof fn handoff_decreases<W>(s:Cut<W>,t:Cut<W>,w:W)
    requires sound(s),sound(t),s.key==t.key,s.queue.contains_key(s.key),!t.delivered,
        first_removed(s.queue,t.queue,Some(w)),
        t.callback==if t.queue.contains_key(s.key) {None} else {Some(w)},
    ensures obligation(t)<obligation(s),
        !t.queue.contains_key(s.key) ==> t.callback==Some(s.queue[s.key].value()),
{
    let i=choose|i:u128| #[trigger] s.queue.contains_key(i) && t.queue==s.queue.remove(i)
        && Some(w)==Some(s.queue[i].value())
        && forall|j:u128| #[trigger] s.queue.contains_key(j) ==> i<=j;
    assert(i<=s.key);
    if i!=s.key {rank_after_removal(s.queue,i,s.key);}
}

proof fn decreases_on_service<W>(s:Cut<W>,t:Cut<W>)
    requires history()(s,t),
    ensures obligation(t)<=obligation(s),
        serviced()(s,t) && obligation(s)>0 ==> obligation(t)<obligation(s),
        s.queue.contains_key(s.key) && !t.queue.contains_key(t.key) ==>
            t.callback==Some(s.queue[s.key].value()),
{
    match t.last {
        Action::Unlock|Action::Forward=>{
            let w=choose|w:W| #[trigger] first_removed(s.queue,t.queue,Some(w))
                    && t.callback==if t.queue.contains_key(s.key) {None} else {Some(w)};
            handoff_decreases(s,t,w);
        },
        Action::Other=>{
            if !s.delivered {
                assert(ahead(t.queue,s.key).subset_of(ahead(s.queue,s.key)));
                vstd::set_lib::lemma_len_subset(ahead(t.queue,s.key),ahead(s.queue,s.key));
            }
        },
        Action::Poll=>{
            assert(ahead(t.queue,s.key) =~= ahead(s.queue,s.key));
        },
        Action::Resolved=>{},
    }
}
}

verus! {
// Fairness only names operations. In particular, polling a queued
// target cannot discharge an unlock or a callback obligation.
proof fn delivered_and_retired<W>(model:TempPred<Cut<W>>,bound:nat)
    requires model.entails(always(lift_action(history()))),
        model.entails(weak_fairness(serviced())),
    ensures model.entails(lift_state(within(bound)).leads_to(lift_state(complete_cut()))),
{
    assert forall|s:Cut<W>,t:Cut<W>| #[trigger] history()(s,t) implies
        obligation(t)<=obligation(s) && (serviced()(s,t) && obligation(s)>0 ==> obligation(t)<obligation(s))
        by {decreases_on_service(s,t);}
    let p=|k:nat|lift_state(within::<W>(k));
    assert forall|k:nat| #![trigger p(k)] k>0 implies model.entails(p(k).leads_to(p((k-1) as nat))) by {
        assert forall|s:Cut<W>| #[trigger] within(k)(s) implies enabled(serviced())(s) by {
            let last=if s.queue.contains_key(s.key) {Action::Forward}
                else if s.callback.is_some() {Action::Resolved}
                else if s.delivered {Action::Other} else {Action::Poll};
            assert(serviced()(s,Cut{last,..s}));
        }
        wf1(model,history(),serviced(),within(k),within((k-1) as nat));
    }
    leads_to_rank_step_one(model,p);
    assert(within::<W>(0) =~= complete_cut());
    assert(model.entails(p(bound).leads_to(p(0))));
}
}

verus! {
spec fn start_cut<W>(r:WakeRights<W>,key:u128)->Cut<W>{
    Cut{queue:r,key,callback:None,delivered:false,last:Action::Other}
}
spec fn current_cut<T,W>(q:&Protected<T,PPtr<W>>,r:WakeRights<W>,s:Cut<W>,h:WaitToken)->bool{
    &&& q.inv() && witnesses(q.queue@,r)
    &&& q.live@.id()==h.id() && h.key()==s.key
    &&& sound(s) && !s.delivered && s.queue==r
}
spec fn after_offer<W>(s:Cut<W>,r:WakeRights<W>,out:Option<W>,action:Action)->Cut<W>{
    Cut{queue:r,key:s.key,callback:if r.contains_key(s.key) {None}else{out},delivered:false,last:action}
}
spec fn peer_change<W>(s:Cut<W>,r:WakeRights<W>)->Cut<W>{
    Cut{queue:r,last:Action::Other,..s}
}

fn enroll_history<T,W>(q:&mut Protected<T,PPtr<W>>,Tracked(r):Tracked<&mut WakeRights<W>>,
    wake:W)->(out:(u128,Tracked<WaitToken>))
    requires old(q).inv(),witnesses(old(q).queue@,*old(r)),old(q).next<u128::MAX,
        old(q).value.is_none() || old(q).reserved,
    ensures initial_frame()(first_frame(*final(q),*final(r),out.0)),
        current_cut(final(q),*final(r),start_cut(*final(r),out.0),out.1@),
        same_mutex(old(q),final(q)),final(q).live@@.dom()==old(q).live@@.dom().insert(out.0),
        final(r).dom()==old(r).dom().insert(out.0),
        out.0==old(q).next,final(r).contains_key(out.0),final(r)[out.0].value()==wake,
        obligation(start_cut(*final(r),out.0))==old(r).dom().len()+3,
{
    let mut id=None;
    let (guard,Tracked(h),old_wake)=poll_registered(q,Tracked(r),&mut id,Tracked(None),wake);
    assert(guard.is_none());
    assert(old_wake.is_none());
    assert forall|i:u128| #[trigger] old(r).contains_key(i) implies i<old(q).next by {
        assert(old(q).live@@.dom().contains(i));
    }
    assert(ahead(*r,id.unwrap()) =~= old(r).dom());
    (id.unwrap(),Tracked(h.tracked_unwrap()))
}

fn repoll_history<T,W>(q:&mut Protected<T,PPtr<W>>,Tracked(r):Tracked<&mut WakeRights<W>>,
    Ghost(s):Ghost<Cut<W>>,id:u128,Tracked(target):Tracked<WaitToken>,wake:W)
    ->(out:(Option<Held<T>>,Tracked<Option<WaitToken>>,Option<W>))
    requires current_cut(old(q),*old(r),s,target),id==s.key,
    ensures operation(old(q),final(q),*old(r),*final(r),s.key,Call::Observe(id),out.0,None),
        final(q).inv(),same_mutex(old(q),final(q)),witnesses(final(q).queue@,*final(r)),
        ({
            let t=Cut{queue:*final(r),last:Action::Poll,delivered:out.0.is_some(),..s};
            &&& final(q).live@@.dom()==if t.delivered {old(q).live@@.dom().remove(id)} else {old(q).live@@.dom()}
            &&& history()(s,t)
            &&& if let Some(g)=out.0 {
                &&& g.belongs(final(q)) && Some(g.owner@)==old(q).owner@
                &&& at_front(old(q).live@@.dom(),Some(id))
                &&& out.1@.is_none() && out.2==Some(wake)
            } else {
                &&& out.1@.is_some() && current_cut(final(q),*final(r),t,out.1@.unwrap())
                &&& final(r)[id].value()==wake && out.2==Some(old(r)[id].value())
            }
        }),
{
    proof {target.agree(q.live.borrow());}
    let mut ticket=Some(id);
    let out=poll_registered(q,Tracked(r),&mut ticket,Tracked(Some(target)),wake);
    assert(r.dom() =~= old(r).dom());
    if out.0.is_none() { assert(q.live@@.dom() =~= old(q).live@@.dom()); }
    out
}

proof fn callback_witness<W>(a:Cut<W>,b:Cut<W>,w:W)
    requires first_removed(a.queue,b.queue,Some(w)),
        b.callback==if b.queue.contains_key(a.key) {None} else {Some(w)},
    ensures exists|x:W| #[trigger] first_removed(a.queue,b.queue,Some(x))
        && b.callback==if b.queue.contains_key(a.key) {None} else {Some(x)},
{}

fn unlock_history<T,W>(q:&mut Protected<T,PPtr<W>>,Tracked(r):Tracked<&mut WakeRights<W>>,
    Ghost(s):Ghost<Cut<W>>,guard:Held<T>,Tracked(target):Tracked<&WaitToken>)->(out:Option<W>)
    requires current_cut(old(q),*old(r),s,*target),guard.belongs(old(q)),
    ensures operation(old(q),final(q),*old(r),*final(r),s.key,Call::Release,Some(guard),out),
        final(q).owner@==Some(guard.owner@),out.is_some(),final(q).live==old(q).live,
        current_cut(final(q),*final(r),after_offer(s,*final(r),out,Action::Unlock),*target),
        history()(s,after_offer(s,*final(r),out,Action::Unlock)),
{
    proof {
        target.agree(q.live.borrow());
        guard.lease.borrow().agree(q.lease.borrow());
        present(q,target);
        assert(r.contains_key(s.key));
    }
    let out=unlock_registered(q,Tracked(r),guard);
    assert(first_removed(s.queue,*r,Some(out.unwrap())));
    let ghost t=after_offer(s,*r,out,Action::Unlock);
    assert(t.callback==if t.queue.contains_key(s.key) {None} else {Some(out.unwrap())});
    proof {callback_witness(s,t,out.unwrap());}
    out
}

fn cancel_peer_history<T,W>(q:&mut Protected<T,PPtr<W>>,Tracked(r):Tracked<&mut WakeRights<W>>,
    Ghost(s):Ghost<Cut<W>>,id:u128,Tracked(peer):Tracked<WaitToken>,Tracked(target):Tracked<&WaitToken>)
    ->(out:(Option<W>,Option<W>))
    requires current_cut(old(q),*old(r),s,*target),peer.id()==target.id(),peer.key()==id,
    ensures operation(old(q),final(q),*old(r),*final(r),s.key,Call::Cancel(id),None,out.1),
        ({
        let t=if s.queue.contains_key(id) {peer_change(s,*final(r))}
              else {after_offer(s,*final(r),out.1,Action::Forward)};
        &&& current_cut(final(q),*final(r),t,*target)
        &&& history()(s,t)
        &&& out.0==value_of(right_at(s.queue,id))
        &&& out.1.is_some()==!s.queue.contains_key(id)
    }),
{
    let tracked mut h=peer;
    proof {
        target.agree(q.live.borrow());
        h.agree(q.live.borrow());
        unique_pending(&mut h,target);
        if !r.contains_key(id) {
            selected_owner(q.queue@,q.live@@.dom(),q.next,q.value.is_some(),q.reserved,id);
            assert(r.contains_key(s.key));
        }
    }
    let out=cancel_registered(q,Tracked(r),id,Tracked(h));
    if out.1.is_some() {assert(first_removed(s.queue,*r,Some(out.1.unwrap())));}
    out
}
}

verus! {
fn poll_peer_history<T,W>(q:&mut Protected<T,PPtr<W>>,Tracked(r):Tracked<&mut WakeRights<W>>,
    Ghost(s):Ghost<Cut<W>>,ticket:&mut Option<u128>,Tracked(h):Tracked<Option<WaitToken>>,
    wake:W,Tracked(target):Tracked<&WaitToken>)->(out:(Option<Held<T>>,Tracked<Option<WaitToken>>,Option<W>))
    requires current_cut(old(q),*old(r),s,*target),
        ticket_owner(&old(q).live@,*old(ticket),h),old(ticket).is_some() || old(q).next<u128::MAX,
    ensures operation(old(q),final(q),*old(r),*final(r),s.key,
            if let Some(id)=*old(ticket) {Call::Observe(id)} else {Call::Enroll},out.0,None),
        current_cut(final(q),*final(r),peer_change(s,*final(r)),*target),
        history()(s,peer_change(s,*final(r))),
        ticket_owner(&final(q).live@,*final(ticket),out.1@),
        out.0.is_some() ==> out.0.unwrap().belongs(final(q)),
{
    let tracked mut peer=h;
    proof {
        target.agree(q.live.borrow());
        assert(s.key<q.next);
        if peer.is_some() {
            let tracked mut right=peer.tracked_unwrap();
            unique_pending(&mut right,target);
            peer=Some(right);
        }
        assert(*ticket!=Some(s.key));
    }
    let out=poll_registered(q,Tracked(r),ticket,Tracked(peer),wake);
    proof {if let Some(_)=*old(ticket) {
        if out.0.is_none() {assert(q.live@@.dom() =~= old(q).live@@.dom());}
    } else {
        assert(out.0.is_none());
        assert(!old(r).contains_key(old(q).next));
        assert(*old(r) =~= old(r).remove(old(q).next));
    }}
    if out.0.is_none() {
        let k=ticket.unwrap();
        assert(k!=s.key);
        proof {if r.contains_key(s.key) {
            assert(r.remove(k)[s.key]==old(r).remove(k)[s.key]);
        }}
    }
    out
}

fn try_peer_history<T,W>(q:&mut Protected<T,PPtr<W>>,Tracked(r):Tracked<&WakeRights<W>>,
    Ghost(s):Ghost<Cut<W>>,Tracked(target):Tracked<&WaitToken>)->(out:Option<Held<T>>)
    requires current_cut(old(q),*r,s,*target),
    ensures operation(old(q),final(q),*r,*r,s.key,Call::Idle,None,None),
        out.is_none(),current_cut(final(q),*r,peer_change(s,*r),*target),
        history()(s,peer_change(s,*r)),
{
    proof {target.agree(q.live.borrow());}
    q.try_lock()
}

spec fn resolved<W>(s:Cut<W>)->Cut<W>{
    Cut{last:Action::Resolved,callback:None,..s}
}
}

include!("../../ritsu/src/primitives/finish_steps.rs");
include!("../../ritsu/proofs/shared/finish.rs");
finish_steps!(check_finish);

verus! {
// The external adapter models a normal return or caught unwind. The
// registered observer has left the queue. Completing its detached
// callback cannot remove a new registration or spend another guard.
fn resolve_history<W,F,A:Fn(W)->Option<F>,B:Fn(W)->Option<F>>(
    Ghost(s):Ghost<Cut<W>>,observer:W,unwinding:bool,guarded:A,ordinary:B)->(out:Option<F>)
    requires sound(s),s.callback==Some(observer),
        if unwinding {guarded.requires((observer,))} else {ordinary.requires((observer,))},
        unwinding ==> forall|r:Option<F>| #[trigger] guarded.ensures((observer,),r) ==> r.is_none(),
    ensures history()(s,resolved(s)),s.delivered ==> complete_cut()(resolved(s)),
        if unwinding {out.is_none() && guarded.ensures((observer,),out)}
        else {ordinary.ensures((observer,),out)},
{
    finish_one(observer,unwinding,guarded,ordinary)
}
}

verus! {
// Both interleavings start with a real acquired guard. A refresh
// replaces the observer, then the guard drop selects the same target.
// The first callback may still be running when the next poll succeeds.
fn one_handoff<T,W,F,B:Fn(W)->Option<F>>(value:T,stale:W,fresh:W,recheck:W,
    poll_first:bool,ordinary:B)->(out:(T,W,W,Option<F>))
    requires ordinary.requires((fresh,)),
    ensures out.0==value,out.1==stale,out.2==recheck,ordinary.ensures((fresh,),out.3),
{
    let mut q=Protected::<T,PPtr<W>>::new(value);
    let tracked mut r=Map::<u128,PointsTo<W>>::tracked_empty();
    assert(q.queue@.dom() =~= Set::empty());
    assert(!q.reserved);
    let guard=q.try_lock().unwrap();
    let (id,Tracked(target))=enroll_history(&mut q,Tracked(&mut r),stale);
    let ghost initial=start_cut(r,id);
    let ghost start=first_frame(q,r,id);
    let mut ticket=Some(id);
    let (miss,Tracked(same))=claim_history(&mut q,Tracked(&r),Ghost(initial),&mut ticket,Tracked(target));
    assert(miss.is_none());
    let ghost probed=record(start,q,r,Call::Observe(id),miss,None);
    proof {append_frame(start,q,r,Call::Observe(id),miss,None);}
    let tracked target=same.tracked_unwrap();
    let (pending,Tracked(h),previous)=repoll_history(&mut q,Tracked(&mut r),Ghost(initial),
        id,Tracked(target),fresh);
    assert(pending.is_none());
    let ghost waiting=Cut{queue:r,last:Action::Poll,..initial};
    let ghost refreshed=record(probed,q,r,Call::Observe(id),pending,None);
    proof {append_frame(probed,q,r,Call::Observe(id),pending,None);}
    let tracked h=h.tracked_unwrap();
    let wake=unlock_history(&mut q,Tracked(&mut r),Ghost(waiting),guard,Tracked(&h));
    let ghost selected=after_offer(waiting,r,wake,Action::Unlock);
    let ghost offer=record(refreshed,q,r,Call::Release,Some(guard),wake);
    proof {
        append_frame(refreshed,q,r,Call::Release,Some(guard),wake);
        work_step(refreshed,offer);
        decreases_on_service(waiting,selected);
    }
    assert(obligation(initial)==3 && obligation(waiting)==3);
    assert(!r.contains_key(id));
    assert(selected.callback==Some(fresh) && wake==Some(fresh));
    let guarded=|_w:W| None::<F>;
    let mut ticket=Some(id);
    let (result,unused,fault)=if poll_first {
        let (g,_)=claim_history(&mut q,Tracked(&r),Ghost(selected),&mut ticket,Tracked(h));
        assert(g.is_some());
        let ghost delivered=Cut{queue:r,last:Action::Poll,delivered:true,..selected};
        let ghost owned=record(offer,q,r,Call::Observe(id),g,None);
        proof {
            append_frame(offer,q,r,Call::Observe(id),g,None);
            acquired_once(offer,owned);
        }
        let fault=settle_frame::<T,W,F,_,B>(Ghost(owned),wake.unwrap(),false,guarded,ordinary);
        assert(handed_off()(record(owned,q,r,Call::Resolve,None,wake)));
        assert(complete_cut()(resolved(delivered)));
        (g.unwrap(),recheck,fault)
    } else {
        let fault=settle_frame::<T,W,F,_,B>(Ghost(offer),wake.unwrap(),false,guarded,ordinary);
        let ghost settled=record(offer,q,r,Call::Resolve,None,wake);
        proof {append_frame(offer,q,r,Call::Resolve,None,wake);}
        let (g,_)=claim_history(&mut q,Tracked(&r),Ghost(resolved(selected)),&mut ticket,Tracked(h));
        assert(g.is_some());
        let ghost owned=record(settled,q,r,Call::Observe(id),g,None);
        proof {
            append_frame(settled,q,r,Call::Observe(id),g,None);
            acquired_once(settled,owned);
        }
        assert(handed_off()(owned));
        assert(complete_cut()(Cut{queue:r,last:Action::Poll,delivered:true,..resolved(selected)}));
        (g.unwrap(),recheck,fault)
    };
    let _=unlock_registered(&mut q,Tracked(&mut r),result);
    assert(r.is_empty() && q.live@@.is_empty());
    (q.into_inner(),previous.unwrap(),unused,fault)
}
}

verus! {
// A repoll first probes under the state lock before cloning a Waker.
// A miss keeps both the ticket and the exact observer. A hit transfers
// the protected value without waiting for the detached callback.
fn claim_history<T,W>(q:&mut Protected<T,PPtr<W>>,Tracked(r):Tracked<&WakeRights<W>>,
    Ghost(s):Ghost<Cut<W>>,ticket:&mut Option<u128>,Tracked(target):Tracked<WaitToken>)
    ->(out:(Option<Held<T>>,Tracked<Option<WaitToken>>))
    requires current_cut(old(q),*r,s,target),*old(ticket)==Some(s.key),
    ensures operation(old(q),final(q),*r,*r,s.key,Call::Observe(s.key),out.0,None),
        final(q).inv(),same_mutex(old(q),final(q)),witnesses(final(q).queue@,*r),
        ticket_owner(&final(q).live@,*final(ticket),out.1@),
        out.0.is_some()==!r.contains_key(s.key),
        if let Some(g)=out.0 {
            &&& g.belongs(final(q)) && Some(g.owner@)==old(q).owner@
            &&& final(q).live@@.dom()==old(q).live@@.dom().remove(s.key)
            &&& final(ticket).is_none() && out.1@.is_none()
            &&& at_front(old(q).live@@.dom(),Some(s.key))
            &&& history()(s,Cut{last:Action::Poll,delivered:true,..s})
        } else {
            &&& out.1@==Some(target) && *final(ticket)==*old(ticket)
            &&& final(q).owner@==old(q).owner@ && final(q).live@@==old(q).live@@
            &&& current_cut(final(q),*r,s,target)
            &&& history()(s,Cut{last:Action::Other,..s})
        },
{
    proof {
        target.agree(q.live.borrow());
        if !r.contains_key(s.key) {
            selected_owner(q.queue@,q.live@@.dom(),q.next,q.value.is_some(),q.reserved,s.key);
        }
    }
    let (value,prior)=claim_mutex(&mut q.value,&mut q.reserved,&q.queue,ticket);
    assert(prior.is_some()==r.contains_key(s.key));
    if let Some(p)=prior { assert(*p==r[s.key].pptr()); }
    let tracked token=if value.is_some() {
        q.live.borrow_mut().delete_points_to(target);
        None
    } else {Some(target)};
    let held=transfer_guard(value,Tracked(q.owner.borrow_mut()),Tracked(q.lease.borrow_mut()));
    (held,Tracked(token))
}
}
