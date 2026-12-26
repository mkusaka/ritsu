// Bridge the successful peer selection to the actual packed-word
// update, including affinity tags and both priority policies.
include!("worker_progress.rs");
verus! {pub closed spec fn present(w:u64,id:u8)->bool {ticket(id)(w)}}
mod pick {
    include!("../proofs/index_owner.rs");
    use super::{ticket,bit,lane_matches};
    verus! {
    spec fn encoded(b:[u8;8])->u64 { spec_u64_from_le_bytes(b@) }
    }
    include!("../proofs/support/slot_fields.rs");

    verus! {
    pub struct Board {
        bits:u8,
        slots:Map<u8,Phase>,
    }
    pub closed spec fn live(b:[u8;8],p:Board)->bool {
        live_word(p.bits,b,p.slots)
    }
    pub closed spec fn movable(b:[u8;8],oldest:bool,id:u8)->bool {
        !closed(b) && exists|i:usize| #[trigger] selected(b,i,oldest)
            && i<len(b) && b[i as int]==id && b[i as int]<128
    }

    pub closed spec fn initialized(b:[u8;8],p:Board,id:u8)->bool {
        live(b,p) && id<7 && p.slots[id]==Phase::Initialized
    }
    pub fn submit(b:[u8;8],id:u8,local:bool,Ghost(p):Ghost<Board>)->(out:(u64,bool))
        requires initialized(b,p,id),
        ensures !super::present(spec_u64_from_le_bytes(b@),id),
            super::present(out.0,id)==out.1,
            !out.1 ==> out.0==spec_u64_from_le_bytes(b@),
    {
        let (after,sent,next)=publish_index(b,id,local,Ghost(p.bits),Ghost(p.slots));
        proof {
            route(p.bits,b,p.slots,id);
            if sent {route(p.bits,after,p.slots.insert(id,Phase::Published),id);}
        }
        (next,sent)
    }

    pub fn peer(b:[u8;8],oldest:bool,Ghost(p):Ghost<Board>)->(out:(u64,Option<u8>))
        requires live(b,p),
        ensures out.1.is_some() ==> {
            let id=out.1.unwrap();
            &&& id<7 && movable(b,oldest,id)
            &&& super::present(spec_u64_from_le_bytes(b@),id) && !super::present(out.0,id)
        },
        out.1.is_none() ==> out.0==spec_u64_from_le_bytes(b@),
    {
        let (after,r,next)=if oldest {oldest_equivalent(b)} else {thief_equivalent(b)};
        proof {
            if let Some(id)=r {
                assert(exists|i:usize| #[trigger] selected(b,i,oldest)
                    && id==b[i as int] && contents(after)==contents(b).remove(i as int)) by {
                    if oldest {
                        let i=choose|i:usize| #[trigger] oldest_chosen(b,i)
                            && r==Some(b[i as int]) && contents(after)==contents(b).remove(i as int);
                        assert(selected(b,i,oldest));
                    } else {
                        let i=choose|i:usize| #[trigger] chosen(b,i)
                            && r==Some(b[i as int]) && contents(after)==contents(b).remove(i as int);
                        assert(selected(b,i,oldest));
                    }
                }
                let i=choose|i:usize| #[trigger] selected(b,i,oldest)
                    && id==b[i as int] && contents(after)==contents(b).remove(i as int);
                remove_index(p.bits,b,p.slots,after,i as int);
                assert(raw_id(b[i as int])==id);
                route(p.bits,b,p.slots,id);
                route(p.bits,after,p.slots.insert(id,Phase::Claimed),id);
            }
        }
        (next,r)
    }
    }
}
verus! {
spec fn peer_winner(b:[u8;8],oldest:bool,id:u8,before:u64,after:u64)->bool {
    &&& id<7 && pick::movable(b,oldest,id)
    &&& ticket(id)(before) && !ticket(id)(after)
}

// The board describes the observed word. A CAS miss returns no
// grant, even when there was a movable ticket in that observation.
fn peer_attempt(b:[u8;8],oldest:bool,cas:Result<u64,u64>,Ghost(p):Ghost<pick::Board>)
        ->(out:(u64,Result<Option<u8>,u64>))
    requires pick::live(b,p),cas.is_ok() ==> cas==Ok::<u64,u64>(vstd::bytes::spec_u64_from_le_bytes(b@)),
    ensures match out.1 {
        Ok(Some(id))=>cas.is_ok() && peer_winner(b,oldest,id,vstd::bytes::spec_u64_from_le_bytes(b@),out.0),
        Ok(None)=>out.0==vstd::bytes::spec_u64_from_le_bytes(b@),
        Err(actual)=>cas==Err::<u64,u64>(actual),
    },
{
    let current=vstd::bytes::u64_from_le_bytes(&b);
    let (next,r)=pick::peer(b,oldest,Ghost(p));
    let result=if cfg!(miss_grants_control) {Ok(r)} else {index_attempt!(current,next,r,cas)};
    (next,result)
}

fn peer_transfer(b:[u8;8],oldest:bool,cas:Result<u64,u64>,Ghost(p):Ghost<pick::Board>,
        Ghost(x):Ghost<Theft>,Ghost(d):Ghost<LeaseTrace>)->(out:(u64,Result<Option<u8>,u64>))
    requires pick::live(b,p),transfer_context(x,d),
        x.ready[x.steal].previous==vstd::bytes::spec_u64_from_le_bytes(b@),
        cas.is_ok() ==> cas==Ok::<u64,u64>(x.ready[x.steal].previous),
    ensures out.0==x.ready[x.steal].next && out.1==Ok::<Option<u8>,u64>(Some(x.origin.index)) ==> {
        &&& cas.is_ok() && pick::movable(b,oldest,x.origin.index)
        &&& source(x.ready,ticket(x.origin.index),x.put,x.steal)
        &&& accepted(x.read,x.full,false) && landed(x,d)
    },
{
    let out=peer_attempt(b,oldest,cas,Ghost(p));
    proof {
        if out.0==x.ready[x.steal].next && out.1==Ok::<Option<u8>,u64>(Some(x.origin.index)) {
            assert(shipped(x,d));
            stolen(x,d);
        }
    }
    out
}
}
