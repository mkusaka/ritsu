// Project a successful delivery back to the sealed snapshot even
// after transfer of the claim and unrelated actions on other slots.
include!("box_release_progress.rs");
verus! {
fn drain_return<T>(q:&Queue<T>,id:u8,Tracked(p):Tracked<&mut Pointers<T>>,
    Tracked(m):Tracked<&mut Machine<T>>,Tracked(d):Tracked<Delivery<T>>,
    Tracked(vs):Tracked<&mut ViewSeen>,Ghost(take):Ghost<Rmw<*mut T>>,
    Ghost(r):Ghost<Run>,Ghost(s):Ghost<spec_fn(nat)->Machine<T>>,Ghost(i):Ghost<nat>)->(out:T)
    requires closing(*old(m)),capacity(old(m)),mirrors(&q.slots,*old(p),&old(m).b),
        old(m).b.layout==layout(q),assigned(&old(m).b,id,&d),
        valid(take),take.order==exchange(),take.next==ptr_null_mut::<T>(),
        d.cell.last.after==take.before,old(vs)@.contains(take.end),take.start.contains(d.winner.end),
        closing(s(0)),forall|j:nat| #[trigger] follows(s(j),s(j+1),(r.dispatch)(j)),
        kept(r,s,i,id),d.cell==s(0).b.cells[id],(r.dispatch)(i)==Some(id),
    ensures closing(*final(m)),capacity(final(m)),mirrors(&q.slots,*final(p),&final(m).b),
        final(m).b.layout==layout(q),released_cell(*old(m),*final(m),id,take),
        debt(final(m).b.ledger.auth@)+2==debt(old(m).b.ledger.auth@),
        Some(out)==expected(&s(0).b,id),*final(p)[id].value()==ptr_null_mut::<T>(),
        forall|j:nat|i<j ==> !#[trigger] kept(r,s,j,id),
{
    proof {
        outstanding(r,s,i,id);
        original(r,s,i,id);
    }
    let out=deliver(&q.slots,&q.mask,id,Tracked(p),Tracked(&mut *m),Tracked(d),Tracked(vs),Ghost(take));
    proof {
        returned_progress(*old(m),*m,id,take);
        assert forall|j:nat|i<j implies !#[trigger] kept(r,s,j,id) by {
            loses_slot(r,s,id,i,j);
        }
    }
    out
}
}
