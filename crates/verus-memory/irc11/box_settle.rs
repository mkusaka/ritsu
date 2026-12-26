// A shutdown need not schedule the queued jobs. Even if owner pops
// continue sporadically, the only service obligation is to complete
// rights already checked out by an operation.
include!("box_balance.rs");
verus! {
spec fn returned_eventually(r:Run,i:nat)->bool {
    forall|k:u8|k<7 && !pooled(#[trigger] (r.states)(i)[k])
        ==> exists|j:nat|j>=i && #[trigger] (r.dispatch)(j)==Some(k)
}
spec fn decreases_on_work(r:Run,i:nat)->bool {
    match (r.dispatch)(i) {
        None=>(r.states)(i+1)==(r.states)(i),
        Some(_)=>at(r,i+1)+1==at(r,i),
    }
}
proof fn last_change(r:Run,i:nat)->(end:nat)
    requires forall|j:nat| #[trigger] decreases_on_work(r,j),
    ensures end>=i,forall|j:nat|j>=end ==> #[trigger] (r.dispatch)(j).is_none(),
    decreases at(r,i),
{
    if exists|j:nat|j>=i && #[trigger] (r.dispatch)(j).is_some() {
        let j=choose|j:nat|j>=i && #[trigger] (r.dispatch)(j).is_some();
        no_increase(r,i,j);
        assert(decreases_on_work(r,j));
        last_change(r,j+1)
    } else {i}
}
proof fn no_increase(r:Run,i:nat,j:nat)
    requires forall|k:nat| #[trigger] decreases_on_work(r,k),i<=j,
    ensures at(r,j)<=at(r,i),
    decreases j-i,
{
    if i<j {
        assert(decreases_on_work(r,i));
        no_increase(r,i+1,j);
    }
}
spec fn settled<T>(q:&Queue<T>,m:Machine<T>)->bool {
    closing(m) && m.b.layout==layout(q) && balanced(m.bits,spec_u64_from_le_bytes(m.word@))
}
proof fn settle<T>(q:&Queue<T>,r:Run,s:spec_fn(nat)->Machine<T>)->(end:nat)
    requires closing(s(0)),s(0).b.layout==layout(q),
        forall|i:nat| #[trigger] follows(s(i),s(i+1),(r.dispatch)(i)),
        forall|i:nat| #[trigger] (r.states)(i)==s(i).b.ledger.auth@,
        forall|i:nat| #[trigger] returned_eventually(r,i),
    ensures forall|i:nat|i>=end ==> #[trigger] settled(q,s(i)),
{
    assert forall|i:nat| #[trigger] decreases_on_work(r,i) by {
        persistent(r,s,i);
        assert(follows(s(i),s(i+1),(r.dispatch)(i)));
        let a=(r.states)(i);
        let b=(r.states)(i+1);
        assert(closing_action(a,b,(r.dispatch)(i)));
        if let Some(k)=(r.dispatch)(i) {
            account(a,k,b[k]);
            assert(units(a[k])==units(b[k])+1);
        }
    }
    let end=last_change(r,0);
    assert forall|i:nat|i>=end implies #[trigger] settled(q,s(i)) by {
        persistent(r,s,i);
        assert(returned_eventually(r,i));
        let m=s(i);
        let w=spec_u64_from_le_bytes(m.word@);
        assert forall|k:u8|k<7 implies #[trigger] bit(k)(m.bits) || #[trigger] ticket(k)(w) by {
            if !pooled((r.states)(i)[k]) {
                let j=choose|j:nat|j>=i && #[trigger] (r.dispatch)(j)==Some(k);
                assert((r.dispatch)(j).is_none());
            }
            assert(m.b.ledger.central@.dom().contains(k));
            central(&m,k);
        }
    }
    end
}
}
