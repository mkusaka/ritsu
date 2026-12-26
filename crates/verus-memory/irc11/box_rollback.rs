// Failed publication transfers back the original allocation. Other
// consumers may empty the FIFO before rollback reaches the pointer.
include!("box_push.rs");
verus! {
fn rollback_owned<T>(q:&Physical<T>,mask:&PAtomicWeakU8,id:u8,Tracked(p):Tracked<&mut Pointers<T>>,
    Tracked(s):Tracked<&mut Machine<T>>,Tracked(t):Tracked<Lease>,
    Tracked(vs):Tracked<&mut ViewSeen>,Ghost(take):Ghost<Rmw<*mut T>>)->(out:T)
    requires live(old(s)),capacity(old(s)),mirrors(q,*old(p),&old(s).b),
        old(s).word[7]>=8,mask.loc()==old(s).b.layout.mask,old(s).b.cells.dom().contains(id),
        held(&old(s).b.ledger,&t,id,Phase::Initialized),
        valid(take),take.order==exchange(),take.next==ptr_null_mut::<T>(),
        old(s).b.cells[id].last.after==take.before,old(vs)@.contains(take.end),
        take.start.contains(old(s).b.cells[id].last.end),
    ensures live(final(s)),capacity(final(s)),mirrors(q,*final(p),&final(s).b),
        final(s).fifo==old(s).fifo,final(s).word==old(s).word,final(s).bits==old(s).bits|(1u8<<id),
        final(s).b.ledger.auth@[id]==Phase::Free,*final(p)[id].value()==ptr_null_mut::<T>(),
        out==old(s).b.cells[id].value.unwrap().payload.body.value(),
{
    let token=abort_slot::<T>(Ghost(s.word),id,Tracked(&mut *s),Tracked(t));
    proof {unchanged_cells(q,*p,&old(s).b,&s.b);}
    reclaim(q,mask,id,Tracked(p),Tracked(s),token,Tracked(vs),Ghost(take))
}
}
