// After Owner::drop has closed a lane, only that owner can remove
// entries. From the owner's close or preceding drain, the next Acquire
// must see the same word if no further modification has occurred.
include!("worker_sweep.rs");
verus! {
spec fn observed_last(c:Rmw<u64>,r:ClosedInbox,word:u64)->bool {
    &&& valid(c) && c.order==commit()
    &&& c.before.hist().is_max_timestamp(c.op.load_timestamp)
    &&& c.after==r.points && r.before.contains(c.end)
    &&& spec_u64_to_le_bytes(c.next)[7]>=8
    &&& load_acquire(r.points,r.before,r.after,word,r.timestamp,r.msg)
}

proof fn latest_close(c:Rmw<u64>,r:ClosedInbox,word:u64)
    requires observed_last(c,r,word),
    ensures r.timestamp==c.op.load_timestamp+1,word==c.next,
        r.points.hist().is_max_timestamp(r.timestamp),
        r.after.contains(c.start),spec_u64_to_le_bytes(word)[7]>=8,
{
    let ts=c.op.load_timestamp+1;
    let h=c.before.hist();
    history_insert_contains_inserted_timestamp(h,ts,c.next,c.op.store_message_view);
    assert forall|n:nat| #[trigger] c.after.hist().contains_timestamp(n) implies n<=ts by {
        history_insert_contains_timestamp_cases(h,ts,c.next,c.op.store_message_view,n);
    }
    r.points.get_timestamp_monotonic(r.before,c.end);
    assert(r.timestamp>=ts);
    assert(r.points.hist().contains_timestamp(r.timestamp));
    retained(c);
    ThreadView::contains_trans(r.before,c.end,c.start);
    ThreadView::contains_trans(r.after,r.before,c.start);
}

proof fn no_drain_retry(c:Rmw<u64>,r:ClosedInbox,word:u64,a:retry::Attempt<u64>)
    requires observed_last(c,r,word),cfg!(stale_compare_control) || a.expected==word,a.points==r.points,
        a.start.contains(r.after),a.order==refresh_order(),
    ensures !retry::missed(a),
{
    latest_close(c,r,word);
    if retry::missed(a) {
        a.points.get_timestamp_monotonic(a.start,r.after);
        assert(a.points.hist().contains_timestamp(a.op.load_timestamp));
        assert(a.op.load_timestamp==r.timestamp);
    }
}
}

verus! {
spec fn possible_miss(a:Option<retry::Attempt<u64>>,r:ClosedInbox,word:u64)->bool {
    match a {
        None=>true,
        Some(m)=>retry::missed(m) && m.expected==word && m.points==r.points
            && m.start.contains(r.after) && m.order==refresh_order(),
    }
}

// A preceding close or drain RMW sets the lower bound on the load.
// A strong compare_exchange against the same word cannot then fail.
fn stable_probe(b:[u8;8],word:u64,cursor:usize,lanes:usize,Ghost(p):Ghost<pick::Board>,
        Ghost(s):Ghost<Sweep>,Ghost(c):Ghost<Rmw<u64>>,Ghost(r):Ghost<ClosedInbox>,
        Ghost(a):Ghost<Option<retry::Attempt<u64>>>)->(out:(usize,Option<u8>,u64))
    requires cursor==s.cursor,lanes==s.sizes.len(),bounded_lanes(s),
        pick::live(b,p),word==vstd::bytes::spec_u64_from_le_bytes(b@),
        observed_last(c,r,word),possible_miss(a,r,word),s.sizes[s.cursor]==rows(c.next).len(),
    ensures a.is_none(),word==c.next,pick::sealed(b),
        visited(s,view_after(s,out.0,out.1.is_some())),
        out.1.is_some()==(s.sizes[s.cursor]>0),
        out.1.is_some() ==> rows(out.2).len()+1==s.sizes[s.cursor],
{
    proof {
        assert(snapshot()==Ordering::Acquire);
        latest_close(c,r,word);
        pick::seen_sealed(b,p);
        if let Some(m)=a {no_drain_retry(c,r,word,m);}
    }
    sweep_probe(b,word,cursor,lanes,Ghost(p),Ghost(s))
}
}
