// Expose each internal cut of actual payload return to the shutdown
// rank, including rollback of an unpublished initialized pointer.
include!("box_drain_claim.rs");
verus! {
proof fn one_unit<T>(a:Machine<T>,b:Machine<T>,id:u8)
    requires closing(a),follows(a,b,Some(id)),
    ensures closing(b),debt(b.b.ledger.auth@)+1==debt(a.b.ledger.auth@),
{
    let m=a.b.ledger.auth@;
    let n=b.b.ledger.auth@;
    assert(closing_action(m,n,Some(id)));
    account(m,id,n[id]);
    assert(units(m[id])==units(n[id])+1);
}
proof fn returned_progress<T>(a:Machine<T>,b:Machine<T>,id:u8,take:Rmw<*mut T>)
    requires closing(a),released_cell(a,b,id,take),
    ensures closing(b),debt(b.b.ledger.auth@)+2==debt(a.b.ledger.auth@),
{
    let mid=choose|mid:Machine<T>| #[trigger] release_cut(a,b,id,take,mid);
    one_unit(a,mid,id);
    one_unit(mid,b,id);
}
proof fn rollback_progress<T>(a:Machine<T>,b:Machine<T>,id:u8,take:Rmw<*mut T>)
    requires closing(a),exists|m:Machine<T>| #[trigger] rollback_trace(a,b,id,take,m),
    ensures closing(b),debt(b.b.ledger.auth@)+3==debt(a.b.ledger.auth@),
{
    let m=choose|m:Machine<T>| #[trigger] rollback_trace(a,b,id,take,m);
    one_unit(a,m,id);
    returned_progress(m,b,id,take);
}
}
