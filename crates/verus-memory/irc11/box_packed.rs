// The same projected phase map supplies both SC index ownership and
// the iRC11 cell ledger. No independent grant bitmap is assumed.
include!("box_board.rs");
include!("../src/commit.rs");
use vstd::bytes::spec_u64_from_le_bytes;

mod packed {
include!("../proofs/index_owner.rs");
use super::{ticket,bit,lane_matches,Phase as Stage};
verus! {
spec fn encoded(b:[u8;8])->u64 {spec_u64_from_le_bytes(b@)}
}
include!("../proofs/support/slot_fields.rs");
verus! {
spec fn stage(x:Stage)->Phase {
    match x {
        Stage::Free=>Phase::Free,
        Stage::Reserved=>Phase::Reserved,
        Stage::Initialized=>Phase::Initialized,
        Stage::Published=>Phase::Published,
        Stage::Claimed=>Phase::Claimed,
        Stage::Returned=>Phase::Returned,
    }
}
spec fn phases(s:Map<u8,Stage>)->Map<u8,Phase> {
    Map::new(s.dom(),|i:u8|stage(s[i]))
}
pub(super) closed spec fn repr(bits:u8,b:[u8;8],s:Map<u8,Stage>)->bool {
    live_word(bits,b,phases(s))
}
pub(super) closed spec fn target(b:[u8;8],id:u8,local:bool)->u64 {
    stamp(encoded(b),if local {(id+128) as u8} else {id})
}
pub(super) fn publish(b:[u8;8],id:u8,local:bool,Ghost(bits):Ghost<u8>,Ghost(s):Ghost<Map<u8,Stage>>)
    ->(out:([u8;8],bool,u64))
    requires repr(bits,b,s),id<7,s[id]==Stage::Initialized,
    ensures out.2==spec_u64_from_le_bytes(out.0@),out.1==(b[7]<8),
        out.1 ==> out.2==target(b,id,local),
        out.1 ==> repr(bits,out.0,s.insert(id,Stage::Published)) &&
            !ticket(id)(spec_u64_from_le_bytes(b@)) && ticket(id)(out.2),
        !out.1 ==> out.0==b,
{
    let result=publish_index(b,id,local,Ghost(bits),Ghost(phases(s)));
    proof {
        if result.1 {
            assert(phases(s.insert(id,Stage::Published)) =~= phases(s).insert(id,Phase::Published));
            route(bits,b,phases(s),id);
            route(bits,result.0,phases(s).insert(id,Phase::Published),id);
        }
    }
    result
}
}
}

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
