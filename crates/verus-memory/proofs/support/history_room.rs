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

proof fn keep_room(a:&History<u64>,b:&History<u64>,v:Option<ThreadView>,w:Option<ThreadView>)
    requires a.p.loc()==b.p.loc(),room(a,v),advances_view(v,w),
        *a==*b || (prior(a.p,b.p,b.last) && b.base==a.base && b.last==a.last+1),
        b.p.hist().get(b.last).unwrap().0>>56!=7,
    ensures room(b,w),
{
    assert forall|i:nat| b.base<=i<=b.last implies past(b,w,i)
        || (#[trigger] b.p.hist().get(i)).unwrap().0>>56!=7 by {
        if i<b.last {
            assert(a.p.hist().get(i)==b.p.hist().get(i));
            if past(a,v,i) {later(a,b,v,w,i);}
        }
    }
}

proof fn claim_room(h:&History<u64>,c:Rmw<u64>)
    requires c.after==h.p,c.op.load_timestamp+1==h.last,valid(c),c.order==commit(),
        h.p.hist().get(h.last).unwrap().0>>56!=7,
    ensures room(h,Some(c.end)),
{
    assert forall|i:nat| h.base<=i<=h.last implies past(h,Some(c.end),i)
        || (#[trigger] h.p.hist().get(i)).unwrap().0>>56!=7 by {
        if i<h.last {assert(past(h,Some(c.end),i));}
    }
}
}
