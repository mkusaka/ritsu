// Derive the posting half from the real offer and the source lease.
// Each later posting for the same physical seat would need another
// reservation in the interval before this transfer returns its bit.
include!("worker_pick.rs");
verus! {
// The producer attaches a unique reservation index to every successful
// post. A label belongs to the same physical mask. The cut interval
// ends before this task's source lease is released.
spec fn booked(x:Theft,labels:Seq<Option<int>>)->bool {
    let s=x.origin;
    &&& labels.len()==x.ready.len() && labels[x.put]==Some(s.claim)
    &&& forall|k:int|x.put<=k<x.steal && granted(#[trigger] x.ready[k],ticket(s.index)) ==>
        labels[k].is_some() && acquired(s.mask[labels[k].unwrap()],s.index)
        && s.claim<=labels[k].unwrap()<=s.release
    &&& forall|k:int,j:int|x.put<=k<j<x.steal && #[trigger] labels[k].is_some()
        ==> #[trigger] labels[j]!=labels[k]
}

proof fn latest_post(x:Theft,labels:Seq<Option<int>>)
    requires holds(x.origin),inbox_context(x),booked(x,labels),
        granted(x.ready[x.put],ticket(x.origin.index)),
    ensures newest(x.ready,ticket(x.origin.index),x.put,x.steal),
{
    let s=x.origin;
    assert forall|k:int|x.put<k<x.steal implies !granted(#[trigger] x.ready[k],ticket(s.index)) by {
        if granted(x.ready[k],ticket(s.index)) {
            let r=labels[k].unwrap();
            assert(labels[k]!=labels[x.put]);
            reserved_until(s,r);
            successful_claim(s.mask[r],s.index);
        }
    }
}

fn offer_attempt(b:[u8;8],id:u8,local:bool,cas:Result<u64,u64>,Ghost(p):Ghost<pick::Board>)
        ->(out:(u64,Result<bool,u64>))
    requires pick::initialized(b,p,id),cas.is_ok() ==> cas==Ok::<u64,u64>(vstd::bytes::spec_u64_from_le_bytes(b@)),
    ensures match out.1 {
        Ok(true)=>cas.is_ok() && !ticket(id)(vstd::bytes::spec_u64_from_le_bytes(b@)) && ticket(id)(out.0),
        Ok(false)=>out.0==vstd::bytes::spec_u64_from_le_bytes(b@) && !ticket(id)(out.0),
        Err(actual)=>cas==Err::<u64,u64>(actual),
    }, local ==> !rows(out.0).contains(id),
        pick::sealed(b) ==> out.1==Ok::<bool,u64>(false),
{
    let current=vstd::bytes::u64_from_le_bytes(&b);
    let (next,sent)=pick::submit(b,id,local && !cfg!(unpin_offer_control),Ghost(p));
    let result=index_attempt!(current,next,if cfg!(silent_offer_control) {false} else {sent},cas);
    (next,result)
}
}

verus! {
// Replay the two successful CAS sites, which may have arbitrarily many
// unrelated commits in between. Matching both proposed replacements
// against the supplied cuts discharges the transfer's ticket assumptions.
fn inbox_pair(b:[u8;8],c:[u8;8],id:u8,local:bool,oldest:bool,
        first:u64,last:u64,Ghost(p):Ghost<pick::Board>,Ghost(r):Ghost<pick::Board>,
        Ghost(x):Ghost<Theft>,Ghost(d):Ghost<LeaseTrace>,Ghost(labels):Ghost<Seq<Option<int>>>)
        ->(out:((u64,Result<bool,u64>),(u64,Result<Option<u8>,u64>)))
    requires slot_context(x,d),booked(x,labels),id==x.origin.index,
        pick::initialized(b,p,id),pick::live(c,r),
        first==vstd::bytes::spec_u64_from_le_bytes(b@),last==vstd::bytes::spec_u64_from_le_bytes(c@),
        x.ready[x.put].previous==first,x.ready[x.steal].previous==last,
    ensures out.0==(x.ready[x.put].next,Ok::<bool,u64>(true))
            && out.1==(x.ready[x.steal].next,Ok::<Option<u8>,u64>(Some(id))) ==> {
        &&& pick::movable(c,oldest,id) && shipped(x,d)
        &&& edits(x) ==> !local
        &&& source(x.ready,ticket(id),x.put,x.steal)
        &&& accepted(x.read,x.full,false) && landed(x,d)
    },
{
    let post=offer_attempt(b,id,local,Ok(first),Ghost(p));
    let claim=peer_attempt(c,oldest,Ok(last),Ghost(r));
    proof {
        if post==(x.ready[x.put].next,Ok::<bool,u64>(true))
          && claim==(x.ready[x.steal].next,Ok::<Option<u8>,u64>(Some(id))) {
            latest_post(x,labels);
            assert(shipped(x,d));
            stolen(x,d);
            if edits(x) && local {
                pin_chain(x,id,x.steal);
                assert(false);
            }
        }
    }
    (post,claim)
}
}
