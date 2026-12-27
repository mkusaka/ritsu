// A closed mask prevents new reservations. Both multi-step API calls
// and single phase changes satisfy progress. Failed CAS attempts and
// redundant closes may continue without modifying any payload.
include!("inline_refuse.rs");
verus! {
spec fn suffix<T>(q:&Inline<T>,s:spec_fn(nat)->State<T>)->bool {
    &&& fully_sealed(&s(0))
    &&& forall|i:nat| #[trigger] coherent(q,&s(i))
    &&& forall|i:nat| #[trigger] progress(&s(i),&s(i+1))
}
spec fn serves_private<T>(s:spec_fn(nat)->State<T>,i:nat)->bool {
    forall|k:u8|k<7 && !pooled(#[trigger] s(i).table.ledger.auth@[k])
        ==> exists|j:nat|j>=i && #[trigger] s(j).table.ledger.auth@[k]!=s(j+1).table.ledger.auth@[k]
}
spec fn owned<T>(s:&State<T>)->bool {
    forall|k:u8|k<7 ==> #[trigger] s.table.ledger.central@.dom().contains(k)
}
proof fn forward<T>(q:&Inline<T>,s:spec_fn(nat)->State<T>,i:nat,j:nat)
    requires suffix(q,s),i<=j,fully_sealed(&s(i)),
    ensures fully_sealed(&s(j)),cost(&s(j))<=cost(&s(i)),
        cost(&s(j))==cost(&s(i)) ==> stationary(&s(i),&s(j)),
    decreases j-i,
{
    if i<j {
        assert(progress(&s(i),&s(i+1)));
        forward(q,s,i+1,j);
    }
}
proof fn stable_table<T>(q:&Inline<T>,s:spec_fn(nat)->State<T>,i:nat)->(end:nat)
    requires suffix(q,s),fully_sealed(&s(i)),
    ensures end>=i,forall|j:nat|j>=end ==> #[trigger] s(j).table==s(end).table,
    decreases cost(&s(i)),
{
    if exists|j:nat|j>=i && #[trigger] s(j).table!=s(i).table {
        let j=choose|j:nat|j>=i && #[trigger] s(j).table!=s(i).table;
        forward(q,s,i,j);
        stable_table(q,s,j)
    } else {i}
}
proof fn suffix_at<T>(q:&Inline<T>,s:spec_fn(nat)->State<T>,i:nat)
    requires suffix(q,s),
    ensures fully_sealed(&s(0)),coherent(q,&s(i)),
{}
proof fn recover<T>(q:&Inline<T>,s:spec_fn(nat)->State<T>)->(end:nat)
    requires suffix(q,s),forall|i:nat| #[trigger] serves_private(s,i),
    ensures owned(&s(end)),forall|j:nat|j>=end ==> #[trigger] s(j).table==s(end).table,
{
    // The progress clause of suffix mentions the next state. Keep it opaque.
    hide(suffix);
    suffix_at(q,s,0);
    let end=stable_table(q,s,0);
    suffix_at(q,s,end);
    assert(serves_private(s,end));
    assert forall|k:u8|k<7 implies #[trigger] s(end).table.ledger.central@.dom().contains(k) by {
        if !pooled(s(end).table.ledger.auth@[k]) {
            let j=choose|j:nat|j>=end && #[trigger] s(j).table.ledger.auth@[k]!=s(j+1).table.ledger.auth@[k];
            assert(s(j).table==s(end).table && s(j+1).table==s(end).table);
        }
    }
    end
}
}
