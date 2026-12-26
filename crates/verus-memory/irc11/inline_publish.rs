// The FIFO release publishes the producer's new tag. Other tickets'
// views propagate across both insertion and removal CAS operations.
include!("inline_payload.rs");
verus! {
proof fn same_fifo(a:[u8;8],b:[u8;8])
    requires spec_u64_from_le_bytes(a@)==spec_u64_from_le_bytes(b@),
    ensures a==b,
{
    vstd::bytes::lemma_auto_spec_u64_to_from_le_bytes();
    assert(vstd::bytes::spec_u64_to_le_bytes(spec_u64_from_le_bytes(a@))==a@);
    assert(vstd::bytes::spec_u64_to_le_bytes(spec_u64_from_le_bytes(b@))==b@);
    assert(a =~= b);
}
proof fn ticket_views<T>(a:&State<T>,b:&State<T>,id:u8,c:Rmw<u64>)
    requires unchanged(&a.table,&b.table,id),id<7,valid(c),c.order==commit(),
        c.op.load_message_view==msg(&a.fifo),c.op.store_message_view==msg(&b.fifo),
        shared(&a.table,msg(&a.fifo),Phase::Published),
        shared(&a.table,msg(&a.mask),Phase::Free),a.mask==b.mask,
        b.table.ledger.auth@[id]!=Phase::Free,
        b.table.ledger.auth@[id]==Phase::Published ==> c.start.contains(b.table.seats[id].view),
    ensures shared(&b.table,msg(&b.fifo),Phase::Published),
        shared(&b.table,msg(&b.mask),Phase::Free),
        a.table.ledger.auth@[id]==Phase::Published ==> c.end.contains(a.table.seats[id].view),
{
    ThreadView::contains_refl(msg(&a.mask));
    retain_views(&a.table,&b.table,id,Phase::Free,msg(&a.mask),msg(&b.mask));
    let v=msg(&a.fifo);
    let w=msg(&b.fifo);
    ThreadView::contains_strict_contains(w,v);
    ThreadView::contains_trans(c.end,w,v);
    if a.table.ledger.auth@[id]==Phase::Published {
        ThreadView::contains_trans(c.end,v,a.table.seats[id].view);
    }
    if b.table.ledger.auth@[id]==Phase::Published {
        let mid=c.op.intermediate_thread_view;
        ThreadView::contains_strict_contains(c.end,mid);
        ThreadView::contains_trans(c.end,mid,c.start);
        ThreadView::contains_trans(w,c.end,c.start);
        ThreadView::contains_trans(w,c.start,b.table.seats[id].view);
    }
    retain_views(&a.table,&b.table,id,Phase::Published,v,w);
}

fn publish_slot<T>(q:&Inline<T>,before:[u8;8],id:u8,local:bool,Tracked(s):Tracked<&mut State<T>>,
    Tracked(t):Tracked<Lease>,Tracked(vs):Tracked<&mut ViewSeen>)
    ->(out:Result<[u8;8],(u64,Tracked<Lease>)>)
    requires coherent(q,old(s)),packed::writable(before),before[7]<8,
        held(&old(s).table.ledger,&t,id,Phase::Initialized),
        old(vs)@.contains(old(s).table.seats[id].view),
    ensures coherent(q,final(s)),progress(old(s),final(s)),final(s).table.seats==old(s).table.seats,
        final(s).mask==old(s).mask,final(s).bits==old(s).bits,
        match out {
            Ok(after)=>old(s).bytes==before && final(s).bytes==after
                && ticket(id)(spec_u64_from_le_bytes(after@)) && final(s).table.ledger.auth@[id]==Phase::Published
                && cost(final(s))==cost(old(s))
                && final(s).fifo.p.get_timestamp(final(vs)@).is_some()
                && final(s).fifo.p.get_timestamp(final(vs)@).unwrap()>=final(s).fifo.last
                && unchanged(&old(s).table,&final(s).table,id),
            Err((actual,r))=>actual!=spec_u64_from_le_bytes(before@) && r@==t && *final(s)==*old(s) && final(vs)@.contains(old(vs)@),
        },
{
    proof {t.agree(&s.table.ledger.auth);}
    let current=vstd::bytes::u64_from_le_bytes(&before);
    let next=packed::propose(before,id,local);
    let result=attempt(&q.fifo,current,next,Tracked(&mut s.fifo.p),Tracked(vs),
        Ghost(s.fifo.base),Ghost(s.fifo.last),Ghost(spec_u64_from_le_bytes(s.bytes@)));
    let Ghost(c)=match result {
        Ok(event)=>event,
        Err(actual)=>return Err((actual,Tracked(t))),
    };
    proof {same_fifo(s.bytes,before);}
    let (after,_,_)=packed::publish(before,id,local,Ghost(s.bits&127),Ghost(s.table.ledger.auth@));
    proof {
        extend(c,s.fifo.base,s.fifo.last,current);
        s.fifo.last=s.fifo.last+1;
        s.bytes=after;
        checkin(&mut s.table.ledger,t,Phase::Published);
        same_seats(q.slots@,&old(s).table,&s.table,id);
        ticket_views(old(s),s,id,c);
        packed::shape(s.bits&127,s.bytes,s.table.ledger.auth@);
        prior_cuts(c);
        remember(&old(s).fifo,&s.fifo,old(s).bytes,s.bytes);
        retain_room(old(s),s,id);
    }
    Ok(after)
}
}
