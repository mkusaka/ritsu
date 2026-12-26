// Instantiate the same exit sequence with a destination lease history.
// The worker returns that exact position before publishing the outcome.
use super::{LeaseTrace,holds,lane_release};
use vstd::simple_pptr::{PPtr,PointsTo};
verus! {
fn release_destination<F,T>(state:&mut Exit<F,T,u8,usize>,credit:usize,
        prior:u8,returned:&mut u8,Ghost(a):Ghost<LeaseTrace>,Ghost(lane):Ghost<usize>)
    requires !old(state).locked,old(state).returned.is_none(),holds(a),
        credit==lane as int*7+a.index,prior==a.mask[a.release].previous,
    ensures *final(state)==(Exit{returned:Some(credit),..*old(state)}),
        prior|*final(returned)==a.mask[a.release].next,*final(returned)==1u8<<a.index,
{
    state.release(credit);
    *returned=lane_release(credit,prior,Ghost(a),Ghost(lane)).1;
}

fn release_exit<F,T>(state:&mut Exit<F,T,u8,usize>,credit:&mut Option<usize>,
        poll:Option<Result<Poll<T>,()>>,clean:bool,prior:u8,returned:&mut u8,
        Ghost(a):Ghost<LeaseTrace>,Ghost(lane):Ghost<usize>)->(out:Poll<()>)
    requires old(state).owns(),old(state).locked,old(state).perm@.value().is_some(),
        old(state).returned.is_none(),old(state).sent.is_none(),old(state).rejected.is_none(),
        old(credit).is_some(),old(credit).unwrap()==lane as int*7+a.index,
        holds(a),prior==a.mask[a.release].previous,
    ensures final(state).owns(),final(state).body==old(state).body,
        if poll==Some(Ok(Poll::<T>::Pending)) {
            &&& out==Poll::<()>::Pending && *final(returned)==*old(returned)
            &&& *final(credit)==*old(credit) && *final(state)==(Exit{locked:false,..*old(state)})
        } else {
            &&& out==Poll::Ready(()) && final(credit).is_none()
            &&& final(state).perm@.value().is_none() && !final(state).locked
            &&& final(state).returned==*old(credit)
            &&& *final(returned)==1u8<<a.index && prior|*final(returned)==a.mask[a.release].next
            &&& final(state).worker.is_none() && final(state).sent.is_some()
            &&& final(state).sent.unwrap().0==match old(state).worker {Some(w)=>w,None=>None}
            &&& finished(old(state).slot,if clean {answer(poll)} else {Err(())},
                    final(state).slot,final(state).sent.unwrap().1)
            &&& final(state).rejected==if clean {None} else {Some(answer(poll))}
        },
{
    let trace=Ghost(a);
    let number=Ghost(lane);
    exit_steps!(credit,poll,(),
        destroy:state.destroy(clean),unlock:state.unlock(credit.is_some()),
        release:|c| release_destination(state,c,prior,returned,trace,number),
        resolve:|r| state.publish(r),
        discard:|v| state.dispose(v),
    )
}
}

verus! {
pub(super) fn finish_body<F,T,H>(body:PPtr<Option<F>>,perm:Tracked<PointsTo<Option<F>>>,
        credit:&mut Option<usize>,receipt:&mut Option<H>,byte:u8,value:Option<T>,
        mut worker:Option<Option<u8>>,early:bool,abandoned:bool,before:bool,clean:bool,parent:Option<usize>,prior:u8,
        Ghost(a):Ghost<LeaseTrace>,Ghost(lane):Ghost<usize>)
        ->(out:(Tracked<PointsTo<Option<F>>>,H,bool,Option<T>,Option<T>,Option<usize>,Option<usize>,Option<u8>,u8))
    requires perm@.pptr()==body,perm@.is_init(),perm@.value().is_some(),
        old(credit).is_some(),old(credit).unwrap()==lane as int*7+a.index,
        holds(a),prior==a.mask[a.release].previous,
        old(receipt).is_some(),early ==> value.is_none(),!early ==> worker==Some(None::<u8>),
    ensures final(credit).is_none(),final(receipt).is_none(),
        out.0@.pptr()==body,out.0@.is_init(),out.0@.value().is_none(),
        out.1==old(receipt).unwrap(),out.2==!early,
        out.3==if !abandoned && clean {value} else {None},
        out.4==if abandoned || !clean {value} else {None},
        out.5==if abandoned && before {None} else {parent},
        out.6==if abandoned && before {parent} else {None},
        out.7==if abandoned && before && !early {Some(byte)} else {None},
        prior|out.8==a.mask[a.release].next,out.8==1u8<<a.index,
{
    if early {let _=disarm(&mut worker);}
    let run=match worker_plan(&worker,false) {
        Some(active)=>active,
        None=>arm(&mut worker,byte).0,
    };
    let poll=if run {
        match value {
            Some(v)=>Some(Ok(Poll::Ready(v))),
            None=>Some(Err(())),
        }
    } else {None};
    let mut state=Exit{body,perm,locked:true,returned:None,worker,
        slot:Slot::<Result<T,()>,usize>::Waiting(parent),sent:None,rejected:None};
    let (due,removed)=if abandoned && before {
        let (w,prior)=withdraw_pair(&mut state.worker,&mut state.slot);
        let Slot::Waiting(old)=prior else {unreachable!()};
        (w,old)
    } else {(None,None)};
    let mut bit=0u8;
    let done=release_exit(&mut state,credit,poll,clean,prior,&mut bit,Ghost(a),Ghost(lane));
    assert(done==Poll::Ready(()));
    let (_,outcome)=state.sent.unwrap();
    let (v,wake,owner)=if abandoned && before {
        (outcome.err().unwrap(),None,receipt.take().unwrap())
    } else {
        let wake=outcome.ok().unwrap();
        let old=if abandoned {withdraw_pair(&mut state.worker,&mut state.slot).1}
            else {observe(&mut state.slot,None).0};
        let owner=if abandoned {receipt.take().unwrap()}
            else {release_receipt(receipt,&old).unwrap()};
        let Slot::Finished(v)=old else {unreachable!()};
        (v,wake,owner)
    };
    let (seen,rejected)=if !clean {(None,state.rejected.unwrap().ok())}
        else if abandoned {(None,v.ok())} else {(v.ok(),None)};
    (state.perm,owner,run,seen,rejected,wake,removed,due,bit)
}
}
