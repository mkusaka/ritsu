// Recover pointers from their own permissions instead of accepting an
// arbitrary array of values for the final seven destructive exchanges.
include!("box_drain.rs");
verus! {
spec fn pending_cells<T>(cells:Seq<PCell<*mut T>>,p:Pointers<T>,b:&Board<T>)->bool {
    forall|i:u8|i<cells.len() ==> #[trigger] p.dom().contains(i)
        && p[i].id()==cells[i as int].id() && *p[i].value()==current(b,i)
}

fn extract_all<T>(q:Physical<T>,Tracked(tokens):Tracked<Pointers<T>>,Ghost(b):Ghost<Board<T>>)
    ->(out:[*mut T;7])
    requires mirrors(&q,tokens,&b),
    ensures forall|i:u8|i<7 ==> #[trigger] out@[i as int]==current(&b,i),
{
    let mut raw=[core::ptr::null_mut::<T>();7];
    assert forall|i:u8|i<7 implies #[trigger] tokens.dom().contains(i)
        && tokens[i].id()==q.cells[i as int].id() && *tokens[i].value()==current(&b,i) by {
        assert(points(&q,tokens,&b,i));
    }
    assert(pending_cells(q.cells@,tokens,&b));
    let mut cells=q.cells;
    let tracked mut held=tokens;
    while cells.len()>0
        invariant cells.len()<=7,
            pending_cells(cells@,held,&b),
            forall|i:u8|cells.len()<=i<7 ==> #[trigger] raw@[i as int]==current(&b,i),
        decreases cells.len(),
    {
        let ghost previous=held;
        let cell=cells.pop().unwrap();
        let id=cells.len() as u8;
        assert(previous.dom().contains(id));
        let tracked receipt=held.tracked_remove(id);
        let ptr=cell.into_inner(Tracked(receipt));
        raw[id as usize]=ptr;
        assert forall|i:u8|i<cells.len() implies #[trigger] held.dom().contains(i)
            && held[i].id()==cells[i as int].id() && *held[i].value()==current(&b,i) by {
            assert(previous.dom().contains(i));
            assert(held[i]==previous[i]);
        }
    }
    raw
}
}

verus! {
fn destroy_owned<T>(q:Queue<T>,Tracked(s):Tracked<Machine<T>>,Tracked(p):Tracked<Pointers<T>>,
    Ghost(swaps):Ghost<Map<u8,Rmw<*mut T>>>)->(out:(u8,u64,Vec<Option<T>>))
    requires live(&s),s.b.layout==layout(&q),mirrors(&q.slots,p,&s.b),
        forall|id:u8|id<7 ==> #[trigger] swaps.dom().contains(id)
            && destructive(&s.b,id,swaps[id]),
    ensures out.0==s.bits,out.1==spec_u64_from_le_bytes(s.word@),out.2.len()==7,
        forall|i:int|0<=i<7 ==> #[trigger] out.2@[i]==expected(&s.b,i as u8),
        forall|id:u8|id<7 ==> ((#[trigger] out.2@[id as int]).is_some()==(s.b.ledger.auth@[id]==Phase::Published)),
        forall|id:u8|id<7 && expected(&s.b,id).is_some() ==>
            (#[trigger] swaps[id]).end.contains(s.b.cells[id].value.unwrap().initialized),
{
    let (mask,_,Ghost(m))=q.mask.into_inner(Tracked(s.mask.p));
    let (fifo,_,Ghost(f))=q.fifo.into_inner(Tracked(s.fifo.p));
    proof {
        terminal_value(&s.mask,s.bits,m);
        terminal_value(&s.fifo,spec_u64_from_le_bytes(s.word@),f);
    }
    let raw=extract_all(q.slots,Tracked(p),Ghost(s.b));
    assert forall|id:u8|id<7 implies #[trigger] swaps.dom().contains(id)
        && final_swap(&s.b,id,raw@[id as int],swaps[id]) by {
        assert(raw@[id as int]==current(&s.b,id));
        assert(swaps.dom().contains(id));
        classify(&s.b,id,swaps[id].previous,swaps[id]);
    }
    (mask,fifo,teardown(raw,Tracked(s.b),Ghost(swaps)))
}
}
