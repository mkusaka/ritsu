// Physical histories for one enrolled, non-cancelling mutex waiter.
// Delivery is inferred from the live rights, selection from the map.
// A predecessor's reservation is separate from a charged guard.
verus! {
enum Call { Release,Cancel(u128),Observe(u128),Enroll,Resolve,Idle }
type RawLock<T,W>=Protected<T,PPtr<W>>;
struct Physical<T,W> {
    q:RawLock<T,W>,
    r:WakeRights<W>,
    key:u128,
    debt:Option<W>,
    call:Call,
    guard:Option<Held<T>>,
    notify:Option<W>,
}

spec fn coherent<T,W>(s:Physical<T,W>)->bool {
    &&& s.q.inv() && witnesses(s.q.queue@,s.r)
    &&& s.key<s.q.next
    &&& s.r.contains_key(s.key) ==> s.debt.is_none()
}
spec fn observed<T,W>(s:Physical<T,W>,a:Action)->Cut<W>{
    Cut{queue:s.r,key:s.key,delivered:!s.q.live@@.contains_key(s.key),callback:s.debt,last:a}
}
spec fn label<T,W>(s:Physical<T,W>,call:Call)->Action {
    if call==Call::Resolve {Action::Resolved}
    else if !s.q.live@@.contains_key(s.key) {Action::Other}
    else {match call {
        Call::Release=>Action::Unlock,
        Call::Cancel(id) if !s.r.contains_key(id)=>Action::Forward,
        Call::Observe(id) if id==s.key=>Action::Poll,
        _=>Action::Other,
    }}
}

spec fn operation<T,W>(q:&RawLock<T,W>,t:&RawLock<T,W>,r:WakeRights<W>,u:WakeRights<W>,
    key:u128,call:Call,g:Option<Held<T>>,out:Option<W>)->bool {
    &&& q.inv() && t.inv() && same_mutex(q,t)
    &&& witnesses(q.queue@,r) && witnesses(t.queue@,u)
    &&& key<q.next && key<t.next
    &&& match call {
        Call::Resolve|Call::Idle=> q.owner@==t.owner@ && q.live==t.live && q.next==t.next && r==u,
        _ if !q.live@@.contains_key(key)=> !t.live@@.contains_key(key),
        Call::Release=>{
            &&& g.is_some() && g.unwrap().belongs(q) && q.owner@.is_none()
            &&& t.owner@==Some(g.unwrap().owner@)
            &&& t.live==q.live && first_removed(r,u,out)
        },
        Call::Cancel(id)=>{
            &&& id!=key && q.live@@.contains_key(id) && t.live@@==q.live@@.remove(id)
            &&& t.owner@==q.owner@
            &&& if r.contains_key(id) {u==r.remove(id) && out.is_none()} else {first_removed(r,u,out)}
        },
        Call::Observe(id)=>{
            &&& q.live@@.contains_key(id)
            &&& if r.contains_key(id) {
                &&& u.dom()==r.dom() && u.remove(id)==r.remove(id)
                &&& q.live@@.dom()==t.live@@.dom() && t.owner@==q.owner@
                &&& g.is_none()
            } else {
                &&& u==r && t.live@@.dom()==q.live@@.dom().remove(id)
                &&& g.is_some() && g.unwrap().belongs(t)
                &&& Some(g.unwrap().owner@)==q.owner@ && t.owner@.is_none()
            }
        },
        Call::Enroll=>{
            &&& u.contains_key(q.next) && u.remove(q.next)==r
            &&& t.live@@.dom()==q.live@@.dom().insert(q.next)
            &&& t.owner@==q.owner@
        },
    }
}
spec fn physical_step<T,W>()->ActionPred<Physical<T,W>>{
    |s:Physical<T,W>,t:Physical<T,W>| {
        &&& coherent(s) && coherent(t) && s.key==t.key
        &&& operation(&s.q,&t.q,s.r,t.r,s.key,t.call,t.guard,t.notify)
        &&& if t.call==Call::Resolve {s.debt.is_some() && t.notify==s.debt && t.debt.is_none()}
            else if s.r.contains_key(s.key) && !t.r.contains_key(s.key) {t.debt==t.notify}
            else {t.debt==s.debt}
    }
}

proof fn projection<T,W>(s:Physical<T,W>,t:Physical<T,W>)
    requires physical_step()(s,t),
    ensures history()(observed(s,Action::Other),observed(t,label(s,t.call))),
{
    let a=observed(s,Action::Other);
    let b=observed(t,label(s,t.call));
    assert(sound(a) && sound(b));
    if s.q.live@@.contains_key(s.key) {
        if !s.r.contains_key(s.key) {
            selected_owner(s.q.queue@,s.q.live@@.dom(),s.q.next,s.q.value.is_some(),s.q.reserved,s.key);
        }
        match t.call {
            Call::Release=>{
                assert(s.r.contains_key(s.key));
                assert(t.notify.is_some());
                assert(first_removed(s.r,t.r,Some(t.notify.unwrap())));
                assert(b.callback==if b.queue.contains_key(a.key) {None} else {Some(t.notify.unwrap())});
                callback_witness(a,b,t.notify.unwrap());
                assert(history()(a,b));
            },
            Call::Cancel(id)=>{
                if !s.r.contains_key(id) {
                    selected_owner(s.q.queue@,s.q.live@@.dom(),s.q.next,s.q.value.is_some(),s.q.reserved,id);
                    assert(s.r.contains_key(s.key));
                    assert(t.notify.is_some());
                    assert(first_removed(s.r,t.r,Some(t.notify.unwrap())));
                    assert(b.callback==if b.queue.contains_key(a.key) {None} else {Some(t.notify.unwrap())});
                    callback_witness(a,b,t.notify.unwrap());
                }
                assert(history()(a,b));
            },
            Call::Observe(id)=>{
                if s.r.contains_key(id) && id!=s.key && s.r.contains_key(s.key) {
                    assert(t.r.remove(id)[s.key]==s.r.remove(id)[s.key]);
                }
                assert(history()(a,b));
            },
            Call::Enroll=>{
                if s.r.contains_key(s.key) {assert(t.r.remove(s.q.next)[s.key]==s.r[s.key]);}
                assert(history()(a,b));
            },
            _=>{assert(history()(a,b));},
        }
    }
    assert(history()(a,b));
}
}

verus! {
// A predecessor can cancel its reservation or consume it. Only after
// consumption does fairness ask that a guard be dropped.
#[cfg(wrong_predecessor_control)]
spec fn predecessor(call:Call,id:u128,key:u128)->bool {
    call==Call::Observe(key) || call==Call::Cancel(id)
}
#[cfg(not(wrong_predecessor_control))]
spec fn predecessor(call:Call,id:u128,key:u128)->bool {
    call==Call::Observe(id) || call==Call::Cancel(id)
}
spec fn input<T,W>()->ActionPred<Physical<T,W>>{
    |s:Physical<T,W>,t:Physical<T,W>| {
        if !coherent(s) {true}
        else if s.r.contains_key(s.key) {
            if s.q.reserved {
                exists|id:u128| #[trigger] s.q.live@@.contains_key(id) && !s.r.contains_key(id)
                    && predecessor(t.call,id,s.key)
            } else {t.call==Call::Release}
        } else if s.debt.is_some() {t.call==Call::Resolve}
        else {!s.q.live@@.contains_key(s.key) || t.call==Call::Observe(s.key)}
    }
}
spec fn work<T,W>(s:Physical<T,W>)->nat {
    2*obligation(observed(s,Action::Other))+
        if s.r.contains_key(s.key) && s.q.reserved {1nat} else {0nat}
}
proof fn work_step<T,W>(s:Physical<T,W>,t:Physical<T,W>)
    requires physical_step()(s,t),
    ensures work(t)<=work(s),
        input()(s,t) && work(s)>0 ==> work(t)<work(s),
{
    projection(s,t);
    let a=observed(s,Action::Other);
    let b=observed(t,label(s,t.call));
    decreases_on_service(a,b);
    assert(obligation(observed(t,Action::Other))==obligation(b));
    if a.queue.contains_key(a.key) {
        assert(s.q.live@@.contains_key(s.key));
        if t.q.reserved && !s.q.reserved {
            assert(s.q.owner@.is_none() && t.q.owner@.is_some());
            assert(t.call==Call::Release);
            assert(serviced()(a,b));
        }
        if input()(s,t) && s.q.reserved {
            let i=choose|id:u128| #[trigger] s.q.live@@.contains_key(id) && !s.r.contains_key(id)
                    && predecessor(t.call,id,s.key);
            assert(t.call==Call::Observe(i) || t.call==Call::Cancel(i));
            if t.call==Call::Observe(i) {
                assert(t.q.owner@.is_none());
                assert(!t.q.reserved);
            } else {assert(serviced()(a,b));}
        }
    } else if input()(s,t) && work(s)>0 {
        assert(serviced()(a,b));
    }
}

proof fn input_enabled<T,W>(s:Physical<T,W>)
    ensures enabled(input())(s),
{
    if coherent(s) && s.r.contains_key(s.key) && s.q.reserved {
        let i=choose|id:u128| #[trigger] s.q.live@@.dom().contains(id)
            && !s.q.queue@.contains_key(id) && s.q.live@@.dom()==s.q.queue@.dom().insert(id);
        assert(s.q.live@@.contains_key(i));
        assert(input()(s,Physical{call:Call::Cancel(i),..s}));
    } else {
        let call=if s.r.contains_key(s.key) {Call::Release}
            else if s.debt.is_some() {Call::Resolve}
            else {Call::Observe(s.key)};
        assert(input()(s,Physical{call,..s}));
    }
}
}

verus! {
spec fn work_at_most<T,W>(k:nat)->StatePred<Physical<T,W>>{|s:Physical<T,W>|work(s)<=k}
spec fn live_ticket<T,W>()->StatePred<Physical<T,W>>{
    |s:Physical<T,W>|s.q.live@@.contains_key(s.key)
}
spec fn handed_off<T,W>()->StatePred<Physical<T,W>>{
    |s:Physical<T,W>|!s.q.live@@.contains_key(s.key) && s.debt.is_none() && !s.r.contains_key(s.key)
}
proof fn physical_progress<T,W>(model:TempPred<Physical<T,W>>)
    requires model.entails(always(lift_action(physical_step()))),
        forall|r:Role| #[trigger] model.entails(weak_fairness(duty(r))),
    ensures model.entails(lift_state(live_ticket()).leads_to(lift_state(handed_off()))),
{
    let p=|n:nat|lift_state(work_at_most::<T,W>(n));
    assert forall|k:nat| #![trigger p(k)] k>0 implies model.entails(p(k).leads_to(p((k-1) as nat))) by {
        serve_current(model,k);
    }
    leads_to_rank_step_one(model,p);
    let live=lift_state(live_ticket::<T,W>());
    let done=lift_state(handed_off::<T,W>());
    assert(work_at_most::<T,W>(0) =~= handed_off());
    assert forall|k:nat| #[trigger] model.entails(p(k).leads_to(done)) by {
        assert(model.entails(p(k).leads_to(p(0))));
    }
    leads_to_exists_intro(model,p,done);
    assert forall|ex:Execution<Physical<T,W>>| #[trigger] live.satisfied_by(ex) implies
        tla_exists(p).satisfied_by(ex) by { assert(p(work(ex.head())).satisfied_by(ex)); }
    entails_implies_leads_to(model,live,tla_exists(p));
    leads_to_trans(model,live,tla_exists(p),done);
}
}

verus! {
spec fn first_frame<T,W>(q:RawLock<T,W>,r:WakeRights<W>,key:u128)->Physical<T,W>{
    Physical{q,r,key,debt:None,call:Call::Enroll,guard:None,notify:None}
}

#[cfg(clear_withdrawal_debt)]
spec fn resolves(call:Call,key:u128)->bool{
    call==Call::Resolve || call==Call::Cancel(key)
}
#[cfg(not(clear_withdrawal_debt))]
spec fn resolves(call:Call,key:u128)->bool{
    call==Call::Resolve
}

spec fn record<T,W>(s:Physical<T,W>,q:RawLock<T,W>,r:WakeRights<W>,
    call:Call,guard:Option<Held<T>>,notify:Option<W>)->Physical<T,W>{
    let debt=if resolves(call,s.key) {None}
        else if s.r.contains_key(s.key) && !r.contains_key(s.key) {notify}
        else {s.debt};
    Physical{q,r,key:s.key,debt,call,guard,notify}
}

// The replay relation need not assume rank, callback ownership or
// physical_step. The operation postconditions suffice at every frame.
proof fn append_frame<T,W>(s:Physical<T,W>,q:RawLock<T,W>,r:WakeRights<W>,
    call:Call,guard:Option<Held<T>>,notify:Option<W>)
    requires coherent(s),operation(&s.q,&q,s.r,r,s.key,call,guard,notify),
        call==Call::Resolve ==> s.debt.is_some() && s.debt==notify,
    ensures physical_step()(s,record(s,q,r,call,guard,notify)),
{
    if !s.r.contains_key(s.key) && r.contains_key(s.key) {
        assert(s.q.live@@.contains_key(s.key));
        match call {
            Call::Cancel(_)|Call::Release=>{
                if first_removed(s.r,r,notify) && !s.r.is_empty() {
                    let i=choose|i:u128| #[trigger] s.r.contains_key(i) && r==s.r.remove(i)
                        && notify==Some(s.r[i].value())
                        && forall|j:u128| #[trigger] s.r.contains_key(j) ==> i<=j;
                    assert(!s.r.remove(i).contains_key(s.key));
                }
            },
            Call::Enroll=>assert(r.remove(s.q.next).contains_key(s.key)),
            _=>{},
        }
    }
}

proof fn acquired_once<T,W>(s:Physical<T,W>,t:Physical<T,W>)
    requires physical_step()(s,t),
    ensures !s.q.live@@.contains_key(s.key) ==> !t.q.live@@.contains_key(t.key),
        s.q.live@@.contains_key(s.key) && !t.q.live@@.contains_key(t.key) ==> {
            &&& t.call==Call::Observe(s.key)
            &&& t.guard.is_some() && t.guard.unwrap().belongs(&t.q)
            &&& Some(t.guard.unwrap().owner@)==s.q.owner@
            &&& !s.r.contains_key(s.key) && s.q.reserved && t.q.owner@.is_none()
            &&& at_front(s.q.live@@.dom(),Some(s.key))
        },
{
    if s.q.live@@.contains_key(s.key) && !t.q.live@@.contains_key(t.key) {
        assert(t.call==Call::Observe(s.key));
        selected_owner(s.q.queue@,s.q.live@@.dom(),s.q.next,s.q.value.is_some(),s.q.reserved,s.key);
    }
}
}

verus! {
spec fn initial_frame<T,W>()->StatePred<Physical<T,W>>{
    |s:Physical<T,W>|coherent(s) && s.r.contains_key(s.key) && live_ticket()(s)
}
spec fn replay<T,W>()->ActionPred<Physical<T,W>>{
    |s:Physical<T,W>,t:Physical<T,W>| {
        &&& operation(&s.q,&t.q,s.r,t.r,s.key,t.call,t.guard,t.notify)
        &&& t.call==Call::Resolve ==> s.debt.is_some() && t.notify==s.debt
        &&& t==record(s,t.q,t.r,t.call,t.guard,t.notify)
    }
}
proof fn from_enrollment<T,W>(model:TempPred<Physical<T,W>>)
    requires model.entails(lift_state(initial_frame())),
        model.entails(always(lift_action(replay()))),
        forall|r:Role| #[trigger] model.entails(weak_fairness(duty(r))),
    ensures model.entails(always(lift_state(|s:Physical<T,W>|coherent(s)))),
        model.entails(lift_state(live_ticket()).leads_to(always(lift_state(handed_off())))),
{
    let inv=|s:Physical<T,W>|coherent(s);
    let both=|s:Physical<T,W>,t:Physical<T,W>|inv(s) && replay()(s,t);
    assert forall|s:Physical<T,W>,t:Physical<T,W>| coherent(s) && #[trigger] replay()(s,t)
        implies physical_step()(s,t) by {
        append_frame(s,t.q,t.r,t.call,t.guard,t.notify);
    }
    init_invariant(model,initial_frame(),replay(),inv);
    strengthen_next(model,replay(),inv,both);
    let next=lift_action(physical_step::<T,W>());
    always_weaken(model,lift_action(both),next);
    physical_progress(model);
    let done=lift_state(handed_off::<T,W>());
    assert forall|e:Execution<Physical<T,W>>| #[trigger] next.satisfied_by(e)
        implies done.and(next).implies(later(done)).satisfied_by(e) by {
        let s=e.head();
        let t=e.head_next();
        acquired_once(s,t);
        if handed_off()(s) {assert(handed_off()(t));}
    }
    always_weaken(model,next,done.and(next).implies(later(done)));
    leads_to_stable(model,next,lift_state(live_ticket()),done);
}
}

verus! {
// Resolution is recorded after the external adapter returns. Reentrant
// operations can therefore use their own frames before this one.
fn settle_frame<T,W,F,A:Fn(W)->Option<F>,B:Fn(W)->Option<F>>(
    Ghost(s):Ghost<Physical<T,W>>,observer:W,unwinding:bool,guarded:A,ordinary:B)->(out:Option<F>)
    requires coherent(s),s.debt==Some(observer),
        if unwinding {guarded.requires((observer,))} else {ordinary.requires((observer,))},
        unwinding ==> forall|r:Option<F>| #[trigger] guarded.ensures((observer,),r) ==> r.is_none(),
    ensures replay()(s,record(s,s.q,s.r,Call::Resolve,None,Some(observer))),
        if unwinding {out.is_none() && guarded.ensures((observer,),out)}
        else {ordinary.ensures((observer,),out)},
{
    resolve_history(Ghost(observed(s,Action::Other)),observer,unwinding,guarded,ordinary)
}
}

verus! {
// Withdrawal of the target ends the non-cancelling replay. It must
// never fabricate an acquired guard. A previously detached callback
// stays with its dispatcher while the cancelling thread can own a
// separate callback for the next eligible waiter.
fn withdraw_target<T,W>(q:&mut RawLock<T,W>,Tracked(r):Tracked<&mut WakeRights<W>>,
    id:u128,Tracked(token):Tracked<WaitToken>,Ghost(s):Ghost<Physical<T,W>>)
    ->(out:(Option<W>,Option<W>,Ghost<Physical<T,W>>))
    requires coherent(s),s.q==*old(q),s.r==*old(r),id==s.key,
        token.id()==s.q.live@.id(),token.key()==id,
    ensures coherent(out.2@),out.2@==record(s,*final(q),*final(r),Call::Cancel(id),None,out.1),
        s.q.live@@.contains_key(id),final(q).live@@==s.q.live@@.remove(id),
        final(q).next==s.q.next,final(q).owner==s.q.owner,final(q).lease==s.q.lease,
        out.2@.debt==s.debt,out.2@.guard.is_none(),!final(r).contains_key(id),
        late_callback()(out.2@) || handed_off()(out.2@),
        out.0==value_of(right_at(s.r,id)),
        if s.r.contains_key(id) {
            out.0.is_some() && out.1.is_none() && *final(r)==s.r.remove(id) && s.debt.is_none()
        } else {
            &&& out.0.is_none() && first_removed(s.r,*final(r),out.1)
            &&& out.1.is_some()==!s.r.is_empty()
            &&& final(q).reserved==out.1.is_some()
            &&& final(q).live@@.dom()==s.r.dom()
        },
{
    proof {
        token.agree(q.live.borrow());
        if !r.contains_key(id) {
            selected_owner(q.queue@,q.live@@.dom(),q.next,q.value.is_some(),q.reserved,id);
        }
    }
    let (removed,wake)=cancel_registered(q,Tracked(r),id,Tracked(token));
    let ghost t=record(s,*q,*r,Call::Cancel(id),None,wake);
    proof {
        assert(!q.live@@.contains_key(id));
        assert(!q.queue@.contains_key(id));
        assert(!r.contains_key(id));
        if !s.r.contains_key(id) {
            assert(q.live@@.dom() =~= s.r.dom());
            if wake.is_some() {
                let k=choose|k:u128| #[trigger] s.r.contains_key(k) && *r==s.r.remove(k)
                    && wake==Some(s.r[k].value())
                    && forall|j:u128| #[trigger] s.r.contains_key(j) ==> k<=j;
                assert(q.live@@.contains_key(k));
                assert(!q.queue@.contains_key(k));
                selected_owner(q.queue@,q.live@@.dom(),q.next,q.value.is_some(),q.reserved,k);
            } else {
                assert(q.live@@.dom().is_empty());
                if q.reserved {
                    let k=choose|k:u128| #[trigger] q.live@@.dom().contains(k)
                        && !q.queue@.contains_key(k)
                        && q.live@@.dom()==q.queue@.dom().insert(k);
                    assert(false);
                }
            }
        }
        assert(t.debt==s.debt);
        assert(coherent(t));
    }
    (removed,wake,Ghost(t))
}
}

verus! {
// The cancelling thread can be gone while an earlier dispatcher still
// owns its observer. Once the ticket is retired, only that callback
// needs fair service. No later lock owner is required to release.
spec fn late_callback<T,W>()->StatePred<Physical<T,W>>{
    |s:Physical<T,W>|coherent(s) && !s.q.live@@.contains_key(s.key)
        && !s.r.contains_key(s.key) && s.debt.is_some()
}

proof fn after_withdrawal<T,W>(model:TempPred<Physical<T,W>>)
    requires model.entails(always(lift_action(physical_step()))),
        model.entails(weak_fairness(duty(Role::Callback))),
    ensures model.entails(lift_state(late_callback()).leads_to(always(lift_state(handed_off())))),
        model.entails(lift_state(handed_off()).leads_to(always(lift_state(handed_off())))),
{
    let active=late_callback::<T,W>();
    let service=duty::<T,W>(Role::Callback);
    let finish=handed_off::<T,W>();
    let next=physical_step::<T,W>();
    assert forall|s:Physical<T,W>| #[trigger] active(s) implies enabled(service)(s) by {
        let t=Physical{call:Call::Resolve,..s};
        assert(role(s)==Role::Callback);
        assert(service(s,t));
    }
    assert forall|s:Physical<T,W>,t:Physical<T,W>| active(s) && #[trigger] next(s,t)
        implies (active(t) || finish(t)) && (service(s,t) ==> finish(t)) by {
        acquired_once(s,t);
        assert(!t.q.queue@.contains_key(t.key));
        assert(!t.r.contains_key(t.key));
        if service(s,t) {assert(t.call==Call::Resolve);}
    }
    wf1(model,next,service,active,finish);
    let step=lift_action(next);
    let done=lift_state(finish);
    assert forall|e:Execution<Physical<T,W>>| #[trigger] step.satisfied_by(e)
        implies done.and(step).implies(later(done)).satisfied_by(e) by {
        let s=e.head();
        let t=e.head_next();
        acquired_once(s,t);
        if finish(s) {assert(finish(t));}
    }
    always_weaken(model,step,done.and(step).implies(later(done)));
    leads_to_stable(model,step,lift_state(active),done);
    entails_implies_leads_to(model,done,done);
    leads_to_stable(model,step,done,done);
}
}
