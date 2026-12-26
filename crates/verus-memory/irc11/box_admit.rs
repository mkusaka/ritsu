// A producer may observe an older mask. In that case it can reject
// from the observation or attempt the current CAS. It cannot gain a
// lease from a stale open observation after the physical seal.
include!("box_shutdown.rs");
verus! {
fn admit<T>(a:&PAtomicWeakU8,Tracked(s):Tracked<&mut Machine<T>>,Tracked(vs):Tracked<&mut ViewSeen>)
    ->(out:(u8,Ghost<nat>,Result<Option<(u8,Tracked<Reservation>)>,u8>))
    requires live(old(s)),a.loc()==old(s).b.layout.mask,
    ensures follows(*old(s),*final(s),None),old(s).mask.base<=out.1@<=old(s).mask.last,
        final(s).b.cells==old(s).b.cells,
        old(s).mask.p.hist().get(out.1@).unwrap().0==out.0,
        out.0>=128 ==> old(s).bits>=128,
        match out.2 {
            Ok(Some((id,t)))=>out.0==old(s).bits && out.0<128 && reserved(&final(s).b,id,&t@)
                && t@.event.end==final(vs)@,
            Ok(None)=>(out.0==0 || out.0>=128) && *final(s)==*old(s),
            Err(actual)=>actual!=out.0 && *final(s)==*old(s),
        },
{
    let (bits,_,Ghost(ld))=queue_atomic!(available a,
        verus_exec_expr!(Tracked(&mut *vs)),verus_exec_expr!(Tracked(&s.mask.p)));
    proof {
        assert(s.mask.p.hist().contains_timestamp(ld.timestamp));
        assert(s.mask.p.hist().get(ld.timestamp)==Some((bits,ld.message_view)));
        if s.bits<128 {assert(s.mask.p.hist().get(ld.timestamp).unwrap().0<128);}
    }
    if packed::candidate(bits).is_none() {return (bits,Ghost(ld.timestamp),Ok(None));}
    let trial=reserve_slot::<T>(a,bits,Tracked(s),Tracked(vs));
    let result=match trial {
        Ok(r)=>Ok(Some(r)),
        Err(actual)=>Err(actual),
    };
    (bits,Ghost(ld.timestamp),result)
}
}
