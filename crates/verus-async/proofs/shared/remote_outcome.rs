// Called after the worker has released its admission credit. Ownership
// of a completed output moves to the observing handle or its destructor.
verus! {
fn consume<R,H,W>(result:&mut Slot<R,W>,receipt:&mut Option<H>,value:R,abandon:bool)
        ->(out:(R,H,Option<W>,bool))
    requires *old(result) is Waiting,old(receipt).is_some(),
    ensures *final(result)==Slot::<R,W>::Taken,final(receipt).is_none(),
        out.0==value,out.1==old(receipt).unwrap(),out.3==!abandon,
        match *old(result) { Slot::Waiting(w)=>out.2==w,_=>false },
{
    let wake=match finish(result,value) {
        Ok(w)=>w,
        Err(unused)=>{assert(false);return (unused,receipt.take().unwrap(),None,false);}
    };
    let previous=if abandon {
        withdraw(result)
    } else {
        observe(result,None).0
    };
    let owner=if abandon {
        receipt.take().unwrap()
    } else {
        release_receipt(receipt,&previous).unwrap()
    };
    match previous {
        Slot::Finished(v)=>(v,owner,wake,!abandon && !cfg!(discard_observed_control)),
        _=>{assert(false);unreachable!()}
    }
}
}
