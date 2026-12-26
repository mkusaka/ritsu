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
