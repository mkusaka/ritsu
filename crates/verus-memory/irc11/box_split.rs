// An owner can suspend after the successful FIFO update. The tracked
// claim stays live across unrelated mask and ticket operations.
include!("box_packed.rs");
verus! {
proof fn claim_published(tracked l:&mut Ledger,id:u8)->(tracked token:Lease)
    requires sound(old(l)),id<7,old(l).auth@[id]==Phase::Published,
    ensures sound(final(l)),final(l).auth.id()==old(l).auth.id(),
        final(l).auth@==old(l).auth@.insert(id,Phase::Claimed),held(final(l),&token,id,Phase::Claimed),
{
    checkout(l,id,Phase::Claimed)
}

proof fn checkout_claim<T>(tracked b:&mut Board<T>,id:u8,q:Seq<Rmw<u64>>,i:int,j:int)
    ->(tracked lease:Lease)
    requires ready(old(b)),id<7,old(b).ledger.auth@[id]==Phase::Published,
        chain(q,0,j),!ticket(id)(q[0].previous),removed(q[j],ticket(id)),
        newest(q,ticket(id),i,j),q[j].order==commit(),q[j].after.loc()==old(b).layout.fifo,
        old(b).edges[id]==Edge::Visible(q[i]),
    ensures closing_action(old(b).ledger.auth@,final(b).ledger.auth@,Some(id)),
        isolated(old(b),final(b),id),ready(final(b)),final(b).layout==old(b).layout,final(b).cells==old(b).cells,
        final(b).ledger.auth.id()==old(b).ledger.auth.id(),
        final(b).ledger.auth@==old(b).ledger.auth@.insert(id,Phase::Claimed),
        final(b).edges==old(b).edges.insert(id,Edge::Taking(q[j])),
        held(&final(b).ledger,&lease,id,Phase::Claimed),source(q,ticket(id),i,j),
{
    assert(aligned(&b.ledger,b.cells,b.layout,id));
    assert(corresponds(b,id));
    reveal(linked);
    latest_grant(q,ticket(id),0,i,j);
    published(q,i,j,b.cells[id].last.end);
    let tracked token=claim_published(&mut b.ledger,id);
    b.edges=b.edges.insert(id,Edge::Taking(q[j]));
    assert(b.cells =~= old(b).cells.insert(id,b.cells[id]));
    frame(old(b),b,id);
    token
}

fn start<T>(before:[u8;8],Tracked(b):Tracked<&mut Board<T>>,Ghost(bits):Ghost<u8>,
    Ghost(q):Ghost<Seq<Rmw<u64>>>,Ghost(i):Ghost<int>,Ghost(j):Ghost<int>)
    ->(out:([u8;8],u8,Tracked<Lease>))
    requires ready(old(b)),packed::repr(bits,before,old(b).ledger.auth@),before[7]!=0,before[7]!=8,
        chain(q,0,j),!ticket(packed::head(before))(q[0].previous),
        newest(q,ticket(packed::head(before)),i,j),
        q[j].previous==spec_u64_from_le_bytes(before@),q[j].next==packed::shifted(before),
        q[j].order==commit(),q[j].after.loc()==old(b).layout.fifo,
        old(b).edges[packed::head(before)]==Edge::Visible(q[i]),
    ensures closing_action(old(b).ledger.auth@,final(b).ledger.auth@,Some(out.1)),
        isolated(old(b),final(b),out.1),ready(final(b)),final(b).layout==old(b).layout,final(b).cells==old(b).cells,
        packed::repr(bits,out.0,final(b).ledger.auth@),spec_u64_from_le_bytes(out.0@)==q[j].next,
        final(b).ledger.auth.id()==old(b).ledger.auth.id(),
        final(b).edges==old(b).edges.insert(out.1,Edge::Taking(q[j])),
        held(&final(b).ledger,&out.2@,out.1,Phase::Claimed),source(q,ticket(out.1),i,j),
{
    let (after,id,_)=packed::owner_claim(before,Ghost(bits),Ghost(b.ledger.auth@));
    let tracked lease=checkout_claim(b,id,q,i,j);
    (after,id,Tracked(lease))
}

fn finish_owner<T>(p:*mut T,mask:u8,id:u8,word:[u8;8],Tracked(b):Tracked<&mut Board<T>>,
    Tracked(lease):Tracked<Lease>,Ghost(winner):Ghost<Rmw<u64>>,
    Ghost(take):Ghost<Rmw<*mut T>>,Ghost(r):Ghost<Rmw<u8>>)->(out:T)
    requires ready(old(b)),held(&old(b).ledger,&lease,id,Phase::Claimed),
        old(b).edges[id]==Edge::Taking(winner),take.start.contains(winner.end),
        valid(take),take.order==exchange(),take.next==ptr_null_mut::<T>(),take.previous==p,
        old(b).cells[id].last.after==take.before,returned(old(b).layout,id,take,r),
        r.previous==mask,packed::repr(mask & 127,word,old(b).ledger.auth@),
    ensures isolated(old(b),final(b),id),ready(final(b)),final(b).layout==old(b).layout,final(b).ledger.auth.id()==old(b).ledger.auth.id(),
        packed::repr(r.next & 127,word,final(b).ledger.auth@),
        final(b).edges==old(b).edges.insert(id,Edge::Recycled(r)),
        out==old(b).cells[id].value.unwrap().payload.body.value(),
        r.start.contains(old(b).cells[id].value.unwrap().initialized),
{
    proof {
        lease.agree(&b.ledger.auth);
        assert(aligned(&b.ledger,b.cells,b.layout,id));
        assert(corresponds(b,id));
        ThreadView::contains_trans(take.start,winner.end,b.cells[id].last.end);
        next_pointer(b.cells[id].last,take);
    }
    let bits=mask & 127;
    let returned=packed::return_bit(bits,word,id,Ghost(b.ledger.auth@));
    let tracked c=b.cells.tracked_remove(id);
    let tracked payload=c.value.tracked_unwrap();
    let v=claim(p,Tracked(payload),Ghost(take));
    proof {
        let next=r.next;
        assert(returned==next & 127u8) by(bit_vector)
            requires returned==bits | (1u8<<id),bits==mask & 127u8,next==mask | (1u8<<id),id<7;
        let tracked empty=return_cell(&mut b.ledger,lease,id,c.last,take);
        b.cells.tracked_insert(id,empty);
        b.edges=b.edges.insert(id,Edge::Recycled(r));
        assert(b.cells =~= old(b).cells.insert(id,b.cells[id]));
        frame(old(b),b,id);
        ThreadView::contains_trans(r.start,take.end,payload.initialized);
    }
    v
}
}

verus! {
// Distinct reservations, steals, rollbacks and returns can alter the
// FIFO and mask while a consumer owns the claimed phase.
proof fn delay<T>(states:Seq<Board<T>>,actions:Seq<u8>,id:u8,lease:Lease,phase:Phase,j:int)
    requires 0<=j<states.len(),j<=actions.len(),ready(&states[0]),
        held(&states[0].ledger,&lease,id,phase),
        states[0].ledger.auth@[id]==phase,
        forall|k:int|0<=k<j ==> #[trigger] actions[k]!=id &&
            isolated(&states[k],&states[k+1],actions[k]) && ready(&states[k+1]),
    ensures ready(&states[j]),held(&states[j].ledger,&lease,id,phase),
        states[j].cells.dom().contains(id)==states[0].cells.dom().contains(id),
        states[0].cells.dom().contains(id) ==> states[j].cells[id]==states[0].cells[id],
        states[0].cells.dom().contains(id) ==> states[j].edges[id]==states[0].edges[id],states[j].layout==states[0].layout,
        states[j].ledger.auth@[id]==phase,
    decreases j,
{
    if j>0 {
        delay(states,actions,id,lease,phase,j-1);
        assert(actions[j-1]!=id);
        assert(stays(&states[j-1],&states[j],id));
    }
}
}
