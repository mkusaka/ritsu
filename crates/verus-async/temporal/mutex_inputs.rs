// Distinguish a later reservation from an earlier reservation even if
// both use equivalent Wakers. A service assumption about one predecessor
// cannot be met by unrelated polls or by a different predecessor.
verus! {
enum Role { Owner,Predecessor(u128),Callback,Recipient }

spec fn holder<T,W>(s:Physical<T,W>)->u128 {
    choose|id:u128| #[trigger] s.q.live@@.contains_key(id) && !s.r.contains_key(id)
}

proof fn identify<T,W>(s:Physical<T,W>)
    requires coherent(s),s.q.reserved,
    ensures s.q.live@@.contains_key(holder(s)),!s.r.contains_key(holder(s)),
        forall|id:u128| #[trigger] s.q.live@@.contains_key(id) && !s.r.contains_key(id) ==> id==holder(s),
{
    let i=choose|id:u128| #[trigger] s.q.live@@.dom().contains(id)
            && !s.q.queue@.contains_key(id) && s.q.live@@.dom()==s.q.queue@.dom().insert(id);
    assert(s.q.live@@.contains_key(i));
    assert(s.q.live@@.contains_key(holder(s)));
    selected_owner(s.q.queue@,s.q.live@@.dom(),s.q.next,s.q.value.is_some(),s.q.reserved,holder(s));
}

spec fn role<T,W>(s:Physical<T,W>)->Role {
    if s.r.contains_key(s.key) {
        if s.q.reserved {Role::Predecessor(holder(s))} else {Role::Owner}
    } else if s.debt.is_some() {Role::Callback}
    else {Role::Recipient}
}

spec fn obligations<T,W>()->role_progress::Duties<Physical<T,W>,Role>{
    role_progress::Duties{next:physical_step(),service:input(),
        role:|s:Physical<T,W>|role(s),rank:|s:Physical<T,W>|work(s)}
}

spec fn duty<T,W>(r:Role)->ActionPred<Physical<T,W>>{
    obligations().duty(r)
}

proof fn continuity<T,W>(s:Physical<T,W>,t:Physical<T,W>)
    requires physical_step()(s,t),!input()(s,t),
    ensures role(s)==role(t),
{
    projection(s,t);
    if s.r.contains_key(s.key) {
        assert(s.q.live@@.contains_key(s.key));
        if s.q.reserved {
            identify(s);
            let id=holder(s);
            assert(s.q.live@@.contains_key(id));
            assert(!predecessor(t.call,id,s.key));
            assert(t.call!=Call::Release);
            if let Call::Cancel(i)=t.call {
                assert(s.q.live@@.contains_key(i));
                assert(s.r.contains_key(i));
            }
            if let Call::Observe(i)=t.call {
                assert(s.q.live@@.contains_key(i));
                assert(s.r.contains_key(i));
            }
            assert(t.q.live@@.contains_key(id) && !t.r.contains_key(id));
            selected_owner(t.q.queue@,t.q.live@@.dom(),t.q.next,t.q.value.is_some(),t.q.reserved,id);
            identify(t);
            assert(holder(t)==id);
        } else {
            assert(s.q.owner@.is_none() && t.q.owner@.is_none());
        }
        assert(t.r.contains_key(s.key));
    }
}
}

use super::role_progress;

verus! {
proof fn serve_current<T,W>(model:TempPred<Physical<T,W>>,k:nat)
    requires k>0,model.entails(always(lift_action(physical_step()))),
        forall|r:Role| #[trigger] model.entails(weak_fairness(duty(r))),
    ensures model.entails(lift_state(work_at_most(k)).leads_to(lift_state(work_at_most((k-1) as nat)))),
{
    let d=obligations::<T,W>();
    assert forall|s:Physical<T,W>| #[trigger] enabled(input())(s) by {input_enabled(s);}
    assert forall|s:Physical<T,W>,t:Physical<T,W>| #[trigger] physical_step()(s,t) implies {
        &&& work(t)<=work(s)
        &&& input()(s,t) && work(s)>0 ==> work(t)<work(s)
        &&& !input()(s,t) ==> role(t)==role(s)
    } by {
        work_step(s,t);
        if !input()(s,t) {continuity(s,t);}
    }
    assert forall|r:Role| #[trigger] model.entails(weak_fairness(d.duty(r))) by {
        assert(model.entails(weak_fairness(duty(r))));
    }
    d.serve_current(model,k);
    assert(d.below(k) =~= work_at_most(k));
    assert(d.below((k-1) as nat) =~= work_at_most((k-1) as nat));
}
}

// A target can disappear between any two ordinary inputs, including
// selection and resolution. The outstanding dispatcher keeps its debt.
verus! {
spec fn retire<T,W>()->ActionPred<Physical<T,W>>{
    |s:Physical<T,W>,t:Physical<T,W>| {
        &&& s.q.live@@.contains_key(s.key)
        &&& coherent(t) && t.key==s.key && t.call==Call::Cancel(s.key)
        &&& !t.q.live@@.contains_key(s.key) && !t.r.contains_key(s.key)
        &&& t.debt==s.debt && t.guard.is_none()
    }
}

fn retire_current<T,W>(q:&mut RawLock<T,W>,Tracked(r):Tracked<&mut WakeRights<W>>,
    id:u128,Tracked(token):Tracked<WaitToken>,Ghost(s):Ghost<Physical<T,W>>)
    ->(out:(Option<W>,Option<W>,Ghost<Physical<T,W>>))
    requires coherent(s),s.q==*old(q),s.r==*old(r),id==s.key,
        token.id()==s.q.live@.id(),token.key()==id,
    ensures retire()(s,out.2@),out.2@.q==*final(q),out.2@.r==*final(r),
        out.2@.notify==out.1,out.0==value_of(right_at(s.r,id)),
{
    withdraw_target(q,Tracked(r),id,Tracked(token),Ghost(s))
}

proof fn interruptible_service<T,W>(model:TempPred<Physical<T,W>>)
    requires model.entails(lift_state(initial_frame())),
        model.entails(always(lift_action(|s:Physical<T,W>,t:Physical<T,W>|
            replay()(s,t) || retire()(s,t)))),
        forall|r:Role| #[trigger] model.entails(weak_fairness(duty(r))),
    ensures model.entails(always(lift_state(|s:Physical<T,W>|coherent(s)))),
        model.entails(lift_state(live_ticket()).leads_to(always(lift_state(handed_off())))),
{
    let inv=|s:Physical<T,W>|coherent(s);
    let step=|s:Physical<T,W>,t:Physical<T,W>|replay()(s,t) || retire()(s,t);
    let next=|s:Physical<T,W>,t:Physical<T,W>|inv(s) && step(s,t);
    let d=role_progress::Duties{next,..obligations::<T,W>()};
    assert forall|s:Physical<T,W>,t:Physical<T,W>| inv(s) && #[trigger] replay()(s,t)
        implies physical_step()(s,t) by {
        append_frame(s,t.q,t.r,t.call,t.guard,t.notify);
    }
    assert forall|s:Physical<T,W>,t:Physical<T,W>| inv(s) && #[trigger] step(s,t)
        implies inv(t) by {
        if replay()(s,t) {assert(physical_step()(s,t));}
    }
    init_invariant(model,initial_frame(),step,inv);
    strengthen_next(model,step,inv,next);
    assert forall|s:Physical<T,W>| #[trigger] enabled(input())(s) by {input_enabled(s);}
    assert forall|s:Physical<T,W>,t:Physical<T,W>| #[trigger] next(s,t) implies {
        &&& work(t)<=work(s)
        &&& input()(s,t) && work(s)>0 ==> work(t)<work(s)
        &&& !input()(s,t) && work(t)==work(s) ==> role(t)==role(s)
    } by {
        if retire()(s,t) {
            assert(work(t)==if s.debt.is_some() {2nat} else {0nat});
            assert(work(t)<work(s));
        } else {
            assert(replay()(s,t));
            assert(physical_step()(s,t));
            work_step(s,t);
            if !input()(s,t) {continuity(s,t);}
        }
    }
    assert(d.valid());
    assert forall|r:Role| #[trigger] model.entails(weak_fairness(d.duty(r))) by {
        assert(d.duty(r) =~= duty::<T,W>(r));
        assert(model.entails(weak_fairness(duty::<T,W>(r))));
    }
    let finish=handed_off::<T,W>();
    assert forall|s:Physical<T,W>,t:Physical<T,W>| #[trigger] next(s,t) implies
        (finish(s)==(work(s)==0)) && (finish(t)==(work(t)==0)) by {}
    d.settle(model,live_ticket(),finish);
}
}
