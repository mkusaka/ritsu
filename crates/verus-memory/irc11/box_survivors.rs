// The teardown set is exactly the unclaimed part of the sealed queue.
include!("box_preserve.rs");
verus! {
spec fn kept<T>(r:Run,s:spec_fn(nat)->Machine<T>,i:nat,id:u8)->bool {
    s(0).b.ledger.auth@[id]==Phase::Published
        && forall|j:nat|j<i ==> #[trigger] (r.dispatch)(j)!=Some(id)
}
proof fn outstanding<T>(r:Run,s:spec_fn(nat)->Machine<T>,i:nat,id:u8)
    requires closing(s(0)),forall|j:nat| #[trigger] follows(s(j),s(j+1),(r.dispatch)(j)),
        id<7,kept(r,s,i,id),
    ensures closing(s(i)),s(i).b.ledger.auth@[id]==Phase::Published,
    decreases i,
{
    if i>0 {
        let h=(i-1) as nat;
        assert((r.dispatch)(h)!=Some(id));
        assert(follows(s(h),s(h+1),(r.dispatch)(h)));
        outstanding(r,s,h,id);
        assert(closing_action(s(h).b.ledger.auth@,s(i).b.ledger.auth@,(r.dispatch)(h)));
    }
}

fn finish_run<T>(q:Queue<T>,Tracked(m):Tracked<Machine<T>>,Tracked(p):Tracked<Pointers<T>>,
    Ghost(swaps):Ghost<Map<u8,Rmw<*mut T>>>,Ghost(r):Ghost<Run>,Ghost(s):Ghost<spec_fn(nat)->Machine<T>>,
    Ghost(i):Ghost<nat>)->(out:Vec<Option<T>>)
    requires closing(s(0)),forall|j:nat| #[trigger] follows(s(j),s(j+1),(r.dispatch)(j)),
        m==s(i),settled(&q,m),mirrors(&q.slots,p,&m.b),
        final_events(&m,swaps),
    ensures out.len()==7,
        forall|k:u8|k<7 ==> (#[trigger] out@[k as int]).is_some()==kept(r,s,i,k),
        forall|k:u8|k<7 && #[trigger] kept(r,s,i,k) ==>
            out@[k as int]==expected(&s(0).b,k) && m.b.cells[k]==s(0).b.cells[k]
            && swaps[k].end.contains(s(0).b.cells[k].value.unwrap().initialized),
{
    let result=dispose_balanced(q,Tracked(m),Tracked(p),Ghost(swaps));
    let out=result.2;
    assert forall|k:u8|k<7 implies (#[trigger] out@[k as int]).is_some()==kept(r,s,i,k) by {
        central(&m,k);
        if kept(r,s,i,k) {outstanding(r,s,i,k);}
        if m.b.ledger.auth@[k]==Phase::Published {original(r,s,i,k);}
    }
    assert forall|k:u8|k<7 && #[trigger] kept(r,s,i,k) implies
        out@[k as int]==expected(&s(0).b,k) && m.b.cells[k]==s(0).b.cells[k]
        && swaps[k].end.contains(s(0).b.cells[k].value.unwrap().initialized) by {
        outstanding(r,s,i,k);
        original(r,s,i,k);
        assert(out@[k as int].is_some());
        assert(out@[k as int]==expected(&m.b,k));
        assert(swaps[k].end.contains(m.b.cells[k].value.unwrap().initialized));
    }
    out
}
}
