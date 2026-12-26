// Inline::drop invokes step(None). A parked worker still holds the
// registered wake when the lease is released. Resolution must disarm
// that wake without running the user future.
verus! {
pub(super) fn drop_body<F,H>(body:PPtr<Option<F>>,perm:Tracked<PointsTo<Option<F>>>,
        credit:&mut Option<usize>,receipt:&mut Option<H>,worker:&mut Option<Option<u8>>,
        clean:bool,parent:Option<usize>,prior:u8,Ghost(a):Ghost<LeaseTrace>,Ghost(lane):Ghost<usize>)
        ->(out:(Tracked<PointsTo<Option<F>>>,H,Option<u8>,Option<usize>,u8))
    requires perm@.pptr()==body,perm@.is_init(),perm@.value().is_some(),
        old(credit).is_some(),old(credit).unwrap()==lane as int*7+a.index,
        holds(a),prior==a.mask[a.release].previous,old(receipt).is_some(),old(worker).is_some(),
    ensures final(credit).is_none(),final(receipt).is_none(),final(worker).is_none(),
        out.0@.pptr()==body,out.0@.is_init(),out.0@.value().is_none(),
        out.1==old(receipt).unwrap(),out.2==old(worker).unwrap(),out.3==parent,
        prior|out.4==a.mask[a.release].next,out.4==1u8<<a.index,
{
    let mut state=Exit{body,perm,locked:true,returned:None,worker:worker.take(),
        slot:Slot::<Result<(),()>,usize>::Waiting(parent),sent:None,rejected:None};
    let mut bit=0u8;
    let done=release_exit(&mut state,credit,None,clean,prior,&mut bit,Ghost(a),Ghost(lane));
    assert(done==Poll::Ready(()));
    let (old,outcome)=state.sent.unwrap();
    let wake=outcome.ok().unwrap();
    let previous=observe(&mut state.slot,None).0;
    assert(previous==Slot::<Result<(),()>,usize>::Finished(Err(())));
    assert(state.worker.is_none() && state.slot==Slot::<Result<(),()>,usize>::Taken);
    let owner=release_receipt(receipt,&previous).unwrap();
    (state.perm,owner,old,wake,bit)
}
}
