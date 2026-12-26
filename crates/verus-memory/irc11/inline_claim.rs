// All three selectors enter the same successful CAS path. The winner
// obtains the published slot view, including across unrelated traffic.
include!("inline_publish.rs");
verus! {
fn claim_slot<T>(q:&Inline<T>,before:[u8;8],peer:bool,oldest:bool,
    Tracked(s):Tracked<&mut State<T>>,Tracked(vs):Tracked<&mut ViewSeen>)
    ->(out:Result<Option<(u8,Tracked<Lease>)>,u64>)
    requires coherent(q,old(s)),packed::snapshot(before),
    ensures coherent(q,final(s)),progress(old(s),final(s)),final(s).table.seats==old(s).table.seats,
        final(s).mask==old(s).mask,final(s).bits==old(s).bits,
        match out {
            Ok(Some((id,t)))=> {
                &&& cost(final(s))+1==cost(old(s))
                &&& (before[7]>=8)==(final(s).bytes[7]>=8)
                &&& old(s).bytes==before && packed::removal(before,final(s).bytes,id)
                &&& final(s).bytes[7]+1==before[7] && (peer ==> packed::movable(before,oldest,id))
                &&& old(s).table.ledger.auth@[id]==Phase::Published
                &&& held(&final(s).table.ledger,&t@,id,Phase::Claimed)
                &&& final(vs)@.contains(final(s).table.seats[id].view)
                &&& final(vs)@.contains(floor(final(s),id))
                &&& unchanged(&old(s).table,&final(s).table,id)
            },
            Ok(None)=>packed::idle(before,peer) && *final(s)==*old(s),
            Err(actual)=>actual!=spec_u64_from_le_bytes(before@) && *final(s)==*old(s),
        },
{
    let current=vstd::bytes::u64_from_le_bytes(&before);
    let (after,selected,next)=packed::preview(before,peer,oldest);
    let Some(id)=selected else {return Ok(None);};
    let trial=attempt(&q.fifo,current,next,Tracked(&mut s.fifo.p),Tracked(vs),
        Ghost(s.fifo.base),Ghost(s.fifo.last),Ghost(spec_u64_from_le_bytes(s.bytes@)));
    let Ghost(c)=match trial {
        Ok(event)=>event,
        Err(actual)=>return Err(actual),
    };
    proof {
        same_fifo(s.bytes,before);
        packed::confirm(before,after,id,s.bits&127,s.table.ledger.auth@);
        extend(c,s.fifo.base,s.fifo.last,current);
        s.fifo.last=s.fifo.last+1;
        s.bytes=after;
    }
    let tracked t=checkout(&mut s.table.ledger,id,Phase::Claimed);
    proof {
        same_seats(q.slots@,&old(s).table,&s.table,id);
        ticket_views(old(s),s,id,c);
        packed::shape(s.bits&127,s.bytes,s.table.ledger.auth@);
        prior_cuts(c);
        remember(&old(s).fifo,&s.fifo,old(s).bytes,s.bytes);
        s.claims=s.claims.insert(id,c.end);
        assert(floor(s,id)==c.end);
        ThreadView::contains_refl(c.end);
        packed::spare(s.bits&127,s.bytes,s.table.ledger.auth@,id);
        claim_room(&s.fifo,c);
        retain_room(old(s),s,id);
    }
    Ok(Some((id,Tracked(t))))
}
}
