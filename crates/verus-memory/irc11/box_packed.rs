// The same projected phase map supplies both SC index ownership and
// the iRC11 cell ledger. No independent grant bitmap is assumed.
include!("box_board.rs");
include!("../src/commit.rs");
use vstd::bytes::spec_u64_from_le_bytes;

include!("../proofs/support/packed_transport.rs");

verus! {
fn advertise<T>(cas:Result<u64,u64>,before:[u8;8],id:u8,local:bool,Tracked(b):Tracked<&mut Board<T>>,
    Tracked(lease):Tracked<Lease>,Ghost(bits):Ghost<u8>,Ghost(grant):Ghost<Rmw<u64>>)
    ->(out:Result<[u8;8],Tracked<Lease>>)
    requires ready(old(b)),old(b).cells.dom().contains(id),
        held(&old(b).ledger,&lease,id,Phase::Initialized),
        packed::repr(bits,before,old(b).ledger.auth@),
        before[7]<8 && cas.is_ok() ==> valid(grant) && grant.order==commit() &&
            grant.previous==spec_u64_from_le_bytes(before@) && grant.previous==cas.unwrap() &&
            grant.next==packed::target(before,id,local) &&
            grant.after.loc()==old(b).layout.fifo && grant.start.contains(old(b).cells[id].last.end),
    ensures ready(final(b)),final(b).layout==old(b).layout,final(b).cells==old(b).cells,
        out.is_ok()==(before[7]<8 && cas.is_ok()),
        match out {
            Ok(after)=>packed::repr(bits,after,final(b).ledger.auth@) &&
                spec_u64_from_le_bytes(after@)==grant.next && granted(grant,ticket(id)) &&
                final(b).edges[id]==Edge::Visible(grant),
            Err(token)=>token@==lease && *final(b)==*old(b),
        },
{
    proof {lease.agree(&b.ledger.auth);}
    let (after,accepted,next)=packed::publish(before,id,local,Ghost(bits),Ghost(b.ledger.auth@));
    if !accepted {return Err(Tracked(lease));}
    let current=vstd::bytes::u64_from_le_bytes(&before);
    let attempt=index_attempt!(current,next,accepted,cas);
    if attempt.is_err() {return Err(Tracked(lease));}
    proof {announce(b,lease,id,grant);}
    Ok(after)
}
}

verus! {
// A successful owner pop with no unrelated mask updates during this
// operation. Both the open and sealed queues can drain pinned tickets.
fn owner_pop<T>(before:[u8;8],p:*mut T,mask:u8,Tracked(b):Tracked<&mut Board<T>>,
    Ghost(take):Ghost<Rmw<*mut T>>,Ghost(r):Ghost<Rmw<u8>>,Ghost(q):Ghost<Seq<Rmw<u64>>>,
    Ghost(i):Ghost<int>,Ghost(j):Ghost<int>,Ghost(id):Ghost<u8>)
    ->(out:([u8;8],T))
    requires ready(old(b)),packed::repr(mask & 127,before,old(b).ledger.auth@),
        before[7]!=0,before[7]!=8,id==packed::head(before),
        chain(q,0,j),!ticket(id)(q[0].previous),newest(q,ticket(id),i,j),
        q[j].previous==spec_u64_from_le_bytes(before@),q[j].next==packed::shifted(before),
        q[j].order==commit(),q[j].after.loc()==old(b).layout.fifo,
        old(b).edges[id]==Edge::Visible(q[i]),take.start.contains(q[j].end),
        valid(take),take.order==exchange(),take.next==ptr_null_mut::<T>(),take.previous==p,
        old(b).cells[id].last.after==take.before,returned(old(b).layout,id,take,r),r.previous==mask,
    ensures ready(final(b)),final(b).layout==old(b).layout,final(b).ledger.auth.id()==old(b).ledger.auth.id(),
        packed::repr(r.next & 127,out.0,final(b).ledger.auth@),spec_u64_from_le_bytes(out.0@)==q[j].next,
        final(b).edges==old(b).edges.insert(id,Edge::Recycled(r)),
        out.1==old(b).cells[id].value.unwrap().payload.body.value(),
        take.end.contains(old(b).cells[id].value.unwrap().initialized),source(q,ticket(id),i,j),
{
    let bits=mask & 127;
    let (after,selected,_)=packed::owner_claim(before,Ghost(bits),Ghost(b.ledger.auth@));
    assert(aligned(&b.ledger,b.cells,b.layout,id));
    assert(corresponds(b,id));
    let ghost claimed=b.ledger.auth@.insert(id,Phase::Claimed);
    let v=receive(p,Tracked(&mut *b),selected,Ghost(take),Ghost(r),Ghost(q),Ghost(i),Ghost(j));
    let returned=packed::return_bit(bits,after,selected,Ghost(claimed));
    proof {
        let next=r.next;
        assert(returned==next & 127u8) by(bit_vector)
            requires returned==bits | (1u8<<selected),bits==mask & 127u8,
                next==mask | (1u8<<selected),selected<7;
        assert(b.ledger.auth@ =~= claimed.insert(id,Phase::Free));
    }
    (after,v)
}
}
