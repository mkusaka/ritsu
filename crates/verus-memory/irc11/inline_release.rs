// Only a Returned lease can make the slot available again. The mask
// publishes the empty slot view, preserving any concurrent seal bit.
include!("inline_claim.rs");
verus! {
fn free_slot<T>(q:&Inline<T>,id:u8,Tracked(s):Tracked<&mut State<T>>,
    Tracked(t):Tracked<Lease>,Tracked(vs):Tracked<&mut ViewSeen>)
    requires coherent(q,old(s)),held(&old(s).table.ledger,&t,id,Phase::Returned),
        old(vs)@.contains(old(s).table.seats[id].view),
    ensures coherent(q,final(s)),progress(old(s),final(s)),final(s).table.seats==old(s).table.seats,
        final(s).fifo==old(s).fifo,final(s).bytes==old(s).bytes,
        final(s).bits==old(s).bits|(1u8<<id),final(s).mask.last==old(s).mask.last+1,
        (final(s).bits>=128)==(old(s).bits>=128),
        final(s).table.ledger.auth@[id]==Phase::Free,
        msg(&final(s).mask).contains(final(s).table.seats[id].view),
        debt(final(s).table.ledger.auth@)+1==debt(old(s).table.ledger.auth@),
        unchanged(&old(s).table,&final(s).table,id),
{
    proof {t.agree(&s.table.ledger.auth);}
    let grant=packed::recycle_bit(id,Ghost(s.bits&127),Ghost(s.bytes),Ghost(s.table.ledger.auth@));
    let (prev,Ghost(c))=set_bits(&q.mask,grant,Tracked(&mut s.mask.p),Tracked(vs),
        Ghost(s.mask.base),Ghost(s.mask.last),Ghost(s.bits));
    let low=packed::recycle(prev&127,Ghost(s.bytes),id,Ghost(s.table.ledger.auth@));
    proof {
        extend(c,s.mask.base,s.mask.last,s.bits);
        assert(((prev|grant)&127u8)==low && ((prev|grant)>=128u8)==(prev>=128u8)) by(bit_vector)
            requires grant==1u8<<id,id<7,low==(prev&127u8)|(1u8<<id);
        s.bits=prev|grant;
        s.mask.last=s.mask.last+1;
        prior_cuts(c);
        if s.bits<128 {extend_open(&old(s).mask,&s.mask,s.bits);}
        checkin(&mut s.table.ledger,t,Phase::Free);
        same_seats(q.slots@,&old(s).table,&s.table,id);
        let v=msg(&old(s).mask);
        let w=msg(&s.mask);
        let mid=c.op.intermediate_thread_view;
        ThreadView::contains_strict_contains(w,v);
        ThreadView::contains_strict_contains(c.end,mid);
        ThreadView::contains_trans(c.end,mid,c.start);
        ThreadView::contains_trans(w,c.end,c.start);
        ThreadView::contains_trans(w,c.start,s.table.seats[id].view);
        retain_views(&old(s).table,&s.table,id,Phase::Free,v,w);
        ThreadView::contains_refl(msg(&s.fifo));
        retain_views(&old(s).table,&s.table,id,Phase::Published,msg(&s.fifo),msg(&s.fifo));
        ThreadView::contains_refl(floor(old(s),id));
        retain_room(old(s),s,id);
    }
}
}
