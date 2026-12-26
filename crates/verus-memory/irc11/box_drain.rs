// Exclusive destruction has no external reservations, unpublished
// values or in-flight claims. Every swap is destructive, even on a
// never-used cell. Collect the values to witness individual Drop inputs.
include!("box_retire.rs");

verus! {
spec fn expected<T>(b:&Board<T>,id:u8)->Option<T> {
    if b.cells.dom().contains(id) && b.cells[id].value.is_some() {
        Some(b.cells[id].value.unwrap().payload.body.value())
    } else {None}
}

spec fn destructive<T>(b:&Board<T>,id:u8,t:Rmw<*mut T>)->bool {
    &&& id<7 && pooled(b.ledger.auth@[id])
    &&& valid(t) && t.order==exchange() && t.before.loc()==b.layout.slots[id]
    &&& t.next==ptr_null_mut::<T>()
    &&& if b.cells.dom().contains(id) {
        t.before==b.cells[id].last.after && t.start.contains(b.cells[id].last.end)
    } else {
        exists|base:nat,msg:ThreadView| #[trigger] t.before.hist().is_singleton(base,(ptr_null_mut::<T>(),msg))
    }
}

spec fn final_swap<T>(b:&Board<T>,id:u8,p:*mut T,t:Rmw<*mut T>)->bool {
    destructive(b,id,t) && t.previous==p
}

proof fn classify<T>(b:&Board<T>,id:u8,p:*mut T,t:Rmw<*mut T>)
    requires ready(b),destructive(b,id,t),p==t.previous,
    ensures p==current(b,id),(p.addr()!=0)==expected(b,id).is_some(),
        (p.addr()!=0)==(b.ledger.auth@[id]==Phase::Published),
        p.addr()!=0 ==> b.cells.dom().contains(id) && b.cells[id].value.is_some()
            && occupied(&b.cells[id].value.unwrap()) && adjacent(b.cells[id].value.unwrap().put,t),
{
    assert(aligned(&b.ledger,b.cells,b.layout,id));
    if b.cells.dom().contains(id) {
        next_pointer(b.cells[id].last,t);
    } else {
        let (base,msg)=choose|base:nat,msg:ThreadView|
            #[trigger] t.before.hist().is_singleton(base,(ptr_null_mut::<T>(),msg));
        first_swap(t,base,msg);
    }
}

spec fn matches_raw<T>(b:&Board<T>,raw:[*mut T;7],swaps:Map<u8,Rmw<*mut T>>)->bool {
    forall|id:u8|id<7 ==> #[trigger] swaps.dom().contains(id)
        && final_swap(b,id,raw@[id as int],swaps[id])
}

fn teardown<T>(raw:[*mut T;7],Tracked(b):Tracked<Board<T>>,Ghost(swaps):Ghost<Map<u8,Rmw<*mut T>>>)
    ->(out:Vec<Option<T>>)
    requires ready(&b),matches_raw(&b,raw,swaps),
    ensures out.len()==7,forall|i:int|0<=i<7 ==> #[trigger] out@[i]==expected(&b,i as u8),
        forall|id:u8|id<7 && expected(&b,id).is_some() ==>
            (#[trigger] swaps[id]).end.contains(b.cells[id].value.unwrap().initialized),
        forall|id:u8|id<7 ==> ((#[trigger] out@[id as int]).is_some()==(b.ledger.auth@[id]==Phase::Published)),
{
    let ghost board=b;
    let tracked mut cells=b.cells;
    let mut out=Vec::<Option<T>>::new();
    let mut i=0usize;
    while i<7
        invariant i<=7,out.len()==i,ready(&board),
            matches_raw(&board,raw,swaps),
            forall|id:u8|i<=id<7 && #[trigger] board.cells.dom().contains(id)
                ==> cells.dom().contains(id) && cells[id]==board.cells[id],
            forall|id:u8|id<i && expected(&board,id).is_some() ==>
                (#[trigger] swaps[id]).end.contains(board.cells[id].value.unwrap().initialized)
                && !cells.dom().contains(id),
            forall|j:int|0<=j<i ==> #[trigger] out@[j]==expected(&board,j as u8)
                && out@[j].is_some()==(board.ledger.auth@[j as u8]==Phase::Published),
        decreases 7-i,
    {
        let p=raw[i];
        let id=i as u8;
        assert(swaps.dom().contains(id));
        proof {classify(&board,id,p,swaps[id]);}
        let recovered=if let Some(value)=box_extract!(p,p) {
            let tracked c=cells.tracked_remove(id);
            let tracked v=c.value.tracked_unwrap();
            Some(claim(value,Tracked(v),Ghost(swaps[id])))
        } else {None};
        out.push(recovered);
        i+=1;
    }
    assert(i==7);
    out
}
}
