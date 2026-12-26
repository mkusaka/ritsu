include!("uring.rs");
include!("../src/submission_steps.rs");
macro_rules! checked_plan {
    (pub(crate) fn supported($o:ident:u64,$l:ident:usize)->bool $body:block) => {
        verus! {
            fn supported($o:u64,$l:usize)->(out:bool)
                ensures out <==> ($o<=i64::MAX && $l<=i32::MAX),
            $body
        }
    };
    ($entry:item fn plan($p:ident:*mut u8,$l:ident:usize,$o:ident:u64,$t:ident:u64,$w:ident:bool)->Option<EntryPlan> $body:block) => {
        verus! {
            $entry
            fn plan($p:*mut u8,$l:usize,$o:u64,$t:u64,$w:bool)->(out:Option<EntryPlan>)
                ensures out.is_some() <==> (0<$l<=i32::MAX && $o<=i64::MAX && $t!=u64::MAX),
                    out.is_some() ==> {
                        let e=out.unwrap();
                        &&& e.base==$p
                        &&& e.len==$l
                        &&& e.offset==$o
                        &&& e.token==$t
                        &&& e.write==$w
                    },
            $body
        }
    };
}
submission_bounds!(checked_plan);
submission_steps!(checked_plan);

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
