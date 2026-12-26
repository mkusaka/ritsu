// A closed run that services outstanding rights reaches a cut where
// the owner can dismantle the queue without any payload destruction.
include!("box_build.rs");
verus! {
spec fn service<T>(q:&Queue<T>,r:Run,s:spec_fn(nat)->Machine<T>)->bool {
    &&& closing(s(0)) && s(0).b.layout==layout(q)
    &&& forall|i:nat| #[trigger] follows(s(i),s(i+1),(r.dispatch)(i))
    &&& forall|i:nat| #[trigger] (r.states)(i)==s(i).b.ledger.auth@
    &&& forall|i:nat| #[trigger] fair(r,i)
}

spec fn disposable<T>(q:&Queue<T>,s:Machine<T>)->bool {
    closing(s) && empty(s) && s.b.layout==layout(q)
}

proof fn quiescence<T>(q:&Queue<T>,r:Run,s:spec_fn(nat)->Machine<T>)->(end:nat)
    requires service(q,r,s),
    ensures forall|i:nat|i>=end ==> #[trigger] disposable(q,s(i)),
{
    let end=eventually_empty(r,s);
    assert forall|i:nat|i>=end implies #[trigger] disposable(q,s(i)) by {
        persistent(r,s,i);
        assert(complete_state(s,i));
    }
    end
}

fn retire<T>(q:Queue<T>,Tracked(s):Tracked<Machine<T>>,Tracked(p):Tracked<Pointers<T>>)
    ->(out:(u8,u64,usize))
    requires disposable(&q,s),mirrors(&q.slots,p,&s.b),
    ensures out.0==255,out.1==spec_u64_from_le_bytes(s.word@),out.2==7,
        s.word[7]==8,forall|i:u8|i<7 ==> *#[trigger] p[i].value()==ptr_null_mut::<T>(),
{
    assert forall|i:u8|i<7 implies *#[trigger] p[i].value()==ptr_null_mut::<T>() by {
        assert(points(&q.slots,p,&s.b,i));
        if s.b.cells.dom().contains(i) {assert(s.b.cells[i].last.next==ptr_null_mut::<T>());}
    }
    dispose_empty(q.slots,q.mask,q.fifo,Tracked(s),Tracked(p))
}
}
