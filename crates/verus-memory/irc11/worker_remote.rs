// A first dispatch may enter Inline::poll but skip the user future
// because its separate remote receipt has already been disarmed.
include!("worker_lease.rs");
mod reply {
    // This pinned iRC11 vstd predates the transparent Poll declaration.
    verus! {
    #[verifier::external_type_specification]
    #[verifier::accept_recursive_types(T)]
    pub struct ExPoll<T>(core::task::Poll<T>);
    }
    include!("../../verus-async/proofs/remote.rs");
    include!("../../verus-async/proofs/shared/receipt.rs");
    include!("../../ritsu/proofs/shared/inline_steps.rs");
    include!("../../ritsu/proofs/shared/inline_exit.rs");
    include!("worker_lane_exit.rs");
    include!("../../verus-async/proofs/shared/remote_outcome.rs");
    verus! {
    pub(super) fn pending_abort<F>(body:PPtr<Option<F>>,perm:Tracked<PointsTo<Option<F>>>,
            credit:&mut Option<usize>,worker:&mut Option<Option<u8>>,byte:u8,parent:Option<usize>,
            prior:u8,Ghost(a):Ghost<LeaseTrace>,Ghost(lane):Ghost<usize>)
            ->(out:(Option<u8>,Tracked<PointsTo<Option<F>>>))
        requires perm@.pptr()==body,perm@.is_init(),perm@.value().is_some(),
            old(credit).is_some(),old(credit).unwrap()==lane as int*7+a.index,old(worker).is_some(),
            holds(a),prior==a.mask[a.release].previous,
        ensures *final(credit)==*old(credit),final(worker).is_none(),out.1@==perm@,
            ({let due=out.0;due==Some(byte)}),
    {
        let same=matches!(*worker,Some(Some(w)) if w==byte);
        let poll=match worker_plan(worker,same) {
            Some(run)=>run,
            None=>arm(worker,byte).0,
        };
        assert(poll);
        let mut state=Exit{body,perm,locked:true,returned:None,worker:*worker,
            slot:Slot::<Result<(),()>,usize>::Waiting(parent),sent:None,rejected:None};
        let mut bit=0u8;
        let result=release_exit(&mut state,credit,Some(Ok(Poll::Pending)),true,
            prior,&mut bit,Ghost(a),Ghost(lane));
        assert(result==Poll::<()>::Pending && bit==0 && !state.locked);
        assert(state.worker==*worker && state.sent.is_none() && state.returned.is_none());
        let wake=disarm(worker);
        (if cfg!(forget_abort_wake_control) {None} else {wake},state.perm)
    }

    pub fn settle<C,T>(credit:&mut Option<C>,byte:u8,value:Option<T>,early:bool)
            ->(out:(C,Option<T>,Option<Option<u8>>,bool))
        requires old(credit).is_some(),early ==> value.is_none(),
        ensures final(credit).is_none(),out.0==old(credit).unwrap(),out.1==value,
            out.2==if early {None} else {Some(Some(byte))},out.3==!early,
    {
        let mut worker=Some(None::<u8>);
        if early {
            let captured=disarm(&mut worker);
            assert(captured.is_none());
        }
        let run=match worker_plan(&worker,false) {
            Some(active)=>active,
            None=>arm(&mut worker,byte).0,
        };
        let outcome=if run {value} else {None};
        let (released,result)=terminal_inline(credit,outcome,run);
        (released,result,worker,run)
    }

    pub fn unstarted<C,T>(credit:&mut Option<C>)->(out:(C,Option<T>))
        requires old(credit).is_some(),
        ensures final(credit).is_none(),out==(old(credit).unwrap(),None::<T>),
    {
        terminal_inline(credit,None::<T>,false)
    }

    pub fn publish<T,H>(receipt:&mut Option<H>,mut worker:Option<Option<u8>>,byte:u8,
            result:Option<T>,abandoned:bool,before:bool,clean:bool,parent:Option<usize>)
            ->(out:(H,Option<T>,Option<T>,Option<usize>,Option<usize>,Option<u8>))
        requires old(receipt).is_some(),worker.is_none() || worker==Some(None) || worker==Some(Some(byte)),
        ensures final(receipt).is_none(),out.0==old(receipt).unwrap(),
            out.1==if !abandoned && clean {result} else {None},
            out.2==if abandoned || !clean {result} else {None},
            out.3==if before && abandoned {None} else {parent},
            out.4==if before && abandoned {parent} else {None},
            out.5==if before && abandoned && worker==Some(Some(byte)) {Some(byte)} else {None},
    {
        let mut slot=Slot::<Option<T>,usize>::Waiting(parent);
        let run=matches!(worker,Some(Some(_)));
        let (deliver,reject)=after_cleanup(result,None,clean);
        if abandoned && before {
            let (unused,owner,removed,due)=withdraw_before(&mut slot,receipt,&mut worker,deliver);
            return (owner,None,if clean {unused} else {reject.unwrap()},None,removed,due);
        }
        let (finished,owner,wake,observed,old)=consume(&mut slot,receipt,deliver,abandoned,&mut worker);
        assert(old==if run {Some(byte)} else {None});
        let discarded=if clean {None} else {reject.unwrap()};
        if observed {
            (owner,finished,discarded,wake,None,None)
        } else {
            (owner,None,if clean {finished} else {discarded},wake,None,None)
        }
    }

    pub fn first_poll<C,T,H>(credit:&mut Option<C>,receipt:&mut Option<H>,byte:u8,
            value:Option<T>,early:bool,abandoned:bool,clean:bool,parent:Option<usize>)
            ->(out:(C,H,bool,Option<T>,Option<T>,Option<usize>))
        requires old(credit).is_some(),old(receipt).is_some(),early ==> value.is_none(),
        ensures final(credit).is_none(),final(receipt).is_none(),
            out.0==old(credit).unwrap(),out.1==old(receipt).unwrap(),out.2==!early,
            out.3==if !abandoned && clean {value} else {None},
            out.4==if abandoned || !clean {value} else {None},
            out.5==parent,
    {
        let (released,result,worker,run)=settle(credit,byte,value,early);
        let (owner,seen,discarded,wake,_,_)=publish(receipt,worker,byte,result,abandoned,false,clean,parent);
        (released,owner,run,seen,discarded,wake)
    }
    }
}

verus! {
// Ticket AbortHandle and RemoteTask::abort are different paths. The
// ticket gate permits this poll. Remote control may reject the first
// registration, in which case no user poll runs.
fn remote_round<C,H,T>(lease:C,handle:H,value:Option<T>,parent:Option<usize>,
        early:bool,abandoned:bool,clean:bool,free:&mut Vec<usize>,live:&mut usize,
        count:&mut usize,capacity:usize,current:u64,put:Result<u64,u64>,
        head:u64,take:Result<u64,u64>,previous:u8,Ghost(set):Ghost<Set<usize>>,
        Ghost(r):Ghost<Round>)->(out:(C,H,bool,Option<T>,Option<T>,Option<usize>))
    requires admitted(r,capacity,set,old(free)@,*old(live),*old(count),current,put),
        head==r.f.q[r.last].previous,take==Ok(head),previous==r.finish.previous,
        early ==> value.is_none(),
    ensures final(free)@==old(free)@,*final(live)==*old(live),*final(count)==*old(count),
        r.f.frames[0].post[r.byte as int].generation==r.retired.generation,
        !r.retired.draining,r.finish.start.contains(r.initial.gate.end),
        out.0==lease,out.1==handle,out.2==!early,
        out.3==if !abandoned && clean {value} else {None},
        out.4==if abandoned || !clean {value} else {None},
        out.5==parent,
{
    let ghost id=old(free)@.last();
    let mut job=Some(*free.last().unwrap());
    let mut credit=Some(lease);
    let mut receipt=Some(handle);
    let slot=receive_first(free,live,count,capacity,current,put,head,take,Ghost(set),Ghost(r));
    let (shard,byte)=routes::locate(slot);
    let enter=observed_poll(false);
    assert(enter);
    let resolution=reply::first_poll(&mut credit,&mut receipt,byte,value,early,abandoned,clean,parent);
    assert(credit.is_none() && receipt.is_none());
    let retired=take_job(&mut job,false).unwrap();
    assert(retired==slot && job.is_none());
    let debt=guard_finish(previous,slot,capacity,shard,live,free,count,Ghost(set.insert(id)),
        Ghost(r.after_begin),Ghost(r.retired),Ghost(r.finish),Ghost(false));
    proof {
        assert(!debt);
        assert(free@ =~= old(free)@);
        assert(set.insert(id).remove(id) =~= set);
    }
    resolution
}
}
