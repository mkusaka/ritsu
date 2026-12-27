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

include!("../proofs/support/failed_load.rs");
verus! {
// A read equal to the old candidate gives no failure evidence. Otherwise
// the new observation can drive a fresh physical reservation attempt.
fn after_loss<T>(a:&PAtomicWeakU8,expected:u8,Tracked(s):Tracked<&mut Machine<T>>,
    Tracked(vs):Tracked<&mut ViewSeen>)
    ->(out:(u8,Ghost<retry::Attempt<u8>>,Option<Result<(u8,Tracked<Reservation>),u8>>))
    requires live(old(s)),a.loc()==old(s).b.layout.mask,0<expected<128,
    ensures ({
        let read=out.1@;
        &&& read.expected==expected && read.actual==out.0 && read.start==old(vs)@
        &&& read.points==old(s).mask.p && read.post==read.points && read.order==inspect()
        &&& read.actual!=expected ==> retry::missed(read)
        &&& old(s).mask.p.hist().get(read.op.load_timestamp)==Some((out.0,read.op.load_message_view))
        &&& out.0>=128 ==> old(s).bits>=128
        &&& out.2.is_some()==(out.0!=expected && 0<out.0<128)
        &&& follows(*old(s),*final(s),None) && final(s).b.cells==old(s).b.cells
        &&& match out.2 {
            None=>*final(s)==*old(s) && final(vs)@==read.end,
            Some(Err(winner))=>winner!=read.actual && *final(s)==*old(s),
            Some(Ok((id,r)))=>old(s).bits==read.actual && reserved(&final(s).b,id,&r@)
                && r@.event.end==final(vs)@ && final(s).bits==packed::choice(out.0).1,
        }
    }),
{
    let (bits,Tracked(acq),Ghost(ld))=queue_atomic!(available a,
        verus_exec_expr!(Tracked(&mut *vs)),verus_exec_expr!(Tracked(&s.mask.p)));
    let ghost read=read_cut(s.mask.p,expected,bits,old(vs)@,vs@,acq@,ld,MASK_READ);
    proof {
        assert(s.mask.p.hist().contains_timestamp(ld.timestamp));
        assert(s.mask.p.hist().get(ld.timestamp)==Some((bits,ld.message_view)));
        if s.bits<128 {assert(s.mask.p.hist().get(ld.timestamp).unwrap().0<128);}
    }
    if bits==expected {return (bits,Ghost(read),None);}
    assert(retry::missed(read));
    proof {excludes_expected(read);}
    if packed::candidate(bits).is_none() {return (bits,Ghost(read),None);}
    let result=reserve_slot::<T>(a,bits,Tracked(s),Tracked(vs));
    (bits,Ghost(read),Some(result))
}
}
