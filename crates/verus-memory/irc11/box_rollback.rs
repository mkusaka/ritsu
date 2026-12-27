// Failed publication transfers back the original allocation. Other
// consumers may empty the FIFO before rollback reaches the pointer.
include!("box_push.rs");
verus! {
spec fn rollback_trace<T>(a:Machine<T>,b:Machine<T>,id:u8,take:Rmw<*mut T>,claimed:Machine<T>)->bool {
    follows(a,claimed,Some(id)) && released_cell(claimed,b,id,take)
}

fn rollback_owned<T>(q:&Physical<T>,mask:&PAtomicWeakU8,id:u8,Tracked(p):Tracked<&mut Pointers<T>>,
    Tracked(s):Tracked<&mut Machine<T>>,Tracked(t):Tracked<Lease>,
    Tracked(vs):Tracked<&mut ViewSeen>,Ghost(take):Ghost<Rmw<*mut T>>)->(out:T)
    requires live(old(s)),capacity(old(s)),mirrors(q,*old(p),&old(s).b),
        old(s).word[7]>=8,mask.loc()==old(s).b.layout.mask,old(s).b.cells.dom().contains(id),
        held(&old(s).b.ledger,&t,id,Phase::Initialized),
        valid(take),take.order==exchange(),take.next==ptr_null_mut::<T>(),
        old(s).b.cells[id].last.after==take.before,old(vs)@.contains(take.end),
        take.start.contains(old(s).b.cells[id].last.end),
    ensures exists|m:Machine<T>| #[trigger] rollback_trace(*old(s),*final(s),id,take,m),
        live(final(s)),capacity(final(s)),mirrors(q,*final(p),&final(s).b),
        final(s).fifo==old(s).fifo,final(s).word==old(s).word,final(s).bits==old(s).bits|(1u8<<id),
        final(s).b.ledger.auth@[id]==Phase::Free,*final(p)[id].value()==ptr_null_mut::<T>(),
        out==old(s).b.cells[id].value.unwrap().payload.body.value(),
{
    let token=abort_slot::<T>(Ghost(s.word),id,Tracked(&mut *s),Tracked(t));
    proof {unchanged_cells(q,*p,&old(s).b,&s.b);}
    let ghost claimed=*s;
    let value=reclaim(q,mask,id,Tracked(p),Tracked(&mut *s),token,Tracked(vs),Ghost(take));
    assert(rollback_trace(*old(s),*s,id,take,claimed));
    value
}
}

verus! {
// The receipt fixes the original cell. Another cell's publication,
// removal or recycling need not preserve the global FIFO permission.
fn delayed_reclaim<T>(q:&Physical<T>,mask:&PAtomicWeakU8,id:u8,Tracked(p):Tracked<&mut Pointers<T>>,
    Tracked(s):Tracked<&mut Machine<T>>,Tracked(token):Tracked<Lease>,Tracked(vs):Tracked<&mut ViewSeen>,
    Ghost(read):Ghost<retry::Attempt<u64>>,Ghost(take):Ghost<Rmw<*mut T>>,
    Ghost(boards):Ghost<Seq<Board<T>>>,Ghost(actions):Ghost<Seq<u8>>)->(out:T)
    requires live(old(s)),capacity(old(s)),mirrors(q,*old(p),&old(s).b),
        mask.loc()==old(s).b.layout.mask,old(s).word[7]>=8,
        boards.len()==actions.len()+1,boards.last()==old(s).b,ready(&boards[0]),
        boards[0].cells.dom().contains(id),held(&boards[0].ledger,&token,id,Phase::Claimed),
        boards[0].ledger.auth@[id]==Phase::Claimed,boards[0].edges[id]==Edge::Aborting,
        retry::missed(read),read.points.loc()==boards[0].layout.fifo,
        read.end.contains(boards[0].cells[id].last.end),
        forall|k:int|0<=k<actions.len() ==> #[trigger] actions[k]!=id &&
            isolated(&boards[k],&boards[k+1],actions[k]) && ready(&boards[k+1]),
        valid(take),take.order==exchange(),take.next==ptr_null_mut::<T>(),
        boards[0].cells[id].last.after==take.before,old(vs)@.contains(take.end),take.start.contains(read.end),
    ensures live(final(s)),capacity(final(s)),mirrors(q,*final(p),&final(s).b),
        released_cell(*old(s),*final(s),id,take),final(s).fifo==old(s).fifo,final(s).word==old(s).word,
        final(s).bits==old(s).bits|(1u8<<id),*final(p)[id].value()==ptr_null_mut::<T>(),
        out==boards[0].cells[id].value.unwrap().payload.body.value(),
{
    proof {
        delay(boards,actions,id,token,Phase::Claimed,actions.len() as int);
        assert(boards[0].cells[id]==s.b.cells[id]);
    }
    finish_rollback::<T>(q,mask,id,Tracked(p),Tracked(s),Tracked(token),Tracked(vs),Ghost(read),Ghost(take))
}
}
