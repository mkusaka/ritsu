// Bridge the successful peer selection to the actual packed-word
// update, including affinity tags and both priority policies.
include!("worker_progress.rs");
verus! {pub closed spec fn present(w:u64,id:u8)->bool {ticket(id)(w)}}
include!("worker_affinity.rs");
include!("priority_rows.rs");
mod pick {
    include!("../proofs/index_owner.rs");
    use super::{ticket,bit,lane_matches,Mutation,row_step};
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
    proof fn as_rows(b:[u8;8])
        requires valid(b),
        ensures super::rows(encoded(b))==contents(b),
    {word_roundtrip(encoded(b),b);}

    pub closed spec fn shifted(w:u64)->u64 {shift(w)}
    pub fn owner_edit(b:[u8;8],close:bool,Ghost(p):Ghost<Board>)->(out:(u64,Option<u8>))
        requires live(b,p),
        ensures super::edit(spec_u64_from_le_bytes(b@),out.0),
            close && sealed(b) ==> out.0==spec_u64_from_le_bytes(b@),
            row_step(spec_u64_from_le_bytes(b@),out.0,Mutation::Keep) ||
                row_step(spec_u64_from_le_bytes(b@),out.0,Mutation::Remove(0,false)),
        !close ==> out.1.is_none()==(super::rows(spec_u64_from_le_bytes(b@)).len()==0),
        out.1.is_some() ==> {
            let id=out.1.unwrap();
            &&& !close && id<7 && out.0==shifted(spec_u64_from_le_bytes(b@))
            &&& super::present(spec_u64_from_le_bytes(b@),id) && !super::present(out.0,id)
            &&& row_step(spec_u64_from_le_bytes(b@),out.0,Mutation::Remove(0,false))
            &&& (b[0]==id || b[0]==id+128)
        },
    {
        proof {as_rows(b);}
        if close {
            let after=seal(b);
            proof {as_rows(after);assert(super::edit(encoded(b),encoded(after)));}
            (u64_from_le_bytes(&after),None)
        } else {
            let (after,r,next)=owner_equivalent(b);
            proof {
                as_rows(after);
                if let Some(id)=r {
                    contents(b).remove_ensures(0);
                    assert(contents(after) =~= contents(b).remove(0));
                    assert(super::rows(encoded(after))==super::rows(encoded(b)).remove(0));
                    assert(exists|n:int|0<=n<super::rows(encoded(b)).len() && super::rows(encoded(after))==#[trigger] super::rows(encoded(b)).remove(n));
                    assert(super::edit(encoded(b),encoded(after)));
                    remove_index(p.bits,b,p.slots,after,0);
                    assert(raw_id(b[0])==id);
                    route(p.bits,b,p.slots,id);
                    route(p.bits,after,p.slots.insert(id,Phase::Claimed),id);
                }
            }
            (next,r)
        }
    }

    pub closed spec fn sealed(b:[u8;8])->bool {closed(b)}
    pub proof fn seen_sealed(b:[u8;8],p:Board)
        requires live(b,p),spec_u64_to_le_bytes(spec_u64_from_le_bytes(b@))[7]>=8,
        ensures sealed(b),b[7]>=8,super::rows(spec_u64_from_le_bytes(b@)).len()<=7,
    {word_roundtrip(encoded(b),b);as_rows(b);}
    pub fn submit(b:[u8;8],id:u8,local:bool,Ghost(p):Ghost<Board>)->(out:(u64,bool))
        requires initialized(b,p,id),
        ensures out.1==!sealed(b),!super::present(spec_u64_from_le_bytes(b@),id),
            super::present(out.0,id)==out.1,
            super::edit(spec_u64_from_le_bytes(b@),out.0),
            local ==> !super::rows(out.0).contains(id),
            out.1 ==> row_step(spec_u64_from_le_bytes(b@),out.0,
                Mutation::Append(if local {(id+128) as u8} else {id})),
            !out.1 ==> out.0==spec_u64_from_le_bytes(b@),
    {
        let (after,sent,next)=publish_index(b,id,local,Ghost(p.bits),Ghost(p.slots));
        proof {
            route(p.bits,b,p.slots,id);
            projection(b);
            as_rows(b);
            as_rows(after);
            if contents(b).contains(id) {
                let n=contents(b).index_of(id);
                assert(ids(b)[n]==id);
                assert(ids(b).to_set().contains(id));
            }
            if sent {
                let v=if local {(id+128) as u8} else {id};
                assert(super::rows(encoded(after))==super::rows(encoded(b)).push(v));
                assert(super::edit(encoded(b),encoded(after)));
            }
            if sent {route(p.bits,after,p.slots.insert(id,Phase::Published),id);}
        }
        (next,sent)
    }

    pub fn peer(b:[u8;8],oldest:bool,Ghost(p):Ghost<Board>)->(out:(u64,Option<u8>))
        requires live(b,p),
        ensures out.1.is_some() ==> {
            let id=out.1.unwrap();
            &&& id<7 && movable(b,oldest,id)
            &&& super::rows(spec_u64_from_le_bytes(b@)).contains(id)
            &&& exists|k:int| #[trigger] row_step(spec_u64_from_le_bytes(b@),out.0,Mutation::Remove(k,oldest))
                && super::rows(spec_u64_from_le_bytes(b@))[k]==id
            &&& super::edit(spec_u64_from_le_bytes(b@),out.0)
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
                as_rows(b);
                as_rows(after);
                assert(contents(b)[i as int]==id);
                assert(super::rows(encoded(after))==super::rows(encoded(b)).remove(i as int));
                if oldest {
                    assert forall|j:int|0<=j<i implies #[trigger] contents(b)[j]>=128 by {
                        assert(b[j]>=128);
                    }
                }
                assert(row_step(encoded(b),next,Mutation::Remove(i as int,oldest)));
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
        Ok(Some(id))=>cas.is_ok() && peer_winner(b,oldest,id,vstd::bytes::spec_u64_from_le_bytes(b@),out.0)
            && rows(vstd::bytes::spec_u64_from_le_bytes(b@)).contains(id),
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
