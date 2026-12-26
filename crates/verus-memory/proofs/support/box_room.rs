// Historical vacancy of an unpublished cell across arbitrary FIFO updates.
verus! {
spec fn past(h:&History<u64>,v:Option<ThreadView>,i:nat)->bool {
    v.is_some() && h.p.get_timestamp(v.unwrap()).is_some() && h.p.get_timestamp(v.unwrap()).unwrap()>i
}
spec fn room(h:&History<u64>,v:Option<ThreadView>)->bool {
    forall|i:nat| h.base<=i<=h.last ==> past(h,v,i) || (#[trigger] h.p.hist().get(i)).unwrap().0>>56!=7
}
spec fn advances_view(v:Option<ThreadView>,w:Option<ThreadView>)->bool {
    v.is_none() || (w.is_some() && w.unwrap().contains(v.unwrap()))
}

proof fn later(a:&History<u64>,b:&History<u64>,v:Option<ThreadView>,w:Option<ThreadView>,i:nat)
    requires a.p.loc()==b.p.loc(),past(a,v,i),advances_view(v,w),
    ensures past(b,w,i),
{
    a.p.get_timestamp_loc(b.p,v.unwrap());
    b.p.get_timestamp_monotonic(w.unwrap(),v.unwrap());
}

// Preserve spare capacity through unrelated FIFO churn, pointer
// transfers, and publication of other slots. The same location and
// the current board determine whether the new last image is full.
proof fn carry_room<T>(a:&Machine<T>,b:&Machine<T>,v:Option<ThreadView>,w:Option<ThreadView>,id:u8)
    requires live(a),live(b),a.b.layout==b.b.layout,id<7,b.b.ledger.auth@[id]!=Phase::Published,
        room(&a.fifo,v),advances_view(v,w),
        a.fifo==b.fifo || (prior(a.fifo.p,b.fifo.p,b.fifo.last) &&
            b.fifo.base==a.fifo.base && b.fifo.last==a.fifo.last+1),
    ensures room(&b.fifo,w),
{
    packed::spare(b.bits&127,b.word,b.b.ledger.auth@,id);
    assert forall|i:nat| b.fifo.base<=i<=b.fifo.last implies past(&b.fifo,w,i)
        || (#[trigger] b.fifo.p.hist().get(i)).unwrap().0>>56!=7 by {
        if i<b.fifo.last {
            assert(a.fifo.p.hist().get(i)==b.fifo.p.hist().get(i));
            if past(&a.fifo,v,i) {later(&a.fifo,&b.fifo,v,w,i);}
        }
    }
}

// Winning the removal CAS establishes the next generation's floor,
// even if every prior byte image appeared full.
proof fn fresh_room<T>(s:&Machine<T>,id:u8,c:Rmw<u64>)
    requires live(s),id<7,s.b.ledger.auth@[id]==Phase::Claimed,
        c.after==s.fifo.p,c.op.load_timestamp+1==s.fifo.last,valid(c),c.order==commit(),
    ensures room(&s.fifo,Some(c.end)),
{
    packed::spare(s.bits&127,s.word,s.b.ledger.auth@,id);
    assert forall|i:nat| s.fifo.base<=i<=s.fifo.last implies past(&s.fifo,Some(c.end),i)
        || (#[trigger] s.fifo.p.hist().get(i)).unwrap().0>>56!=7 by {
        if i<s.fifo.last {assert(past(&s.fifo,Some(c.end),i));}
    }
}
}

verus! {
proof fn first_room<T>(s:&Machine<T>)
    requires live(s),s.fifo.base==s.fifo.last,s.b.cells.dom().is_empty(),
    ensures room(&s.fifo,None),
{
    assert(aligned(&s.b.ledger,s.b.cells,s.b.layout,0));
    packed::spare(s.bits&127,s.word,s.b.ledger.auth@,0);
    assert forall|i:nat| s.fifo.base<=i<=s.fifo.last implies past(&s.fifo,None,i)
        || (#[trigger] s.fifo.p.hist().get(i)).unwrap().0>>56!=7 by {}
}

}

verus! {
spec fn since<T>(s:&Machine<T>,id:u8)->Option<ThreadView> {
    if !s.b.cells.dom().contains(id) {None}
    else {match s.b.edges[id] {
        Edge::Taking(c)=>Some(c.end),
        _=>Some(s.b.cells[id].last.end),
    }}
}
spec fn capacity<T>(s:&Machine<T>)->bool {
    forall|i:u8| i<7 && s.b.ledger.auth@[i]!=Phase::Published ==>
        #[trigger] room(&s.fifo,since(s,i))
}
spec fn renew<T>(s:&Machine<T>,id:u8)->bool {
    match s.b.edges[id] {
        Edge::Taking(c)=> s.b.cells.dom().contains(id) && c.after==s.fifo.p &&
            c.op.load_timestamp+1==s.fifo.last,
        _=>false,
    }
}
proof fn preserve_room<T>(a:&Machine<T>,b:&Machine<T>,id:u8)
    requires live(a),live(b),a.b.layout==b.b.layout,
        isolated(&a.b,&b.b,id),
        a.fifo==b.fifo || (prior(a.fifo.p,b.fifo.p,b.fifo.last) &&
            b.fifo.base==a.fifo.base && b.fifo.last==a.fifo.last+1),
        id<7 && b.b.ledger.auth@[id]!=Phase::Published ==> renew(b,id)
            || (a.b.ledger.auth@[id]!=Phase::Published && advances_view(since(a,id),since(b,id))),
    ensures capacity(a) ==> capacity(b),
{
    if capacity(a) {
        assert forall|k:u8| k<7 && b.b.ledger.auth@[k]!=Phase::Published implies
            #[trigger] room(&b.fifo,since(b,k)) by {
            if k==id && renew(b,k) {
                assert(corresponds(&b.b,k));
                if let Edge::Taking(c)=b.b.edges[k] {fresh_room(b,k,c);}
            } else {
                if k!=id {
                    assert(stays(&a.b,&b.b,k));
                    assert(since(a,k)==since(b,k));
                    if let Some(v)=since(a,k) {ThreadView::contains_refl(v);}
                }
                assert(room(&a.fifo,since(a,k)));
                carry_room(a,b,since(a,k),since(b,k),k);
            }
        }
    }
}

proof fn reserve_room<T>(s:&Machine<T>,id:u8,tracked t:&Lease,v:ThreadView)
    requires live(s),capacity(s),held(&s.b.ledger,t,id,Phase::Initialized),
        s.b.cells.dom().contains(id),v.contains(s.b.cells[id].last.end),
        s.b.ledger.auth@[id]==Phase::Initialized,
    ensures room(&s.fifo,Some(v)),
{
    assert(corresponds(&s.b,id));
    assert(room(&s.fifo,since(s,id)));
    carry_room(s,s,since(s,id),Some(v),id);
}
}

verus! {
proof fn transfer_seen<T>(c:Rmw<T>,v:ThreadView)
    requires valid(c),c.order==exchange(),c.start.contains(v),
    ensures c.end.contains(v),
{
    let mid=c.op.intermediate_thread_view;
    ThreadView::contains_strict_contains(c.end,mid);
    ThreadView::contains_trans(c.end,mid,c.start);
    ThreadView::contains_trans(c.end,c.start,v);
}
}
