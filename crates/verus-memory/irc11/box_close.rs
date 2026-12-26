// The owner and competing closers may be interrupted between the FIFO
// seal and the mask seal. Each step independently preserves both histories.
include!("box_cycle.rs");
verus! {
proof fn forward<T,V>(b:&Board<T>,c:Rmw<V>)
    requires valid(c),
    ensures available(b,c.op.load_message_view) ==> available(b,c.op.store_message_view),
        covered(b,c.op.load_message_view) ==> covered(b,c.op.store_message_view),
{
    ThreadView::contains_strict_contains(c.op.store_message_view,c.op.load_message_view);
    if available(b,c.op.load_message_view) {
        assert forall|k:u8| k<7 && #[trigger] b.cells.dom().contains(k)
            && b.ledger.auth@[k]==Phase::Published implies c.op.store_message_view.contains(b.cells[k].last.end) by {
            ThreadView::contains_trans(c.op.store_message_view,c.op.load_message_view,b.cells[k].last.end);
        }
    }
    if covered(b,c.op.load_message_view) {
        assert forall|k:u8| k<7 && #[trigger] b.cells.dom().contains(k)
            && b.ledger.auth@[k]==Phase::Free implies c.op.store_message_view.contains(b.cells[k].last.end) by {
            ThreadView::contains_trans(c.op.store_message_view,c.op.load_message_view,b.cells[k].last.end);
        }
    }
}

fn seal_mask<T>(a:&PAtomicWeakU8,seal:u8,Tracked(s):Tracked<&mut Machine<T>>,Tracked(vs):Tracked<&mut ViewSeen>)
    requires seal==128,live(old(s)),a.loc()==old(s).b.layout.mask,old(s).word[7]>=8,
    ensures follows(*old(s),*final(s),None),
        live(final(s)),final(s).b==old(s).b,final(s).word==old(s).word,final(s).fifo==old(s).fifo,
        final(s).bits>=128,final(s).bits==old(s).bits|128u8,final(s).mask.last==old(s).mask.last+1,
{
    let (prev,Ghost(r))=set_bits(a,seal,Tracked(&mut s.mask.p),Tracked(vs),
        Ghost(s.mask.base),Ghost(s.mask.last),Ghost(s.bits));
    proof {
        extend(r,s.mask.base,s.mask.last,s.bits);
        forward(&s.b,r);
        s.mask.last=s.mask.last+1;
        s.bits=prev|128u8;
        assert(prev|128u8>=128u8 && ((prev|128u8)&127u8)==prev&127u8) by(bit_vector);
        preserve_room(old(s),s,7);
    }
}
}

verus! {
fn seal_tickets<T>(a:&PAtomicWeakU64,before:[u8;8],Tracked(s):Tracked<&mut Machine<T>>,
    Tracked(vs):Tracked<&mut ViewSeen>)->(out:Result<(),u64>)
    requires live(old(s)),a.loc()==old(s).b.layout.fifo,packed::snapshot(before),before[7]<8,
    ensures follows(*old(s),*final(s),None),
        live(final(s)),final(s).b==old(s).b,final(s).mask==old(s).mask,final(s).bits==old(s).bits,
        match out {
            Ok(())=>old(s).word==before && final(s).word[7]>=8 && final(s).fifo.last==old(s).fifo.last+1,
            Err(actual)=>actual!=spec_u64_from_le_bytes(before@) && *final(s)==*old(s),
        },
{
    let after=packed::close_candidate(before);
    let current=vstd::bytes::u64_from_le_bytes(&before);
    let next=vstd::bytes::u64_from_le_bytes(&after);
    let result=attempt(a,current,next,Tracked(&mut s.fifo.p),Tracked(vs),
        Ghost(s.fifo.base),Ghost(s.fifo.last),Ghost(spec_u64_from_le_bytes(s.word@)));
    let Ghost(c)=match result {
        Ok(event)=>event,
        Err(actual)=>return Err(actual),
    };
    proof {
        same_word(before,s.word);
        extend(c,s.fifo.base,s.fifo.last,current);
        forward(&s.b,c);
        assert(packed::repr(s.bits&127,before,s.b.ledger.auth@));
        s.fifo.last=s.fifo.last+1;
        s.word=after;
        prior_cuts(c);
        packed::shape(s.bits&127,s.word,s.b.ledger.auth@);
        remember(&old(s).fifo,&s.fifo,before,s.word);
        preserve_room(old(s),s,7);
    }
    Ok(())
}
}
