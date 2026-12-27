// Extract the payload before returning the mask bit. A rejected
// exchange retains the claim, never an empty response or free bit.
include!("inline_release.rs");
include!("../src/transport_close.rs");
verus! {
fn consume_slot<T>(q:&Inline<T>,id:u8,Tracked(s):Tracked<&mut State<T>>,
    Tracked(t):Tracked<Lease>,Tracked(vs):Tracked<&mut ViewSeen>)
    ->(out:Result<T,Tracked<Lease>>)
    requires coherent(q,old(s)),held(&old(s).table.ledger,&t,id,Phase::Claimed),
        old(vs)@.contains(old(s).table.seats[id].view),
        old(vs)@.contains(floor(old(s),id)),
    ensures out.is_ok(),coherent(q,final(s)),progress(old(s),final(s)),final(s).bytes==old(s).bytes,final(s).fifo==old(s).fifo,
        (final(s).bits>=128)==(old(s).bits>=128),
        match out {
            Ok(x)=>{
                &&& *old(s).table.seats[id].data.value()==Some(x)
                &&& final(s).table.seats[id].data.value().is_none()
                &&& final(s).bits==old(s).bits|(1u8<<id)
                &&& final(s).table.ledger.auth@[id]==Phase::Free
                &&& debt(final(s).table.ledger.auth@)+2==debt(old(s).table.ledger.auth@)
                &&& msg(&final(s).mask).contains(final(s).table.seats[id].view)
            },
            Err(r)=>r@==t && *final(s)==*old(s) && final(vs)@.contains(old(vs)@),
        },
{
    let tracked mut t=t;
    let value=release_transport!(
        verus_exec_expr!({
            let result=payload(q,id,None,Tracked(&mut *s),Tracked(&mut t),Tracked(&mut *vs));
            let Ok(previous)=result else {return Err(Tracked(t));};
            previous.unwrap()
        }),
        verus_exec_expr!({
            proof {ThreadView::contains_refl(vs@);}
            free_slot(q,id,Tracked(&mut *s),Tracked(t),Tracked(vs));
        })
    );
    assert(s.table.ledger.auth@[id]==Phase::Free);
    Ok(value)
}
}
