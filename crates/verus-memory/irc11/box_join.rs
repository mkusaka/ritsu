// Returning exclusive ownership must join outstanding producers and
// consumers. A single view dominating the two frontiers suffices.
include!("box_owned.rs");
verus! {
spec fn joined<T>(s:&Machine<T>,v:ThreadView)->bool {
    &&& v.contains(msg(&s.mask)) && v.contains(msg(&s.fifo))
    &&& forall|i:u8|i<7 ==> #[trigger] s.b.ledger.central@.dom().contains(i)
}

spec fn final_event<T>(b:&Board<T>,id:u8,t:Rmw<*mut T>,v:ThreadView)->bool {
    &&& valid(t) && t.order==exchange() && t.before.loc()==b.layout.slots[id]
    &&& t.start.contains(v) && t.next==ptr_null_mut::<T>()
    &&& if b.cells.dom().contains(id) {t.before==b.cells[id].last.after}
        else {exists|base:nat,msg:ThreadView| #[trigger] t.before.hist().is_singleton(base,(ptr_null_mut::<T>(),msg))}
}

proof fn joined_slot<T>(s:&Machine<T>,id:u8,t:Rmw<*mut T>,v:ThreadView)
    requires live(s),joined(s,v),id<7,final_event(&s.b,id,t,v),
    ensures destructive(&s.b,id,t),
{
    assert(s.b.ledger.central@.dom().contains(id));
    assert(pooled(s.b.ledger.auth@[id]));
    if s.b.cells.dom().contains(id) {
        let end=s.b.cells[id].last.end;
        if s.b.ledger.auth@[id]==Phase::Free {
            assert(msg(&s.mask).contains(end));
            ThreadView::contains_trans(v,msg(&s.mask),end);
        } else {
            assert(msg(&s.fifo).contains(end));
            ThreadView::contains_trans(v,msg(&s.fifo),end);
        }
        ThreadView::contains_trans(t.start,v,end);
    }
}

fn joined_drop<T>(q:Queue<T>,Tracked(s):Tracked<Machine<T>>,Tracked(p):Tracked<Pointers<T>>,
    Ghost(v):Ghost<ThreadView>,Ghost(swaps):Ghost<Map<u8,Rmw<*mut T>>>)->(out:(u8,u64,Vec<Option<T>>))
    requires live(&s),s.b.layout==layout(&q),mirrors(&q.slots,p,&s.b),joined(&s,v),
        forall|i:u8|i<7 ==> #[trigger] swaps.dom().contains(i) && final_event(&s.b,i,swaps[i],v),
    ensures out.0==s.bits,out.1==spec_u64_from_le_bytes(s.word@),out.2.len()==7,
        forall|i:int|0<=i<7 ==> #[trigger] out.2@[i]==expected(&s.b,i as u8),
        forall|i:u8|i<7 ==> ((#[trigger] out.2@[i as int]).is_some()==(s.b.ledger.auth@[i]==Phase::Published)),
        forall|i:u8|i<7 && expected(&s.b,i).is_some() ==>
            (#[trigger] swaps[i]).end.contains(s.b.cells[i].value.unwrap().initialized),
{
    assert forall|id:u8|id<7 implies #[trigger] swaps.dom().contains(id)
        && destructive(&s.b,id,swaps[id]) by {
        assert(swaps.dom().contains(id));
        joined_slot(&s,id,swaps[id],v);
    }
    destroy_owned(q,Tracked(s),Tracked(p),Ghost(swaps))
}
}
