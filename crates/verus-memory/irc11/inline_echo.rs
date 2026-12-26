// No competing operation intervenes between the producer CAS and
// owner load. The producer may still encounter older queued work.
include!("inline_retire.rs");
verus! {
spec fn vacant<T>(s:&State<T>)->bool {
    forall|k:u8|k<7 ==> #[trigger] s.table.ledger.auth@[k]!=Phase::Published
}
fn echo<T>(q:&Inline<T>,id:u8,local:bool,Tracked(s):Tracked<&mut State<T>>,
    Tracked(t):Tracked<Lease>,Tracked(vs):Tracked<&mut ViewSeen>,Ghost(value):Ghost<T>)
    ->(out:Result<Dispatch<T>,Offer<T>>)
    requires coherent(q,old(s)),staged(old(s),id,&t,old(vs)@,value),
    ensures coherent(q,final(s)),
        match out {
            Ok(Dispatch::Idle)=>false,
            Ok(Dispatch::Lost(_))=>*final(s).table.seats[id].data.value()==Some(value)
                && cost(final(s))==cost(old(s))
                && final(s).table.ledger.auth@[id]==Phase::Published,
            Ok(Dispatch::Retained(k,r))=>held(&final(s).table.ledger,&r@,k,Phase::Claimed)
                && cost(final(s))+1==cost(old(s))
                && final(vs)@.contains(floor(final(s),k)) && final(vs)@.contains(final(s).table.seats[k].view)
                && (vacant(old(s)) ==> k==id && *final(s).table.seats[k].data.value()==Some(value)),
            Ok(Dispatch::Taken(k,x))=>(vacant(old(s)) ==> k==id)
                && cost(final(s))+3==cost(old(s))
                && (k==id ==> x==value) && final(s).table.ledger.auth@[k]==Phase::Free,
            Err(Offer::Posted)=>false,
            Err(Offer::Retry(_,r))=>cost(final(s))==cost(old(s)) && staged(final(s),id,&r@,final(vs)@,value),
            Err(Offer::Returned(x))=>cost(final(s))+3==cost(old(s)) && x==value && final(s).table.ledger.auth@[id]==Phase::Free,
            Err(Offer::Retained(r))=>cost(final(s))+1==cost(old(s)) && held(&final(s).table.ledger,&r@,id,Phase::Claimed)
                && final(vs)@.contains(floor(final(s),id)) && final(vs)@.contains(final(s).table.seats[id].view)
                && *final(s).table.seats[id].data.value()==Some(value),
        },
{
    let (_,_,offer_result)=offer(q,id,local,Tracked(&mut *s),Tracked(t),Tracked(&mut *vs),Ghost(value));
    match offer_result {
        Offer::Posted=>{},
        other=>return Err(other),
    }
    let ghost posted=*s;
    let (before,Ghost(time),result)=dispatch(q,false,false,Tracked(&mut *s),Tracked(&mut *vs));
    proof {
        assert(time==posted.fifo.last);
        assert(before==posted.bytes);
        packed::shape(posted.bits&127,before,posted.table.ledger.auth@);
        packed::owner_ready(before,id);
        if vacant(old(s)) {
            assert forall|k:u8|k<7 && #[trigger] posted.table.ledger.auth@[k]==Phase::Published implies k==id by {
                if k!=id {
                    assert(posted.table.seats[k]==old(s).table.seats[k]);
                }
            }
        }
    }
    Ok(result)
}
}
