// Claim and pointer recovery are separated by a transferable linear
// receipt. The physical cell and exact payload survive unrelated work.
include!("box_rollback.rs");
verus! {
tracked struct Delivery<T> {
    tracked lease:Lease,
    ghost cell:Cell<T>,
    ghost winner:Rmw<u64>,
}
spec fn assigned<T>(b:&Board<T>,id:u8,d:&Delivery<T>)->bool {
    &&& held(&b.ledger,&d.lease,id,Phase::Claimed)
    &&& b.ledger.auth@[id]==Phase::Claimed
    &&& b.cells.dom().contains(id) && b.cells[id]==d.cell && d.cell.value.is_some()
    &&& b.edges[id]==Edge::Taking(d.winner)
}

fn select_delivery<T>(q:&Physical<T>,fifo:&PAtomicWeakU64,peer:bool,oldest:bool,
    Tracked(p):Tracked<&Pointers<T>>,Tracked(s):Tracked<&mut Machine<T>>,
    Tracked(vs):Tracked<&mut ViewSeen>)->(out:Result<Option<(u8,Tracked<Delivery<T>>)>,u64>)
    requires live(old(s)),capacity(old(s)),mirrors(q,*p,&old(s).b),fifo.loc()==old(s).b.layout.fifo,
    ensures live(final(s)),capacity(final(s)),mirrors(q,*p,&final(s).b),
        match out {
            Ok(Some((id,d)))=>assigned(&final(s).b,id,&d@) && d@.cell==old(s).b.cells[id]
                && follows(*old(s),*final(s),Some(id)) && old(s).b.ledger.auth@[id]==Phase::Published
                && d@.winner.end==final(vs)@ && d@.winner.after==final(s).fifo.p
                && (peer ==> packed::movable(old(s).word,oldest,id)),
            _=>*final(s)==*old(s),
        },
{
    let (_,_,result)=poll_once::<T>(fifo,peer,oldest,Tracked(&mut *s),Tracked(&mut *vs));
    proof {unchanged_cells(q,*p,&old(s).b,&s.b);}
    match result {
        Err(actual)=>Err(actual),
        Ok(None)=>Ok(None),
        Ok(Some((_,id,token)))=>{
            let Tracked(lease)=token;
            proof {
                lease.agree(&s.b.ledger.auth);
                assert(corresponds(&s.b,id));
                assert(aligned(&s.b.ledger,s.b.cells,s.b.layout,id));
            }
            let ghost winner=match s.b.edges[id] {Edge::Taking(c)=>c,_=>arbitrary()};
            let tracked d=Delivery{lease,cell:s.b.cells[id],winner};
            Ok(Some((id,Tracked(d))))
        },
    }
}

proof fn delayed_delivery<T>(a:&Board<T>,b:&Board<T>,id:u8,d:&Delivery<T>,
    states:Seq<Board<T>>,actions:Seq<u8>)
    requires ready(a),assigned(a,id,d),states.len()==actions.len()+1,states[0]==*a,states.last()==*b,
        forall|k:int|0<=k<actions.len() ==> #[trigger] actions[k]!=id &&
            isolated(&states[k],&states[k+1],actions[k]) && ready(&states[k+1]),
    ensures ready(b),assigned(b,id,d),b.layout==a.layout,
{
    delay(states,actions,id,d.lease,Phase::Claimed,actions.len() as int);
}

fn deliver<T>(q:&Physical<T>,mask:&PAtomicWeakU8,id:u8,Tracked(p):Tracked<&mut Pointers<T>>,
    Tracked(s):Tracked<&mut Machine<T>>,Tracked(d):Tracked<Delivery<T>>,
    Tracked(vs):Tracked<&mut ViewSeen>,Ghost(take):Ghost<Rmw<*mut T>>)->(out:T)
    requires live(old(s)),capacity(old(s)),mirrors(q,*old(p),&old(s).b),
        mask.loc()==old(s).b.layout.mask,assigned(&old(s).b,id,&d),
        valid(take),take.order==exchange(),take.next==ptr_null_mut::<T>(),
        d.cell.last.after==take.before,old(vs)@.contains(take.end),take.start.contains(d.winner.end),
    ensures released_cell(*old(s),*final(s),id,take),live(final(s)),capacity(final(s)),mirrors(q,*final(p),&final(s).b),
        final(s).fifo==old(s).fifo,final(s).bits==old(s).bits|(1u8<<id),
        final(s).b.ledger.auth@[id]==Phase::Free,*final(p)[id].value()==ptr_null_mut::<T>(),
        out==d.cell.value.unwrap().payload.body.value(),
{
    reclaim(q,mask,id,Tracked(p),Tracked(s),Tracked(d.lease),Tracked(vs),Ghost(take))
}
}
