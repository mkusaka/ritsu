// Consumer completion preserves the independent ticket history.
// The same slot may be reused before the caller reads the returned box.
include!("box_dispatch.rs");
verus! {
proof fn detach_slot<T>(tracked s:&mut Machine<T>,id:u8,tracked token:Lease,take:Rmw<*mut T>)
    ->(tracked d:Detached<T>)
    requires live(old(s)),held(&old(s).b.ledger,&token,id,Phase::Claimed),
        valid(take),take.order==exchange(),take.next==ptr_null_mut::<T>(),
        old(s).b.cells[id].last.after==take.before,
        match old(s).b.edges[id] {
            Edge::Taking(c)=>take.start.contains(c.end),
            Edge::Aborting=>take.start.contains(old(s).b.cells[id].last.end),
            _=>false,
        },
    ensures follows(*old(s),*final(s),Some(id)),
        isolated(&old(s).b,&final(s).b,id),
        live(final(s)),final(s).b.layout==old(s).b.layout,
        final(s).mask==old(s).mask,final(s).fifo==old(s).fifo,
        final(s).bits==old(s).bits,final(s).word==old(s).word,
        detached(&final(s).b,id,&d),d.take==take,d.payload==old(s).b.cells[id].value.unwrap().payload,
        final(s).b.cells.dom().contains(id),final(s).b.cells[id].last==take,
        closing_action(old(s).b.ledger.auth@,final(s).b.ledger.auth@,Some(id)),
{
    if let Some(v)=since(s,id) {transfer_seen(take,v);}
    let tracked d=extract(&mut s.b,id,token,take,s.bits&127,s.word);
    preserve_free(&old(s).b,&s.b,id,msg(&s.mask));
    preserve_public(&old(s).b,&s.b,id,msg(&s.fifo));
    assert(corresponds(&s.b,id));
    preserve_room(old(s),s,id);
    d
}

fn release_slot<T>(a:&PAtomicWeakU8,id:u8,Tracked(s):Tracked<&mut Machine<T>>,
    Tracked(d):Tracked<Detached<T>>,Tracked(vs):Tracked<&mut ViewSeen>)->(out:Tracked<RawBox<T>>)
    requires live(old(s)),a.loc()==old(s).b.layout.mask,
        detached(&old(s).b,id,&d),old(vs)@.contains(d.take.end),
    ensures follows(*old(s),*final(s),Some(id)),
        isolated(&old(s).b,&final(s).b,id),
        live(final(s)),final(s).b.layout==old(s).b.layout,
        final(s).fifo==old(s).fifo,final(s).word==old(s).word,final(s).b.cells==old(s).b.cells,
        closing_action(old(s).b.ledger.auth@,final(s).b.ledger.auth@,Some(id)),
        old(s).bits>=128 ==> final(s).bits>=128,
        final(s).bits==old(s).bits|(1u8<<id),final(s).b.ledger.auth@[id]==Phase::Free,
        out@==d.payload,allocated(d.take.previous,&out@),final(vs)@.contains(d.initialized),
{
    let result=restore::<T>(a,id,Ghost(s.word),Tracked(&mut s.b),Tracked(d),
        Tracked(&mut s.mask.p),Tracked(vs),Ghost(s.mask.base),Ghost(s.mask.last),Ghost(s.bits));
    proof {
        let before=s.bits;
        assert(before>=128u8 ==> (before|(1u8<<id))>=128u8) by(bit_vector);
        s.mask.last=s.mask.last+1;
        s.bits=s.bits|(1u8<<id);
        if s.bits<128 {extend_open(&old(s).mask,&s.mask,s.bits);}
        preserve_public(&old(s).b,&s.b,id,msg(&s.fifo));
        assert(corresponds(&old(s).b,id));
        assert(corresponds(&s.b,id));
        ThreadView::contains_refl(d.take.end);
        preserve_room(old(s),s,id);
    }
    result
}
}
