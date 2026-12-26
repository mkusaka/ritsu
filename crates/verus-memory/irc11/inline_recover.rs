// Retry a private extraction after an interrupted claim or rollback.
// The operation requires both the tag view and the removal frontier.
include!("inline_roundtrip.rs");
verus! {
fn recover_claim<T>(q:&Inline<T>,id:u8,Tracked(s):Tracked<&mut State<T>>,
    Tracked(t):Tracked<Lease>,Tracked(vs):Tracked<&mut ViewSeen>,Ghost(value):Ghost<T>)
    ->(out:Result<T,Tracked<Lease>>)
    requires coherent(q,old(s)),retained(old(s),id,&t,old(vs)@,value),
    ensures out.is_ok(),coherent(q,final(s)),
        match out {
            Ok(x)=>x==value && final(s).table.ledger.auth@[id]==Phase::Free
                && cost(final(s))+2==cost(old(s)),
            Err(r)=>*final(s)==*old(s) && retained(final(s),id,&r@,final(vs)@,value),
        },
{
    let result=consume_slot(q,id,Tracked(&mut *s),Tracked(t),Tracked(&mut *vs));
    proof {
        if result.is_err() {
            ThreadView::contains_trans(vs@,old(vs)@,s.table.seats[id].view);
            ThreadView::contains_trans(vs@,old(vs)@,floor(s,id));
        }
    }
    result
}
}
