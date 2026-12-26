// The same conditional as Cell::take returns the non-null pointer's
// unique allocation receipt. The release OR occurs before consuming it.
include!("box_physical.rs");
verus! {
fn reclaim<T>(q:&Physical<T>,mask:&PAtomicWeakU8,id:u8,Tracked(p):Tracked<&mut Pointers<T>>,
    Tracked(s):Tracked<&mut Machine<T>>,Tracked(token):Tracked<Lease>,
    Tracked(vs):Tracked<&mut ViewSeen>,Ghost(take):Ghost<Rmw<*mut T>>)->(out:T)
    requires live(old(s)),capacity(old(s)),mirrors(q,*old(p),&old(s).b),
        mask.loc()==old(s).b.layout.mask,held(&old(s).b.ledger,&token,id,Phase::Claimed),
        valid(take),take.order==exchange(),take.next==ptr_null_mut::<T>(),
        old(s).b.cells[id].last.after==take.before,old(vs)@.contains(take.end),
        match old(s).b.edges[id] {
            Edge::Taking(c)=>take.start.contains(c.end),
            Edge::Aborting=>take.start.contains(old(s).b.cells[id].last.end),
            _=>false,
        },
    ensures live(final(s)),capacity(final(s)),mirrors(q,*final(p),&final(s).b),
        final(s).fifo==old(s).fifo,final(s).word==old(s).word,final(s).bits==old(s).bits|(1u8<<id),
        final(s).b.ledger.auth@[id]==Phase::Free,*final(p)[id].value()==ptr_null_mut::<T>(),
        out==old(s).b.cells[id].value.unwrap().payload.body.value(),
{
    let (ptr,receipt)=remove_ptr::<T>(q,id,Tracked(p),Tracked(&mut *s),Tracked(token),Ghost(take));
    let selected=box_extract!(ptr,receipt).unwrap();
    let ghost before=*s;
    let permission=release_slot::<T>(mask,id,Tracked(&mut *s),selected,Tracked(vs));
    assert forall|k:u8|k<7 implies #[trigger] points(q,*p,&s.b,k) by {
        assert(points(q,*p,&before.b,k));
    }
    consume(ptr,permission)
}
}
