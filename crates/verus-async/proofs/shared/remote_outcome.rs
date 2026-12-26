// Called after the worker has released its admission credit. Ownership
// of a completed output moves to the observing handle or its destructor.
verus! {
fn consume<R,H,W,B>(result:&mut Slot<R,W>,receipt:&mut Option<H>,value:R,abandon:bool,worker:&mut Option<Option<B>>)
        ->(out:(R,H,Option<W>,bool,Option<B>))
    requires *old(result) is Waiting,old(receipt).is_some(),
    ensures *final(result)==Slot::<R,W>::Taken,final(receipt).is_none(),
        out.0==value,out.1==old(receipt).unwrap(),out.3==!abandon,
        final(worker).is_none(),out.4==match *old(worker) {Some(w)=>w,None=>None},
        match *old(result) { Slot::Waiting(w)=>out.2==w,_=>false },
{
    let (old,reply)=resolve_pair(worker,result,value);
    let wake=match reply {
        Ok(w)=>w,
        Err(unused)=>{assert(false);return (unused,receipt.take().unwrap(),None,false,old);}
    };
    let previous=if abandon {
        withdraw_pair(worker,result).1
    } else {
        observe(result,None).0
    };
    let owner=if abandon {
        receipt.take().unwrap()
    } else {
        release_receipt(receipt,&previous).unwrap()
    };
    match previous {
        Slot::Finished(v)=>(v,owner,wake,!abandon && !cfg!(discard_observed_control),old),
        _=>{assert(false);unreachable!()}
    }
}
}

// Handle::drop wins the lock before resolve. It owns the previous
// observer and wakes only an armed worker. A late result must come
// back intact for destruction, without another parent notification.
verus! {
fn withdraw_before<R,H,W,B>(result:&mut Slot<R,W>,receipt:&mut Option<H>,
        worker:&mut Option<Option<B>>,value:R)->(out:(R,H,Option<W>,Option<B>))
    requires *old(result) is Waiting,old(receipt).is_some(),
    ensures *final(result)==Slot::<R,W>::Taken,final(receipt).is_none(),final(worker).is_none(),
        out.0==value,out.1==old(receipt).unwrap(),
        *old(result)==Slot::<R,W>::Waiting(out.2),
        out.3==match *old(worker) {Some(w)=>w,None=>None},
{
    let (due,previous)=withdraw_pair(worker,result);
    let owner=receipt.take().unwrap();
    let removed=match previous {
        Slot::Waiting(w)=>w,
        _=>{assert(false);unreachable!()}
    };
    let (repeated,resolution)=resolve_pair(worker,result,value);
    assert(repeated.is_none());
    let rejected=resolution.err().unwrap();
    (rejected,owner,removed,if cfg!(miss_worker_control) {None} else {due})
}
}
