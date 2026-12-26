// Interfering unconditional swaps can fill older BUSY gaps or append
// to a contiguous run. In neither case can they observe an available
// byte or put a gap into that run before the owner's release.
verus! {
spec fn blocked(p:AtomicPointsTo<u8>,start:nat,tip:nat)->bool {
    &&& p.hist().is_max_timestamp(tip) && start<=tip
    &&& forall|i:nat| start<=i<=tip ==> #[trigger] p.hist().contains_timestamp(i)
    &&& guarded(p,tip+1)
}

proof fn block_start(c:Rmw<u8>,t:nat)
    requires valid(c),c.op.load_timestamp==t,c.next==2,
        c.before.hist().is_max_timestamp(t),guarded(c.before,t),
    ensures blocked(c.after,t+1,t+1),
{
    latest(c.before,c.after,t,t+1,c.next,c.op.store_message_view);
    assert forall|i:nat| i<t+2 && (#[trigger] c.after.hist().get(i)).is_some()
        && c.after.hist().get(i).unwrap().0!=2 implies c.after.hist().contains_timestamp(i+1) by {
        assert(i<=t);
        if i<t {
            assert(c.after.hist().get(i)==c.before.hist().get(i));
            assert(c.before.hist().contains_timestamp(i+1));
        }
    }
}

proof fn block_step(c:Rmw<u8>,start:nat,tip:nat)->(end:nat)
    requires valid(c),c.next==2,blocked(c.before,start,tip),
    ensures blocked(c.after,start,end),c.previous==2,tip<=end<=tip+1,
{
    let t=c.op.load_timestamp;
    assert(c.before.hist().contains_timestamp(t));
    assert(c.before.hist().get(t)==Some((c.previous,c.op.load_message_view)));
    assert(!c.before.hist().contains_timestamp(t+1));
    assert(t<=tip);
    assert(c.previous==2);
    let end=if t==tip {tip+1} else {tip};
    assert(c.after.hist().contains_timestamp(end));
    assert forall|i:nat| #[trigger] c.after.hist().contains_timestamp(i) implies i<=end by {
        if i!=t+1 {assert(c.before.hist().contains_timestamp(i));}
    }
    assert forall|i:nat| start<=i<=end implies #[trigger] c.after.hist().contains_timestamp(i) by {
        if i<=tip {assert(c.before.hist().contains_timestamp(i));}
    }
    assert forall|i:nat| i<end+1 && (#[trigger] c.after.hist().get(i)).is_some()
        && c.after.hist().get(i).unwrap().0!=2 implies c.after.hist().contains_timestamp(i+1) by {
        assert(i!=t+1);
        assert(c.before.hist().get(i)==c.after.hist().get(i));
        assert(c.before.hist().contains_timestamp(i+1));
    }
    end
}

proof fn block_end(c:Rmw<u8>,tag:Publish,t:nat,tip:nat,v:ThreadView)
    requires valid(c),c.order==orders::win(),c.before.hist().is_max_timestamp(t),
        c.before.hist().get(t).unwrap().1==v,guarded(c.before,t),c.previous<2,c.next==2,
        blocked(tag.before,t+1,tip),tag.before.loc()==c.after.loc(),
        tag.start==c.end,committed(tag),
    ensures tag.after.hist().is_max_timestamp(tag.time),tag.time>tip,tag.time>=t+2,
        tag.end.contains(c.start),tag.end.contains(v),tag.end==tag.msg,
        guarded(tag.after,tag.time),tag.after.get_timestamp(tag.end).is_some(),
        tag.after.get_timestamp(tag.end).unwrap()>=tag.time,
{
    latest_claim(c,t,v);
    c.after.get_timestamp_loc(tag.before,c.end);
    assert(t+1<tag.time);
    assert(!tag.before.hist().contains_timestamp(tag.time));
    assert(tip<tag.time);
    latest(tag.before,tag.after,tip,tag.time,tag.value,tag.msg);
    ThreadView::contains_strict_contains(c.end,c.op.intermediate_thread_view);
    ThreadView::contains_trans(c.end,c.op.intermediate_thread_view,c.start);
    ThreadView::contains_strict_contains(tag.end,tag.start);
    ThreadView::contains_trans(tag.end,c.end,c.start);
    ThreadView::contains_trans(tag.end,c.end,v);
    assert forall|i:nat| i<tag.time && (#[trigger] tag.after.hist().get(i)).is_some()
        && tag.after.hist().get(i).unwrap().0!=2 implies tag.after.hist().contains_timestamp(i+1) by {
        assert(tag.before.hist().get(i)==tag.after.hist().get(i));
        history_get_contains_timestamp(tag.before.hist(),i);
        assert(i<=tip);
        assert(tag.before.hist().contains_timestamp(i+1));
    }
}
}
