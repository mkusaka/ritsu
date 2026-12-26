// A suspended worker might never be polled again. Its stability proof
// must not assume a future lease-release RMW or an eventual observer.
verus! {
pub(super) fn pending_registered<F>(body:PPtr<Option<F>>,perm:Tracked<PointsTo<Option<F>>>,
        credit:&mut Option<usize>,worker:&mut Option<Option<u8>>,byte:u8,parent:Option<usize>)
        ->(out:Tracked<PointsTo<Option<F>>>)
    requires perm@.pptr()==body,perm@.is_init(),perm@.value().is_some(),
        old(credit).is_some(),old(worker).is_some(),
    ensures *final(credit)==*old(credit),*final(worker)==Some(Some(byte)),out@==perm@,
{
    let same=matches!(*worker,Some(Some(w)) if w==byte);
    let poll=match worker_plan(worker,same) {
        Some(run)=>run,
        None=>arm(worker,byte).0,
    };
    assert(poll);
    let mut state=Exit{body,perm,locked:true,returned:None,worker:*worker,
        slot:Slot::<Result<(),()>,usize>::Waiting(parent),sent:None,rejected:None};
    let result=project_exit(&mut state,credit,Some(Ok(Poll::Pending)),true);
    assert(result==Poll::<()>::Pending && !state.locked);
    assert(state.worker==*worker && state.sent.is_none() && state.returned.is_none());
    assert(state.slot==Slot::<Result<(),()>,usize>::Waiting(parent));
    state.perm
}

pub(super) fn pending_abort<F>(body:PPtr<Option<F>>,perm:Tracked<PointsTo<Option<F>>>,
        credit:&mut Option<usize>,worker:&mut Option<Option<u8>>,byte:u8,parent:Option<usize>)
        ->(out:(Option<u8>,Tracked<PointsTo<Option<F>>>))
    requires perm@.pptr()==body,perm@.is_init(),perm@.value().is_some(),
        old(credit).is_some(),old(worker).is_some(),
    ensures *final(credit)==*old(credit),final(worker).is_none(),out.1@==perm@,
        ({let due=out.0;due==Some(byte)}),
{
    let right=pending_registered(body,perm,credit,worker,byte,parent);
    let wake=disarm(worker);
    (if cfg!(forget_abort_wake_control) {None} else {wake},right)
}
}
