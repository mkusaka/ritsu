// Execute the same reservation decision on the observed word. A stale
// candidate is harmless: the current mask must agree on CAS success.
include!("inline_words.rs");
include!("../src/commit.rs");
include!("../proofs/support/mask_atomic.rs");
include!("../proofs/support/fifo_atomic.rs");
verus! {
proof fn same_seats<T>(q:Seq<Slot<T>>,a:&Table<T>,b:&Table<T>,id:u8)
    requires complete(q,a),sound(&b.ledger),a.seats==b.seats,id<7,
        a.ledger.auth.id()==b.ledger.auth.id(),
        b.ledger.auth@==a.ledger.auth@.insert(id,b.ledger.auth@[id]),
        resident(a.ledger.auth@[id])==resident(b.ledger.auth@[id]),
    ensures complete(q,b),unchanged(a,b,id),
{
    assert(matches(q,a,id));
    assert(a.seats =~= a.seats.insert(id,b.seats[id]));
    frame_seat(q,a,b,id);
}

proof fn retain_views<T>(a:&Table<T>,b:&Table<T>,id:u8,p:Phase,v:ThreadView,w:ThreadView)
    requires unchanged(a,b,id),shared(a,v,p),w.contains(v),
        b.ledger.auth@[id]==p ==> w.contains(b.seats[id].view),
    ensures shared(b,w,p),
{
    assert forall|k:u8|k<7 && #[trigger] b.ledger.auth@[k]==p implies w.contains(b.seats[k].view) by {
        if k!=id {
            assert(b.seats[k]==a.seats[k]);
            assert(a.ledger.auth@[k]==p);
            ThreadView::contains_trans(w,v,a.seats[k].view);
        }
    }
}

fn reserve<T>(q:&Inline<T>,mut bits:u8,Tracked(s):Tracked<&mut State<T>>,
    Tracked(vs):Tracked<&mut ViewSeen>)->(out:Result<(u8,Tracked<Lease>),u8>)
    requires coherent(q,old(s)),0<bits<128,
    ensures coherent(q,final(s)),progress(old(s),final(s)),final(s).table.seats==old(s).table.seats,
        final(s).fifo==old(s).fifo,final(s).bytes==old(s).bytes,
        match out {
            Ok((id,l))=> {
                &&& old(s).bits==bits && final(s).bits==packed::choice(bits).1
                &&& cost(final(s))==cost(old(s))+4
                &&& held(&final(s).table.ledger,&l@,id,Phase::Reserved)
                &&& final(vs)@.contains(final(s).table.seats[id].view)
                &&& unchanged(&old(s).table,&final(s).table,id)
            },
            Err(actual)=>actual!=bits && *final(s)==*old(s),
        },
{
    let (id,left)=packed::candidate(bits).unwrap();
    let tracked rel=ReleaseViewSeen::new();
    let (cas,Tracked(acq),Ghost(op))=queue_atomic!(reserve q.mask,bits,left,
        verus_exec_expr!(Tracked(&mut *vs)),verus_exec_expr!(Tracked(rel)),verus_exec_expr!(Tracked(&mut s.mask.p)));
    if refresh_word!(bits,cas).is_none() {return Err(bits);}
    let ghost c=Rmw{before:old(s).mask.p,after:s.mask.p,start:old(vs)@,end:vs@,release:rel@,
        acquire:acq@,previous:bits,next:left,op,order:RESERVE};
    proof {
        extend(c,s.mask.base,s.mask.last,s.bits);
        assert(bits&127u8==bits) by(bit_vector) requires bits<128u8;
    }
    let _selected=packed::reserve(bits,Ghost(s.bytes),Ghost(s.table.ledger.auth@));
    let tracked token=checkout(&mut s.table.ledger,id,Phase::Reserved);
    proof {
        s.bits=left;
        s.mask.last=s.mask.last+1;
        assert(left&127u8==left) by(bit_vector) requires left<128u8;
        prior_cuts(c);
        extend_open(&old(s).mask,&s.mask,left);
        same_seats(q.slots@,&old(s).table,&s.table,id);
        let start=msg(&old(s).mask);
        let end=msg(&s.mask);
        ThreadView::contains_strict_contains(end,start);
        assert(old(s).table.ledger.auth@[id]==Phase::Free);
        ThreadView::contains_trans(vs@,end,start);
        ThreadView::contains_trans(vs@,start,s.table.seats[id].view);
        retain_views(&old(s).table,&s.table,id,Phase::Free,start,end);
        ThreadView::contains_refl(msg(&s.fifo));
        retain_views(&old(s).table,&s.table,id,Phase::Published,msg(&s.fifo),msg(&s.fifo));
        ThreadView::contains_refl(floor(old(s),id));
        retain_room(old(s),s,id);
    }
    Ok((id,Tracked(token)))
}
}
