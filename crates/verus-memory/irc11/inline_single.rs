// If the entire measured debt belongs to one active seat, no
// additional producer or consumer can be hidden in the snapshot.
include!("inline_recover.rs");
verus! {
proof fn single(m:Map<u8,Phase>,id:u8)
    requires id<7,debt(m)==units(m[id]),
    ensures forall|k:u8|k<7 && k!=id ==> #[trigger] m[k]==Phase::Free,
{
    account(m,id,Phase::Free);
    let b=m.insert(id,Phase::Free);
    assert(debt(b)==0);
    assert forall|k:u8|k<7 && k!=id implies #[trigger] m[k]==Phase::Free by {
        assert(k==0 || k==1 || k==2 || k==3 || k==4 || k==5 || k==6);
        assert(units(b[k])==0);
    }
}

spec fn sole_ticket<T>(s:&State<T>,value:T)->bool {
    cost(s)==3 && exists|id:u8|id<7 && #[trigger] s.table.ledger.auth@[id]==Phase::Published
        && *s.table.seats[id].data.value()==Some(value)
}
proof fn pooled_ticket<T>(q:&Inline<T>,s:&State<T>,value:T)->(id:u8)
    requires coherent(q,s),sole_ticket(s,value),
    ensures id<7,owned(s),*s.table.seats[id].data.value()==Some(value),
        forall|k:u8|k<7 && k!=id ==> (#[trigger] s.table.seats[k].data.value()).is_none(),
{
    let id=choose|id:u8|id<7 && #[trigger] s.table.ledger.auth@[id]==Phase::Published
        && *s.table.seats[id].data.value()==Some(value);
    single(s.table.ledger.auth@,id);
    assert forall|k:u8|k<7 && k!=id implies (#[trigger] s.table.seats[k].data.value()).is_none() by {
        assert(matches(q.slots@,&s.table,k));
    }
    assert forall|k:u8|k<7 implies #[trigger] s.table.ledger.central@.dom().contains(k) by {
        assert(pooled(s.table.ledger.auth@[k]));
    }
    id
}
}
