// After fair drainage there is no remaining allocation in a cell.
// The caller takes exclusive ownership of the physical queue here.
include!("box_deliver.rs");
verus! {
proof fn terminal_value<V>(h:&History<V>,v:V,t:nat)
    requires frontier(h.p,h.base,h.last,v),h.p.hist().is_max_timestamp(t),
    ensures t==h.last,h.p.hist().value(t)==v,
{
    assert(h.p.hist().contains_timestamp(h.last));
    assert(h.p.hist().contains_timestamp(t));
    assert(t==h.last);
}

proof fn pop_cell<T>(cells:Seq<PCell<*mut T>>,p:Pointers<T>,id:u8)
    requires clear_prefix(cells,p),cells.len()==id+1,
    ensures clear_prefix(cells.drop_last(),p.remove(id)),blank(cells,p,id),
{
    assert forall|i:u8|i<cells.drop_last().len() implies #[trigger] blank(cells.drop_last(),p.remove(id),i) by {
        assert(blank(cells,p,i));
    }
}

fn dispose_empty<T>(q:Physical<T>,mask:PAtomicWeakU8,fifo:PAtomicWeakU64,
    Tracked(s):Tracked<Machine<T>>,Tracked(tokens):Tracked<Pointers<T>>)->(out:(u8,u64,usize))
    requires closing(s),empty(s),mirrors(&q,tokens,&s.b),
        mask.loc()==s.b.layout.mask,fifo.loc()==s.b.layout.fifo,
    ensures out.0==255,out.1==spec_u64_from_le_bytes(s.word@),out.2==7,
{
    let (bits,_,Ghost(m))=mask.into_inner(Tracked(s.mask.p));
    let (word,_,Ghost(f))=fifo.into_inner(Tracked(s.fifo.p));
    proof {
        terminal_value(&s.mask,s.bits,m);
        terminal_value(&s.fifo,spec_u64_from_le_bytes(s.word@),f);
    }
    assert forall|i:u8|i<q.cells.len() implies #[trigger] blank(q.cells@,tokens,i) by {
        assert(points(&q,tokens,&s.b,i));
        if s.b.cells.dom().contains(i) {assert(s.b.cells[i].last.next==ptr_null_mut::<T>());}
    }
    let mut cells=q.cells;
    let tracked mut held=tokens;
    let mut disposed=0usize;
    while cells.len()>0
        invariant cells.len()+disposed==7,
            clear_prefix(cells@,held),
            forall|i:u8|i<7 && i>=cells.len() ==> !#[trigger] held.dom().contains(i),
        decreases cells.len(),
    {
        let ghost prior=cells@;
        let ghost previous=held;
        let cell=cells.pop().unwrap();
        let id=cells.len() as u8;
        proof {pop_cell(prior,previous,id);}
        let tracked receipt=held.tracked_remove(id);
        assert(held==previous.remove(id));
        let ptr=cell.into_inner(Tracked(receipt));
        assert(ptr.addr()==0);
        disposed+=1;
    }
    (bits,word,disposed)
}
}
