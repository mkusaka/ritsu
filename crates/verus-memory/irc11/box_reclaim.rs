// The same conditional as Cell::take returns the non-null pointer's
// unique allocation receipt. The release OR occurs before consuming it.
include!("box_physical.rs");
verus! {
spec fn release_cut<T>(a:Machine<T>,b:Machine<T>,id:u8,take:Rmw<*mut T>,mid:Machine<T>)->bool {
    &&& follows(a,mid,Some(id)) && follows(mid,b,Some(id))
    &&& mid.b.ledger.auth@[id]==Phase::Returned && mid.b.cells[id].last==take
    &&& mid.mask==a.mask && mid.fifo==a.fifo && mid.word==a.word && mid.bits==a.bits
}

spec fn released_cell<T>(a:Machine<T>,b:Machine<T>,id:u8,take:Rmw<*mut T>)->bool {
    &&& a.b.ledger.auth@[id]==Phase::Claimed && b.b.ledger.auth@[id]==Phase::Free
    &&& a.b.layout==b.b.layout
    &&& exists|mid:Machine<T>| #[trigger] release_cut(a,b,id,take,mid)
}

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
    ensures released_cell(*old(s),*final(s),id,take),live(final(s)),capacity(final(s)),mirrors(q,*final(p),&final(s).b),
        final(s).fifo==old(s).fifo,final(s).word==old(s).word,final(s).bits==old(s).bits|(1u8<<id),
        final(s).b.ledger.auth@[id]==Phase::Free,*final(p)[id].value()==ptr_null_mut::<T>(),
        out==old(s).b.cells[id].value.unwrap().payload.body.value(),
{
    proof {token.agree(&s.b.ledger.auth);}
    let selected:Tracked<Detached<T>>;
    let permission:Tracked<RawBox<T>>;
    let ghost before:Machine<T>;
    let ptr=release_transport!(
        verus_exec_expr!({
            let (ptr,receipt)=remove_ptr::<T>(q,id,Tracked(p),Tracked(&mut *s),Tracked(token),Ghost(take));
            selected=box_extract!(ptr,receipt).unwrap();
            proof {before=*s;}
            ptr
        }),
        verus_exec_expr!({
            permission=release_slot::<T>(mask,id,Tracked(&mut *s),selected,Tracked(vs));
        })
    );
    assert forall|k:u8|k<7 implies #[trigger] points(q,*p,&s.b,k) by {
        assert(points(q,*p,&before.b,k));
    }
    assert(release_cut(*old(s),*s,id,take,before));
    consume(ptr,permission)
}
}
