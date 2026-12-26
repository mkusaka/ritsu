// A losing FIFO CAS keeps the private lease. A rejected packed offer
// rolls the private cell back and returns its original typed input.
include!("inline_stage.rs");
verus! {
enum Offer<T> {
    Posted,
    Retry(u64,Tracked<Lease>),
    Returned(T),
    Retained(Tracked<Lease>),
}
fn offer<T>(q:&Inline<T>,id:u8,local:bool,Tracked(s):Tracked<&mut State<T>>,
    Tracked(t):Tracked<Lease>,Tracked(vs):Tracked<&mut ViewSeen>,Ghost(value):Ghost<T>)
    ->(out:([u8;8],Ghost<nat>,Offer<T>))
    requires coherent(q,old(s)),staged(old(s),id,&t,old(vs)@,value),
    ensures out.0[7]!=7,out.0[7]>=8 ==> old(s).bytes[7]>=8,
        coherent(q,final(s)),progress(old(s),final(s)),
        fully_sealed(old(s)) ==> !(out.2 is Posted),
        old(s).fifo.base<=out.1@<=old(s).fifo.last,
        old(s).fifo.p.hist().get(out.1@).unwrap().0==spec_u64_from_le_bytes(out.0@),
        !(out.2 is Retained),
        match out.2 {
            Offer::Posted=>out.0==old(s).bytes && ticket(id)(spec_u64_from_le_bytes(final(s).bytes@))
                && cost(final(s))==cost(old(s))
                && unchanged(&old(s).table,&final(s).table,id)
                && final(s).table.ledger.auth@[id]==Phase::Published
                && final(s).fifo.p.get_timestamp(final(vs)@).is_some()
                && final(s).fifo.p.get_timestamp(final(vs)@).unwrap()>=final(s).fifo.last
                && *final(s).table.seats[id].data.value()==Some(value),
            Offer::Retry(actual,r)=>*final(s)==*old(s) && actual!=spec_u64_from_le_bytes(out.0@)
                && r@==t && staged(final(s),id,&r@,final(vs)@,value),
            Offer::Returned(x)=>cost(final(s))+3==cost(old(s))
                && out.0[7]>=7 && x==value && final(s).fifo==old(s).fifo
                && final(s).table.ledger.auth@[id]==Phase::Free && final(s).bits==old(s).bits|(1u8<<id)
                && final(s).table.seats[id].data.value().is_none(),
            Offer::Retained(r)=>cost(final(s))+1==cost(old(s))
                && out.0[7]>=7 && held(&final(s).table.ledger,&r@,id,Phase::Claimed)
                && *final(s).table.seats[id].data.value()==Some(value)
                && final(vs)@.contains(floor(final(s),id))
                && final(vs)@.contains(final(s).table.seats[id].view),
        },
{
    let (before,time)=observe(q,Tracked(&*s),Tracked(&mut *vs));
    proof {ThreadView::contains_trans(vs@,old(vs)@,s.table.seats[id].view);}
    proof {
        t.agree(&s.table.ledger.auth);
        assert(room(&s.fifo,Some(floor(s,id))));
        assert(floor(s,id)==s.table.seats[id].view);
        assert(!past(&s.fifo,Some(old(vs)@),time@));
        if past(&s.fifo,Some(floor(s,id)),time@) {
            later(&s.fifo,&s.fifo,Some(floor(s,id)),Some(old(vs)@),time@);
        }
        assert(s.fifo.p.hist().get(time@).unwrap().0>>56!=7);
        if before[7]<8 {packed::open_room(before);}
    }
    let ghost view=vs@;
    let decision=if packed::offerable(before,id,local) {
        match publish_slot(q,before,id,local,Tracked(&mut *s),Tracked(t),Tracked(&mut *vs)) {
            Ok(_)=>Offer::Posted,
            Err((actual,r))=>{
                proof {ThreadView::contains_trans(vs@,view,s.table.seats[id].view);}
                Offer::Retry(actual,r)
            },
        }
    } else {
        let tracked mut token=t;
        proof {abort_private(q,id,s,&mut token);}
        match consume_slot(q,id,Tracked(&mut *s),Tracked(token),Tracked(&mut *vs)) {
            Ok(x)=>Offer::Returned(x),
            Err(r)=>{
                proof {ThreadView::contains_trans(vs@,view,s.table.seats[id].view);}
                Offer::Retained(r)
            },
        }
    };
    (before,time,decision)
}
}
