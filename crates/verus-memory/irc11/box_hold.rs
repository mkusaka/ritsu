// Transport::release removes the allocation before the returning OR.
// The owner may retain it after the slot is recycled.
include!("box_split.rs");
verus! {
tracked struct Detached<T> {
    tracked lease:Lease,
    tracked payload:RawBox<T>,
    ghost initialized:ThreadView,
    ghost take:Rmw<*mut T>,
}

spec fn detached<T>(b:&Board<T>,id:u8,d:&Detached<T>)->bool {
    &&& held(&b.ledger,&d.lease,id,Phase::Returned)
    &&& b.ledger.auth@[id]==Phase::Returned
    &&& b.cells.dom().contains(id) && b.cells[id].last==d.take
    &&& allocated(d.take.previous,&d.payload)
    &&& d.take.end.contains(d.initialized)
}

proof fn extract<T>(tracked b:&mut Board<T>,id:u8,tracked mut lease:Lease,
    take:Rmw<*mut T>,bits:u8,word:[u8;8])->(tracked d:Detached<T>)
    requires ready(old(b)),held(&old(b).ledger,&lease,id,Phase::Claimed),
        match old(b).edges[id] {
            Edge::Taking(winner)=>take.start.contains(winner.end),
            Edge::Aborting=>take.start.contains(old(b).cells[id].last.end),
            _=>false,
        },
        valid(take),take.order==exchange(),take.next==ptr_null_mut::<T>(),
        old(b).cells[id].last.after==take.before,packed::repr(bits,word,old(b).ledger.auth@),
    ensures closing_action(old(b).ledger.auth@,final(b).ledger.auth@,Some(id)),
        isolated(old(b),final(b),id),ready(final(b)),final(b).layout==old(b).layout,
        final(b).ledger.auth.id()==old(b).ledger.auth.id(),final(b).ledger.auth@[id]==Phase::Returned,
        packed::repr(bits,word,final(b).ledger.auth@),detached(final(b),id,&d),
        d.take==take,d.payload==old(b).cells[id].value.unwrap().payload,
        d.initialized==old(b).cells[id].value.unwrap().initialized,take.previous.addr()!=0,
{
    lease.agree(&b.ledger.auth);
    assert(aligned(&b.ledger,b.cells,b.layout,id));
    assert(corresponds(b,id));
    if let Edge::Taking(winner)=b.edges[id] {
        ThreadView::contains_trans(take.start,winner.end,b.cells[id].last.end);
    }
    next_pointer(b.cells[id].last,take);
    packed::clear(bits,word,id,b.ledger.auth@);
    let tracked c=b.cells.tracked_remove(id);
    let tracked v=c.value.tracked_unwrap();
    latest(c.last,take);
    link(v.put,take);
    reveal(linked);
    visible(seq![v.put,take],0,1);
    ThreadView::contains_trans(take.end,v.put.start,v.initialized);
    advance(&mut b.ledger,&mut lease,Phase::Claimed,Phase::Returned);
    b.cells.tracked_insert(id,Cell{id,queue:b.ledger.auth.id(),last:take,value:None});
    b.edges=b.edges.insert(id,Edge::Drained);
    assert(b.cells =~= old(b).cells.insert(id,b.cells[id]));
    frame(old(b),b,id);
    Detached{lease,payload:v.payload,initialized:v.initialized,take}
}

fn recycle_slot<T>(mask:u8,id:u8,Ghost(word):Ghost<[u8;8]>,Tracked(b):Tracked<&mut Board<T>>,
    Tracked(d):Tracked<Detached<T>>,Ghost(r):Ghost<Rmw<u8>>)->(out:Tracked<RawBox<T>>)
    requires ready(old(b)),detached(old(b),id,&d),returned(old(b).layout,id,d.take,r),
        r.previous==mask,packed::repr(mask & 127,word,old(b).ledger.auth@),
    ensures closing_action(old(b).ledger.auth@,final(b).ledger.auth@,Some(id)),
        isolated(old(b),final(b),id),ready(final(b)),final(b).layout==old(b).layout,
        final(b).ledger.auth.id()==old(b).ledger.auth.id(),
        packed::repr(r.next & 127,word,final(b).ledger.auth@),
        final(b).edges==old(b).edges.insert(id,Edge::Recycled(r)),
        final(b).cells==old(b).cells,final(b).ledger.auth@[id]==Phase::Free,
        out@==d.payload,allocated(d.take.previous,&out@),r.start.contains(d.initialized),
{
    proof {
        d.lease.agree(&b.ledger.auth);
        assert(aligned(&b.ledger,b.cells,b.layout,id));
    }
    let bits=mask & 127;
    let returned=packed::recycle(bits,Ghost(word),id,Ghost(b.ledger.auth@));
    proof {
        let next=r.next;
        assert(returned==next & 127u8) by(bit_vector)
            requires returned==bits | (1u8<<id),bits==mask & 127u8,next==mask | (1u8<<id),id<7;
        checkin(&mut b.ledger,d.lease,Phase::Free);
        b.edges=b.edges.insert(id,Edge::Recycled(r));
        assert(b.cells =~= old(b).cells.insert(id,b.cells[id]));
        frame(old(b),b,id);
        ThreadView::contains_trans(r.start,d.take.end,d.initialized);
    }
    Tracked(d.payload)
}
}

verus! {
proof fn delayed_return<T>(states:Seq<Board<T>>,actions:Seq<u8>,id:u8,tracked d:&Detached<T>,j:int)
    requires 0<=j<states.len(),j<=actions.len(),ready(&states[0]),
        detached(&states[0],id,d),
        forall|k:int|0<=k<j ==> #[trigger] actions[k]!=id &&
            isolated(&states[k],&states[k+1],actions[k]) && ready(&states[k+1]),
    ensures ready(&states[j]),detached(&states[j],id,d),
        states[j].layout==states[0].layout,
{
    assert(corresponds(&states[0],id));
    delay(states,actions,id,d.lease,Phase::Returned,j);
}

// The mask OR allows immediate reuse. The detached allocation stays
// distinct from any newly installed nonempty allocation at this slot.
fn consume_after_reuse<T>(p:*mut T,id:u8,Tracked(first):Tracked<RawBox<T>>,
    Tracked(b):Tracked<&Board<T>>)->(out:T)
    requires allocated(p,&first),ready(b),id<7,b.cells.dom().contains(id),
        b.cells[id].value.is_some(),
    ensures out==first.body.value(),size_of::<T>()>0 ==> p.addr()!=b.cells[id].last.next.addr(),
{
    let tracked mut raw=first;
    proof {
        assert(aligned(&b.ledger,b.cells,b.layout,id));
        if size_of::<T>()>0 {
            let tracked c=b.cells.tracked_borrow(id);
            raw.body.is_disjoint(&c.value.tracked_borrow().payload.body);
        }
    }
    consume(p,Tracked(raw))
}
}
