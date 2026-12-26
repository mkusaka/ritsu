// Both victim policies feed the same linear ticket and payload leases.
// Even if an entire word recurs, the successful cut uses its current board.
include!("box_hold.rs");
verus! {
spec fn wins(b:[u8;8],after:[u8;8],oldest:bool,id:u8,cas:Result<u64,u64>,
    bits:u8,s:Map<u8,Phase>)->bool {
    &&& cas==Ok::<u64,u64>(spec_u64_from_le_bytes(b@))
    &&& id<7 && s[id]==Phase::Published && packed::movable(b,oldest,id)
    &&& ticket(id)(spec_u64_from_le_bytes(b@)) && !ticket(id)(spec_u64_from_le_bytes(after@))
    &&& packed::repr(bits,after,s.insert(id,Phase::Claimed))
}

fn steal(before:[u8;8],oldest:bool,cas:Result<u64,u64>,Ghost(bits):Ghost<u8>,
    Ghost(s):Ghost<Map<u8,Phase>>)->(out:([u8;8],Result<Option<u8>,u64>))
    requires packed::repr(bits,before,s),
        cas.is_ok() ==> cas.unwrap()==spec_u64_from_le_bytes(before@),
    ensures match out.1 {
        Ok(Some(id))=>wins(before,out.0,oldest,id,cas,bits,s),
        Ok(None)=>out.0==before,
        Err(actual)=>cas==Err::<u64,u64>(actual),
    },
{
    let current=vstd::bytes::u64_from_le_bytes(&before);
    let (after,r,next)=packed::peer(before,oldest,Ghost(bits),Ghost(s));
    let reply=index_attempt!(current,next,r,cas);
    (after,reply)
}

proof fn detach_victim<T>(tracked b:&mut Board<T>,before:[u8;8],after:[u8;8],oldest:bool,
    id:u8,cas:Result<u64,u64>,bits:u8,q:Seq<Rmw<u64>>,i:int,j:int,take:Rmw<*mut T>)
    ->(tracked out:Detached<T>)
    requires ready(old(b)),wins(before,after,oldest,id,cas,bits,old(b).ledger.auth@),
        chain(q,0,j),!ticket(id)(q[0].previous),newest(q,ticket(id),i,j),
        q[j].previous==spec_u64_from_le_bytes(before@),q[j].next==spec_u64_from_le_bytes(after@),
        q[j].order==commit(),q[j].after.loc()==old(b).layout.fifo,
        old(b).edges[id]==Edge::Visible(q[i]),take.start.contains(q[j].end),
        valid(take),take.order==exchange(),take.next==ptr_null_mut::<T>(),
        old(b).cells[id].last.after==take.before,
    ensures ready(final(b)),final(b).layout==old(b).layout,source(q,ticket(id),i,j),
        final(b).ledger.auth.id()==old(b).ledger.auth.id(),detached(final(b),id,&out),
        out.payload==old(b).cells[id].value.unwrap().payload,out.take==take,
        packed::repr(bits,after,final(b).ledger.auth@),
{
    let tracked lease=checkout_claim(b,id,q,i,j);
    extract(b,id,lease,take,bits,after)
}
}
