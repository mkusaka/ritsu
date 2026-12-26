// Competing closers always finish the mask even after a sealed FIFO
// observation. Claims and late physical removals can still proceed.
include!("inline_observe.rs");
include!("../src/transport_close.rs");
verus! {
proof fn forward_views<T>(t:&Table<T>,v:ThreadView,w:ThreadView,p:Phase)
    requires shared(t,v,p),w.contains_strict(v),
    ensures shared(t,w,p),
{
    ThreadView::contains_strict_contains(w,v);
    assert forall|i:u8|i<7 && #[trigger] t.ledger.auth@[i]==p implies w.contains(t.seats[i].view) by {
        ThreadView::contains_trans(w,v,t.seats[i].view);
    }
}

fn close_fifo<T>(q:&Inline<T>,before:[u8;8],Tracked(s):Tracked<&mut State<T>>,
    Tracked(vs):Tracked<&mut ViewSeen>)->(out:Result<(),u64>)
    requires coherent(q,old(s)),packed::snapshot(before),before[7]<8,
    ensures coherent(q,final(s)),progress(old(s),final(s)),final(s).table==old(s).table,
        final(s).bits==old(s).bits,final(s).mask==old(s).mask,
        match out {
            Ok(())=>old(s).bytes==before && final(s).bytes[7]>=8 && final(s).fifo.last==old(s).fifo.last+1,
            Err(x)=>x!=spec_u64_from_le_bytes(before@) && *final(s)==*old(s),
        },
{
    let after=packed::close_candidate(before);
    let current=vstd::bytes::u64_from_le_bytes(&before);
    let next=vstd::bytes::u64_from_le_bytes(&after);
    let trial=attempt(&q.fifo,current,next,Tracked(&mut s.fifo.p),Tracked(vs),
        Ghost(s.fifo.base),Ghost(s.fifo.last),Ghost(spec_u64_from_le_bytes(s.bytes@)));
    let Ghost(c)=match trial {Ok(event)=>event,Err(actual)=>return Err(actual)};
    proof {
        same_fifo(s.bytes,before);
        extend(c,s.fifo.base,s.fifo.last,current);
        prior_cuts(c);
        assert(packed::repr(s.bits&127,before,s.table.ledger.auth@));
        s.fifo.last=s.fifo.last+1;
        s.bytes=after;
        packed::shape(s.bits&127,after,s.table.ledger.auth@);
        remember(&old(s).fifo,&s.fifo,before,after);
        forward_views(&s.table,msg(&old(s).fifo),msg(&s.fifo),Phase::Published);
        retain_room(old(s),s,7);
    }
    Ok(())
}

fn close_mask<T>(q:&Inline<T>,seal:u8,Tracked(s):Tracked<&mut State<T>>,Tracked(vs):Tracked<&mut ViewSeen>)
    requires coherent(q,old(s)),old(s).bytes[7]>=8,seal==128,
    ensures coherent(q,final(s)),progress(old(s),final(s)),final(s).table==old(s).table,final(s).bytes==old(s).bytes,
        final(s).fifo==old(s).fifo,final(s).bits>=128,final(s).bits==old(s).bits|128u8,
        final(s).mask.last==old(s).mask.last+1,
        final(s).mask.p.get_timestamp(final(vs)@).is_some(),
        final(s).mask.p.get_timestamp(final(vs)@).unwrap()>=final(s).mask.last,
{
    let (prev,Ghost(c))=set_bits(&q.mask,seal,Tracked(&mut s.mask.p),Tracked(vs),
        Ghost(s.mask.base),Ghost(s.mask.last),Ghost(s.bits));
    proof {
        extend(c,s.mask.base,s.mask.last,s.bits);
        prior_cuts(c);
        s.mask.last=s.mask.last+1;
        s.bits=prev|128u8;
        assert(prev|128u8>=128u8 && (prev|128u8)&127u8==prev&127u8) by(bit_vector);
        assert(prev>=128u8 ==> prev|128u8==prev) by(bit_vector);
        forward_views(&s.table,msg(&old(s).mask),msg(&s.mask),Phase::Free);
        retain_room(old(s),s,7);
    }
}

fn close_once<T>(q:&Inline<T>,Tracked(s):Tracked<&mut State<T>>,Tracked(vs):Tracked<&mut ViewSeen>)
    ->(out:Result<bool,u64>)
    requires coherent(q,old(s)),
    ensures coherent(q,final(s)),progress(old(s),final(s)),final(s).table==old(s).table,
        match out {
            Ok(first)=>first==(old(s).bytes[7]<8) && final(s).bytes[7]>=8
                && final(s).bits>=128 && final(s).mask.last==old(s).mask.last+1
                && final(s).mask.p.get_timestamp(final(vs)@).is_some()
                && final(s).mask.p.get_timestamp(final(vs)@).unwrap()>=final(s).mask.last,
            Err(_)=>*final(s)==*old(s),
        },
{
    let (b,_)=observe(q,Tracked(&*s),Tracked(&mut *vs));
    let first=if b[7]>=8 {false} else {
        match close_fifo(q,b,Tracked(&mut *s),Tracked(&mut *vs)) {
            Ok(())=>true,Err(actual)=>return Err(actual),
        }
    };
    let state=Tracked(&mut *s);
    let view=Tracked(&mut *vs);
    let answer=close_transport!(first,bit,close_mask(q,bit,state,view));
    Ok(answer)
}
}
