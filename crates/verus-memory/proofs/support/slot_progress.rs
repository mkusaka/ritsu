verus! {
type Phases=Map<u8,Phase>;
proof fn bounds(m:Phases)
    requires forall|i:u8|i<7 ==> #[trigger] m.dom().contains(i),
    ensures debt(m)<=28,
        (debt(m)==0) == (forall|i:u8|i<7 ==> #[trigger] m[i]==Phase::Free),
{
    if debt(m)==0 {
        assert forall|i:u8| i<7 implies #[trigger] m[i]==Phase::Free by {
            assert(i==0 || i==1 || i==2 || i==3 || i==4 || i==5 || i==6);
        }
    } else {
        if forall|i:u8| i<7 ==> #[trigger] m[i]==Phase::Free {
            assert(m[0]==Phase::Free && m[1]==Phase::Free && m[2]==Phase::Free);
            assert(m[3]==Phase::Free && m[4]==Phase::Free && m[5]==Phase::Free && m[6]==Phase::Free);
        }
    }
}

// Each dispatched slot gets service, including retry on contention.
// An omitted dispatch can represent an idle step or a stale CAS.
// No bound is imposed on the number of intervening stutters.
struct Run {
    states:spec_fn(nat)->Phases,
    dispatch:spec_fn(nat)->Option<u8>,
}
spec fn at(r:Run,i:nat)->nat { debt((r.states)(i)) }
spec fn step(r:Run,i:nat)->bool {
    let action=(r.dispatch)(i);
    &&& forall|k:u8|k<7 ==> #[trigger] (r.states)(i).dom().contains(k)
    &&& shutdown_cut((r.states)(i),(r.states)(i+1))
    &&& match action {
        Some(k) => k<7 && ((r.states)(i)[k]!=Phase::Free ==> at(r,i+1)+1==at(r,i)),
        None=>true,
    }
}
spec fn fair(r:Run,i:nat)->bool {
    forall |k:u8| k<7 && #[trigger] (r.states)(i)[k]!=Phase::Free ==>
        exists|j:nat| j>=i && (#[trigger] (r.dispatch)(j)==Some(k) || (r.states)(j)[k]==Phase::Free)
}
spec fn scheduled(r:Run)->bool {
    &&& forall|i:nat| #[trigger] step(r,i)
    &&& forall|i:nat| #[trigger] fair(r,i)
}

proof fn prefix(r:Run,i:nat,j:nat)
    requires scheduled(r),i<=j,
    ensures at(r,j)<=at(r,i),at(r,j)==at(r,i) ==> (r.states)(i)==(r.states)(j),
    decreases j-i,
{
    if i<j {
        assert(step(r,i));
        prefix(r,i+1,j);
    }
}

proof fn finish(r:Run,i:nat)->(end:nat)
    requires scheduled(r),
    ensures end>=i,at(r,end)==0,
        forall|j:nat|j>=end ==> #[trigger] at(r,j)==0,
    decreases at(r,i),
{
    if at(r,i)==0 {
        assert forall|j:nat|j>=i implies #[trigger] at(r,j)==0 by {prefix(r,i,j);}
        i
    } else {
        assert(step(r,i));
        bounds((r.states)(i));
        let k=choose|k:u8| k<7 && #[trigger] (r.states)(i)[k]!=Phase::Free;
        assert(fair(r,i));
        let j=choose|j:nat| j>=i && (#[trigger] (r.dispatch)(j)==Some(k) || (r.states)(j)[k]==Phase::Free);
        prefix(r,i,j);
        assert(step(r,j));
        assert(at(r,j+1)<at(r,i));
        finish(r,j+1)
    }
}

}
