// The owner learns the two frontier messages directly by consuming
// the words. Projecting to the latest entries avoids any dependence
// on nondeterministic views returned for older history entries.
include!("box_join.rs");
verus! {
spec fn boundary<T>(s:&Machine<T>)->ThreadView {
    msg(&s.mask).join(msg(&s.fifo))
}
proof fn frontier_view<V>(h:&History<V>,tracked v:ViewSeen)->(tracked out:ViewSeen)
    requires h.p.hist().contains_timestamp(h.last),
        forall|i:nat| #[trigger] h.p.hist().contains_timestamp(i) ==> v@.contains(h.p.hist().thread_view(i)),
    ensures out@==msg(h),
{
    assert(v@.contains(h.p.hist().thread_view(h.last)));
    v.weaken(msg(h))
}

fn finish_owned<T>(q:Queue<T>,Tracked(s):Tracked<Machine<T>>,Tracked(p):Tracked<Pointers<T>>,
    Ghost(swaps):Ghost<Map<u8,Rmw<*mut T>>>)->(out:(u8,u64,Vec<Option<T>>,Tracked<ViewSeen>))
    requires live(&s),s.b.layout==layout(&q),mirrors(&q.slots,p,&s.b),
        forall|i:u8|i<7 ==> #[trigger] s.b.ledger.central@.dom().contains(i),
        forall|i:u8|i<7 ==> #[trigger] swaps.dom().contains(i) && final_event(&s.b,i,swaps[i],boundary(&s)),
    ensures out.0==s.bits,out.1==spec_u64_from_le_bytes(s.word@),out.2.len()==7,
        out.3@@==boundary(&s),joined(&s,out.3@@),
        forall|i:int|0<=i<7 ==> #[trigger] out.2@[i]==expected(&s.b,i as u8),
        forall|i:u8|i<7 ==> ((#[trigger] out.2@[i as int]).is_some()==(s.b.ledger.auth@[i]==Phase::Published)),
        forall|i:u8|i<7 && expected(&s.b,i).is_some() ==>
            (#[trigger] swaps[i]).end.contains(s.b.cells[i].value.unwrap().initialized),
{
    let (mask,Tracked(a),Ghost(m))=q.mask.into_inner(Tracked(s.mask.p));
    let (fifo,Tracked(b),Ghost(f))=q.fifo.into_inner(Tracked(s.fifo.p));
    let tracked seen;
    proof {
        terminal_value(&s.mask,s.bits,m);
        terminal_value(&s.fifo,spec_u64_from_le_bytes(s.word@),f);
        let tracked mv=frontier_view(&s.mask,a);
        let tracked fv=frontier_view(&s.fifo,b);
        seen=mv.join(fv);
        ThreadView::join_contains(msg(&s.mask),msg(&s.fifo));
        assert(joined(&s,seen@));
    }
    let raw=extract_all(q.slots,Tracked(p),Ghost(s.b));
    assert forall|i:u8|i<7 implies #[trigger] swaps.dom().contains(i)
        && final_swap(&s.b,i,raw@[i as int],swaps[i]) by {
        assert(swaps.dom().contains(i));
        joined_slot(&s,i,swaps[i],seen@);
        classify(&s.b,i,swaps[i].previous,swaps[i]);
        assert(raw@[i as int]==current(&s.b,i));
    }
    (mask,fifo,teardown(raw,Tracked(s.b),Ghost(swaps)),Tracked(seen))
}
}
