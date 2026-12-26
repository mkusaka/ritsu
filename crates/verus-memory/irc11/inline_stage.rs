// A relaxed snapshot grants no ownership. The successful Acquire mask
// CAS supplies the view for the typed producer exchange.
include!("inline_dispatch.rs");
verus! {
enum Admission<T> {
    Unavailable(T),
    Lost(T,u8),
    Retained(T,u8,Tracked<Lease>),
    Staged(u8,Tracked<Lease>),
}
spec fn staged<T>(s:&State<T>,id:u8,t:&Lease,v:ThreadView,value:T)->bool {
    &&& held(&s.table.ledger,t,id,Phase::Initialized)
    &&& *s.table.seats[id].data.value()==Some(value)
    &&& v.contains(s.table.seats[id].view)
}
fn stage<T>(q:&Inline<T>,value:T,Tracked(s):Tracked<&mut State<T>>,Tracked(vs):Tracked<&mut ViewSeen>)
    ->(out:(u8,Ghost<nat>,Admission<T>))
    requires coherent(q,old(s)),
    ensures coherent(q,final(s)),old(s).mask.base<=out.1@<=old(s).mask.last,
        old(s).mask.p.hist().get(out.1@).unwrap().0==out.0,
        final(s).bytes==old(s).bytes,final(s).fifo==old(s).fifo,
        match out.2 {
            Admission::Unavailable(x)=>x==value && *final(s)==*old(s) && (out.0==0 || out.0>=128)
                && (out.0>=128 ==> old(s).bits>=128),
            Admission::Lost(x,actual)=>x==value && actual!=out.0 && *final(s)==*old(s),
            Admission::Retained(x,id,t)=>x==value && final(s).table.seats==old(s).table.seats
                && held(&final(s).table.ledger,&t@,id,Phase::Reserved)
                && final(vs)@.contains(final(s).table.seats[id].view),
            Admission::Staged(id,t)=>staged(final(s),id,&t@,final(vs)@,value)
                && old(s).bits==out.0 && final(s).bits==packed::choice(out.0).1,
        },
{
    let (bits,time)=observe_mask(q,Tracked(&*s),Tracked(&mut *vs));
    if bits==0 || bits>=128 {return (bits,time,Admission::Unavailable(value));}
    let (id,Tracked(lease))=match reserve(q,bits,Tracked(&mut *s),Tracked(&mut *vs)) {
        Ok(pair)=>pair,
        Err(actual)=>return (bits,time,Admission::Lost(value,actual)),
    };
    let tracked mut token=lease;
    let ghost before=vs@;
    let result=payload(q,id,Some(value),Tracked(&mut *s),Tracked(&mut token),Tracked(&mut *vs));
    let decision=match result {
        Ok(prior)=>{
            assert(prior.is_none());
            proof {ThreadView::contains_refl(vs@);}
            Admission::Staged(id,Tracked(token))
        },
        Err(original)=>{
            proof {ThreadView::contains_trans(vs@,before,s.table.seats[id].view);}
            Admission::Retained(original.unwrap(),id,Tracked(token))
        },
    };
    (bits,time,decision)
}
}
