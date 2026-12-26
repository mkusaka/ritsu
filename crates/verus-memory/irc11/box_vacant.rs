// A producer's own outstanding reservation excludes a stale full
// observation only when it has acquired every prior use of that cell.
include!("box_poll.rs");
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

fn submit_snapshot<T>(a:&PAtomicWeakU64,Tracked(s):Tracked<&Machine<T>>,Tracked(vs):Tracked<&mut ViewSeen>)
    ->(out:[u8;8])
    requires live(s),a.loc()==s.b.layout.fifo,room(&s.fifo,Some(old(vs)@)),
    ensures out[7]!=7,out[7]<8 ==> packed::writable(out),out[7]>=8 ==> s.word[7]>=8,
{
    let (seen,Ghost(t))=observe::<T>(a,Tracked(s),Tracked(vs));
    proof {
        assert(!past(&s.fifo,Some(old(vs)@),t));
        assert(s.fifo.p.hist().get(t).unwrap().0>>56!=7);
        if seen[7]<8 {packed::open_room(seen);}
    }
    seen
}
}
