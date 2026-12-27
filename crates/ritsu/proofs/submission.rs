include!("uring.rs");
#[path = "../src/submission_steps.rs"]
mod submission_steps;
pub(crate) use submission_steps::{EntryPlan, plan, supported};
verus! {
// Preserve the same allocation and deallocation authority from the SQ
// plan to the exact completion or the retained recovery slot.
fn submit_region<const N:usize>(owner:FlightRight<[u8;N]>,Ghost(v):Ghost<[u8;N]>,
    epoch:u64,n:usize,i:usize,pending:usize,offset:u64,write:bool,armed:bool,events:Vec<(u64,i32)>,
    image:[u8;N],changed:usize)
    ->(out:Result<[u8;N],FlightRight<[u8;N]>>)
    requires 0<N<=i32::MAX, holds(owner,v),size_of::<[u8;N]>()==N,
        epoch<u64::MAX/256,i<n<=256,offset<=i64::MAX, changed<=N,
        forall|j:int| changed<=j<N ==> #[trigger] image[j]==v[j],
    ensures out.is_ok() <==> (i>=consumed_prefix_spec(n,pending) || terminal(events@,(epoch*256+i) as u64,pending,armed)),
        match out {
            Ok(bytes)=>bytes==(if i>=consumed_prefix_spec(n,pending) || write {v} else {image}),
            Err(r)=>r.data==owner.data && holds(r,if write {v} else {image}),
        },
        match out { Ok(bytes)=>forall|j:int| changed<=j<N ==> #[trigger] bytes[j]==v[j], Err(_)=>true },
{
    let tag=data_tag(epoch,i).unwrap();
    let e=plan(owner.data as *mut u8,N,offset,tag,write).unwrap();
    assert(e.base.addr()==owner.free@.addr());
    assert(e.base@.provenance==owner.free@.provenance());
    assert(e.len==owner.free@.size());
    assert(e.token%256==i) by(nonlinear_arith)
        requires e.token==epoch*256+i,i<256;
    let consumed=consumed_prefix(n,pending);
    let mut slot=Some(owner);
    if let Some(unsubmitted)=withdraw(&mut slot,i,consumed) {
        return Ok(release_payload(unsubmitted,Ghost(v)));
    }
    let mut live=slot.unwrap();
    // A read may modify a prefix. No CQE status is inferred from it.
    if !e.write {
        ptr_mut_write(live.data,Tracked(live.bytes.borrow_mut()),image);
    }
    let ghost after=if write {v} else {image};
    assert(holds(live,after));
    match drain_history(live,n,pending,e.token,armed,events) {
        Ok(done)=>Ok(release_payload(done,Ghost(after))),
        Err(retained)=>Err(retained),
    }
}
}
