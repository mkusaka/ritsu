// Seven independent tag histories and typed permissions are indexed by
// the same slot lease that guards admission and publication.
include!("inline_finish.rs");
include!("../proofs/support/slot_ledger.rs");
verus! {
type Seats<T>=Map<u8,Right<T>>;
tracked struct Table<T> {
    tracked ledger:Ledger,
    tracked seats:Seats<T>,
}
spec fn attached<T>(q:Seq<Slot<T>>,p:Seats<T>,id:u8)->bool {
    p.dom().contains(id) && owns(&q[id as int],&p[id])
}
spec fn matches<T>(q:Seq<Slot<T>>,t:&Table<T>,id:u8)->bool {
    attached(q,t.seats,id) && t.seats[id].data.value().is_some()==resident(t.ledger.auth@[id])
}
spec fn complete<T>(q:Seq<Slot<T>>,t:&Table<T>)->bool {
    q.len()==7 && sound(&t.ledger) && forall|i:u8|i<7 ==> #[trigger] matches(q,t,i)
}
spec fn initial<T>(q:Seq<Slot<T>>,p:Seats<T>,v:ThreadView)->bool {
    forall|i:u8|i<q.len() ==> #[trigger] attached(q,p,i)
        && p[i].data.value().is_none() && v.contains(p[i].view)
}

proof fn grow<T>(q:Seq<Slot<T>>,p:Seats<T>,v:ThreadView,c:Slot<T>,r:Right<T>,i:u8)
    requires initial(q,p,v),q.len()==i,i<7,owns(&c,&r),r.data.value().is_none(),
    ensures initial(q.push(c),p.insert(i,r),v.join(r.view)),
{
    ThreadView::join_contains(v,r.view);
    let b=q.push(c);
    let s=p.insert(i,r);
    assert forall|j:u8|j<b.len() implies #[trigger] attached(b,s,j)
        && s[j].data.value().is_none() && v.join(r.view).contains(s[j].view) by {
        if j!=i {
            assert(attached(q,p,j));
            ThreadView::contains_trans(v.join(r.view),v,p[j].view);
        }
    }
}

fn new_board<T>()->(out:(Vec<Slot<T>>,Tracked<Table<T>>,Tracked<ViewSeen>))
    ensures complete(out.0@,&out.1@),initial(out.0@,out.1@.seats,out.2@@),
        out.1@.ledger.auth@==Map::<u8,Phase>::new(set![0u8,1,2,3,4,5,6],|_i:u8|Phase::Free),
        forall|i:u8|i<7 ==> #[trigger] out.1@.ledger.auth@[i]==Phase::Free,
{
    let mut q=Vec::new();
    let tracked mut p=Map::<u8,Right<T>>::tracked_empty();
    let tracked mut seen=ViewSeen::new();
    while q.len()<7
        invariant q.len()<=7,initial(q@,p,seen@),
        decreases 7-q.len(),
    {
        let id=q.len() as u8;
        let (cell,Tracked(r),Tracked(v))=slot::<T>();
        proof {
            grow(q@,p,seen@,cell,r,id);
            let ghost prev=p;
            p.tracked_insert(id,r);
            assert(p==prev.insert(id,r));
            seen=seen.join(v);
        }
        q.push(cell);
    }
    let ghost free=Map::<u8,Phase>::new(set![0u8,1,2,3,4,5,6],|_id:u8|Phase::Free);
    assert forall|i:u8|i<7 implies free.dom().contains(i) && pooled(#[trigger] free[i]) by {}
    let tracked ledger=begin(free);
    let tracked t=Table{ledger,seats:p};
    assert forall|i:u8|i<7 implies #[trigger] matches(q@,&t,i) by {
        assert(attached(q@,p,i));
        assert(free[i]==Phase::Free);
    }
    (q,Tracked(t),Tracked(seen))
}
}
