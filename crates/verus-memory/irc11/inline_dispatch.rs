// Observe, choose, claim, extract and recycle. The leased swap rules
// out a private failure after successful ticket removal.
include!("inline_close.rs");
verus! {
enum Dispatch<T> {
    Idle,
    Lost(u64),
    Retained(u8,Tracked<Lease>),
    Taken(u8,T),
}
fn dispatch<T>(q:&Inline<T>,peer:bool,oldest:bool,
    Tracked(s):Tracked<&mut State<T>>,Tracked(vs):Tracked<&mut ViewSeen>)
    ->(out:([u8;8],Ghost<nat>,Dispatch<T>))
    requires coherent(q,old(s)),
    ensures coherent(q,final(s)),progress(old(s),final(s)),old(s).fifo.base<=out.1@<=old(s).fifo.last,
        old(s).fifo.p.hist().get(out.1@).unwrap().0==spec_u64_from_le_bytes(out.0@),
        !past(&old(s).fifo,Some(old(vs)@),out.1@),
        out.1@==old(s).fifo.last ==> out.0==old(s).bytes,
        !(out.2 is Retained),
        match out.2 {
            Dispatch::Idle=>packed::idle(out.0,peer) && *final(s)==*old(s),
            Dispatch::Lost(x)=>x!=spec_u64_from_le_bytes(out.0@) && *final(s)==*old(s),
            Dispatch::Retained(id,r)=>cost(final(s))+1==cost(old(s))
                && final(vs)@.contains(floor(final(s),id))
                && old(s).table.ledger.auth@[id]==Phase::Published
                && held(&final(s).table.ledger,&r@,id,Phase::Claimed)
                && final(s).table.seats==old(s).table.seats && final(s).bits==old(s).bits
                && final(vs)@.contains(final(s).table.seats[id].view),
            Dispatch::Taken(id,x)=>{
                &&& cost(final(s))+3==cost(old(s))
                &&& id<7
                &&& old(s).bytes==out.0 && packed::removal(out.0,final(s).bytes,id)
                &&& peer ==> packed::movable(out.0,oldest,id)
                &&& *old(s).table.seats[id].data.value()==Some(x)
                &&& old(s).table.ledger.auth@[id]==Phase::Published
                &&& final(s).table.ledger.auth@[id]==Phase::Free
                &&& final(s).bits==old(s).bits|(1u8<<id)
                &&& final(s).table.seats[id].data.value().is_none()
            },
        },
{
    let (before,t)=observe(q,Tracked(&*s),Tracked(&mut *vs));
    let claim=claim_slot(q,before,peer,oldest,Tracked(&mut *s),Tracked(&mut *vs));
    let answer=match claim {
        Err(actual)=>Dispatch::Lost(actual),
        Ok(None)=>Dispatch::Idle,
        Ok(Some((id,lease)))=>{
            let ghost previous=vs@;
            let result=consume_slot(q,id,Tracked(&mut *s),lease,Tracked(&mut *vs));
            match result {
                Ok(x)=>Dispatch::Taken(id,x),
                Err(r)=>{
                    proof {
                        ThreadView::contains_trans(vs@,previous,s.table.seats[id].view);
                        ThreadView::contains_trans(vs@,previous,floor(s,id));
                    }
                    Dispatch::Retained(id,r)
                },
            }
        },
    };
    (before,t,answer)
}
}
