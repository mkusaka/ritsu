// Inserted inside fleet::execution by scripts/vacancy-proof.py.
// The third field tags the queued payload with its immutable serial.
// The worker and movement policy complete the fleet identity.
use crate::{Locked,locked_submit,locked_dispatch};
verus! {
spec fn identity<F>(w:nat,item:(bool,F,u64))->Job {
    Job{serial:item.2 as nat,home:w,movable:item.0}
}

spec fn queue_ids<F>(w:nat,q:Seq<(bool,F,u64)>)->Seq<Job> {
    q.map(|i:int,item:(bool,F,u64)| identity(w,item))
}

spec fn lane_represents<F,H>(physical:Locked<F,H>,s:Inbox,returned:usize)->bool {
    let ids=queue_ids(s.worker,physical.queue@);
    &&& physical.live==s.live+returned
    &&& physical.closed==s.closed
    &&& physical.queue.len()<=s.live
    &&& physical.movable<=physical.queue.len()
    &&& ids.no_duplicates()
    &&& ids.to_set()==s.queued
}

proof fn append_ids<F>(w:nat,q:Seq<(bool,F,u64)>,item:(bool,F,u64))
    ensures queue_ids(w,q.push(item))==queue_ids(w,q).push(identity(w,item)),
{
    let after=queue_ids(w,q.push(item));
    let before=queue_ids(w,q);
    assert(after =~= before.push(identity(w,item))) by {
        assert forall|i:int|0<=i<after.len() implies
            #[trigger] after[i]==before.push(identity(w,item))[i] by {
            if i<q.len() {assert(q.push(item)[i]==q[i]);}
            else {assert(q.push(item)[i]==item);}
        }
    }
}

#[verifier::spinoff_prover]
fn checked_admit<F,H>(inbox:&mut Locked<F,H>,cap:usize,returned:usize,
        movable:bool,directory:bool,future:F,serial:u64,Ghost(f):Ghost<Fleet>,Ghost(w):Ghost<nat>)
        ->(out:(u64,Option<H>))
    requires consistent(f,cap as nat),f.workers.contains_key(w),
        lane_represents(*old(inbox),f.workers[w],returned),old(inbox).live<=cap,
        !old(inbox).closed,!old(inbox).refusing,f.workers[w].live<cap,movable ==> directory,
        !f.jobs.contains_key(identity(w,(movable,future,serial))),
    ensures out==(serial,old(inbox).waiter),final(inbox).live+returned==old(inbox).live+1,
        final(inbox).movable==old(inbox).movable+(if movable {1int} else {0int}),
        !final(inbox).closed,final(inbox).waiter.is_none(),({
        let j=identity(w,(movable,future,serial));
        let after=evolve(f,j,Action::Admit);
        &&& allowed(f,cap as nat,j,Action::Admit)
        &&& consistent(after,cap as nat)
        &&& lane_represents(*final(inbox),after.workers[w],0)
        &&& final(inbox).queue@==old(inbox).queue@.push((movable,future,serial))
        &&& changed(queue_ids(w,old(inbox).queue@),queue_ids(w,final(inbox).queue@),LaneEdit::Offer(j))
    }),
{
    let ghost j=identity(w,(movable,future,serial));
    proof {
        assert(ties(f,w,j));
        assert(!f.workers[w].queued.contains(j));
        preserve(f,cap as nat,j,Action::Admit);
    }
    let (status,wake)=locked_submit(inbox,cap,returned,movable,directory,future,serial);
    proof {
        let ids=queue_ids(w,old(inbox).queue@);
        append_ids(w,old(inbox).queue@,(movable,future,serial));
        ids.lemma_push_to_set_commute(j);
        assert(!ids.contains(j));
        assert(ids.push(j).no_duplicates());
        assert(ids.push(j).to_set() =~= ids.to_set().insert(j));
    }
    match status {
        Ok(id)=>(id,wake),
        Err(_)=>{assert(false);(0,wake)}
    }
}
}

// Removing one physical index preserves all other identity owners.
// The index may be the FIFO head or an interior movable job.
verus! {
spec fn lift_index(i:int,at:int)->int {
    if i<at {i} else {i+1}
}

#[verifier::spinoff_prover]
proof fn remove_ids<F>(w:nat,q:Seq<(bool,F,u64)>,at:int)
    requires 0<=at<q.len(),queue_ids(w,q).no_duplicates(),
    ensures queue_ids(w,q.remove(at))==queue_ids(w,q).remove(at),
        queue_ids(w,q.remove(at)).no_duplicates(),
        queue_ids(w,q.remove(at)).to_set()==queue_ids(w,q).to_set().remove(identity(w,q[at])),
{
    let ids=queue_ids(w,q);
    let rest=queue_ids(w,q.remove(at));
    assert forall|i:int|0<=i<rest.len() implies
        #[trigger] rest[i]==ids[lift_index(i,at)] by {
        assert(q.remove(at)[i]==q[lift_index(i,at)]);
    }
    assert forall|i:int,k:int|0<=i<rest.len() && 0<=k<rest.len() && i!=k implies
        #[trigger] rest[i]!=#[trigger] rest[k] by {
        assert(lift_index(i,at)!=lift_index(k,at));
        assert(ids[lift_index(i,at)]!=ids[lift_index(k,at)]);
    }
    assert(rest =~= ids.remove(at));
    assert(rest.no_duplicates());
    assert forall|j:Job| #[trigger] rest.to_set().contains(j)==ids.to_set().remove(ids[at]).contains(j) by {
        if rest.contains(j) {
            let i=choose|i:int|0<=i<rest.len() && rest[i]==j;
            assert(ids[lift_index(i,at)]==j);
            assert(ids[lift_index(i,at)]!=ids[at]);
        }
        if ids.contains(j) && j!=ids[at] {
            let k=choose|k:int|0<=k<ids.len() && ids[k]==j;
            let i=if k<at {k} else {k-1};
            assert(lift_index(i,at)==k);
            assert(rest[i]==j);
        }
    }
    assert(rest.to_set() =~= ids.to_set().remove(ids[at]));
}

#[verifier::spinoff_prover]
fn checked_dispatch<F,H>(inbox:&mut Locked<F,H>,directory:bool,waiter:H,
        Ghost(f):Ghost<Fleet>,Ghost(w):Ghost<nat>,Ghost(cap):Ghost<nat>,Ghost(prior_count):Ghost<usize>)
        ->(out:((bool,F,u64),bool))
    requires consistent(f,cap),f.workers.contains_key(w),
        lane_represents(*old(inbox),f.workers[w],prior_count),!old(inbox).closed,old(inbox).queue.len()>0,
        if old(inbox).queue@[0].0 {directory && old(inbox).movable>0}
        else {old(inbox).movable<old(inbox).queue.len()},
    ensures out.0==old(inbox).queue@[0],out.1==(old(inbox).queue.len()>1),
        final(inbox).live==old(inbox).live,!final(inbox).closed,
        final(inbox).queue@==old(inbox).queue@.remove(0),
        final(inbox).waiter==if old(inbox).waiter.is_some() {old(inbox).waiter} else {Some(waiter)},({
        let j=identity(w,out.0);
        let after=evolve(f,j,Action::Install(w));
        &&& allowed(f,cap,j,Action::Install(w))
        &&& consistent(after,cap)
        &&& lane_represents(*final(inbox),after.workers[w],prior_count)
        &&& held_for_callback(after,j,w)
        &&& changed(queue_ids(w,old(inbox).queue@),queue_ids(w,final(inbox).queue@),LaneEdit::Take(0))
    }),
{
    let ghost q=old(inbox).queue@;
    let ghost j=identity(w,q[0]);
    proof {
        assert(queue_ids(w,q)[0]==j);
        assert(f.workers[w].queued.contains(j));
        assert(ties(f,w,j));
        assert(allowed(f,cap,j,Action::Install(w)));
        assert(sound(f.jobs[j]));
        preserve(f,cap,j,Action::Install(w));
        remove_ids(w,q,0);
    }
    let (job,more,stop)=locked_dispatch(inbox,directory,waiter,true);
    (job.unwrap(),more)
}
}

// The linked admission deque supplies the newest movable index. The
// destination consumes its returns, but the source may retain arbitrary
// undrained credits during the transfer.
verus! {
#[verifier::spinoff_prover]
fn checked_steal<F,H>(src:&mut Locked<F,H>,dst:&mut Locked<F,H>,id:usize,victim:usize,
        at:usize,returned:usize,cap:usize,Ghost(f):Ghost<Fleet>,Ghost(stale):Ghost<usize>)
        ->(out:Option<((bool,F,u64),usize)>)
    requires consistent(f,cap as nat),id!=victim,
        f.workers.contains_key(id as nat),f.workers.contains_key(victim as nat),
        lane_represents(*old(src),f.workers[victim as nat],stale),
        lane_represents(*old(dst),f.workers[id as nat],returned),
        !old(src).closed,!old(dst).closed,old(src).live<=cap,old(dst).live<=cap,
        f.workers[id as nat].live<cap,old(dst).queue.len()==0,old(src).movable>0,
        at<old(src).queue.len(),old(src).queue@[at as int].0,
        forall|i:int|at<i<old(src).queue.len() ==> !(#[trigger] old(src).queue@[i]).0,
    ensures out==Some((old(src).queue@[at as int],id)),
        final(src).queue@==old(src).queue@.remove(at as int),
        !final(dst).idle,final(src).movable+1==old(src).movable,
        final(src).work==(old(src).work && old(src).movable>1),
        final(src).live+final(dst).live+returned==old(src).live+old(dst).live,({
            let j=identity(victim as nat,old(src).queue@[at as int]);
            let after=evolve(f,j,Action::Install(id as nat));
            &&& allowed(f,cap as nat,j,Action::Install(id as nat))
            &&& consistent(after,cap as nat)
            &&& lane_represents(*final(src),after.workers[victim as nat],stale)
            &&& lane_represents(*final(dst),after.workers[id as nat],0)
            &&& held_for_callback(after,j,id as nat)
            &&& changed(queue_ids(victim as nat,old(src).queue@),
                queue_ids(victim as nat,final(src).queue@),LaneEdit::Take(at as int))
            &&& changed(queue_ids(id as nat,old(dst).queue@),
                queue_ids(id as nat,final(dst).queue@),LaneEdit::Keep)
        }),
{
    proof {
        let q=old(src).queue@;
        let w=victim as nat;
        let d=id as nat;
        let j=identity(w,q[at as int]);
        assert(queue_ids(w,q)[at as int]==j);
        assert(f.workers[w].queued.contains(j));
        assert(ties(f,w,j));
        let empty=queue_ids(d,old(dst).queue@);
        assert(empty.len()==0);
        assert(empty.to_set() =~= Set::<Job>::empty());
        assert(eligible(f.workers[w],f.workers[d],j,cap as nat));
        assert(allowed(f,cap as nat,j,Action::Install(d)));
        assert(sound(f.jobs[j]));
        preserve(f,cap as nat,j,Action::Install(d));
        remove_ids(w,q,at as int);
    }
    // STEAL_ENTRY
}
}

// Any represented FIFO sampled while the installed job is in a vacancy
// callback excludes that job. Other identities may be admitted, stolen,
// polled, aborted and released during the interval.
verus! {
#[verifier::spinoff_prover]
proof fn callback_excludes_fifo<F,H>(states:Seq<Fleet>,events:Seq<(Job,Action)>,cap:nat,
        n:nat,j:Job,w:nat,lane:nat,physical:Locked<F,H>,returned:usize)
    requires states.len()==events.len()+1,n<=events.len(),consistent(states[0],cap),
        follows(states,events,cap),held_for_callback(states[0],j,w),
        forall|i:int|0<=i<n ==> concurrent(j,events[i]),
        states[n as int].workers.contains_key(lane),
        lane_represents(physical,states[n as int].workers[lane],returned),
    ensures !queue_ids(lane,physical.queue@).contains(j),
        states[n as int].workers[lane].held.contains(j)==(lane==w),
        forall|i:int|0<=i<physical.queue.len() ==> #[trigger] identity(lane,physical.queue@[i])!=j,
{
    callback_interval(states,events,cap,n,j,w);
    let f=states[n as int];
    let ids=queue_ids(lane,physical.queue@);
    assert(ties(f,lane,j));
    assert(f.workers[lane].worker==lane);
    assert(!ids.to_set().contains(j));
    assert forall|i:int|0<=i<physical.queue.len() implies
        #[trigger] identity(lane,physical.queue@[i])!=j by {
        assert(ids[i]==identity(lane,physical.queue@[i]));
    }
}

// The worker rechecks close after callbacks. When shutdown won the
// recheck, a single physical release retires the installed identity.
// The next consumer sees no other pending credits at this cut.
#[verifier::spinoff_prover]
fn retire_closed<F,H>(dst:&mut Locked<F,H>,pending:crate::live::Closing,
        Ghost(prior):Ghost<usize>,Ghost(states):Ghost<Seq<Fleet>>,
        Ghost(events):Ghost<Seq<(Job,Action)>>,Ghost(cap):Ghost<nat>,
        Ghost(j):Ghost<Job>,Ghost(w):Ghost<nat>,Ghost(at):Ghost<int>)
        ->(out:(crate::live::Closing,bool,Option<usize>))
    requires states.len()==events.len()+1,consistent(states[0],cap),
        follows(states,events,cap),held_for_callback(states[0],j,w),
        forall|i:int|0<=i<events.len() ==> concurrent(j,events[i]),
        0<=at<states.len(),states[at].workers[w].closed,
        lane_represents(*old(dst),states[events.len() as int].workers[w],prior),pending.holds(prior),
    ensures out.0.holds(0),!out.0.armed(),out.1==pending.armed(),out.2==Some(final(dst).live),
        final(dst).closed,final(dst).live+prior+1==old(dst).live,final(dst).queue@==old(dst).queue@,({
        let end=states[events.len() as int];
        let next=evolve(end,j,Action::Release);
        &&& consistent(next,cap)
        &&& lane_represents(*final(dst),next.workers[w],0)
        &&& !allowed(next,cap,j,Action::Release)
        &&& forall|k:nat|k!=w && end.workers.contains_key(k) ==>
            #[trigger] next.workers[k]==end.workers[k]
    }),
{
    proof {
        let end=states[events.len() as int];
        callback_interval(states,events,cap,events.len(),j,w);
        assert(end.workers.contains_key(w));
        callback_excludes_fifo(states,events,cap,events.len(),j,w,w,*old(dst),prior);
        retire_after_callback(states,events,cap,j,w,at);
        assert(ties(end,w,j));
        assert(end.workers[w].closed);
        local_headroom(*old(dst),end,cap,j,w,prior);
        assert(end.workers[w].queued.remove(j) =~= end.workers[w].queued);
    }
    let (posted,asked)=pending.add(Ghost(prior));
    let (empty,reported)=read_outstanding(dst,posted,Ghost((prior+1) as usize));
    (empty,asked,reported)
}
}

// A competing submitter may already have refilled the victim when an
// abort races the transfer callback. The moved job is never polled and
// the victim's replacement remains untouched by the destination release.
verus! {
spec fn claimed_local(f:Fleet,j:Job)->Fleet {
    let a=evolve(f,j,Action::Local(Event::Wake,queue_ticket()));
    evolve(a,j,Action::Local(Event::Wake,take_ticket()))
}

#[verifier::spinoff_prover]
fn retire_requested<F,H,O>(dst:&mut Locked<F,H>,job:(bool,F,u64),observer:O,withdrawn:bool,
        pending:crate::live::Closing,Ghost(prior):Ghost<usize>,
        Ghost(states):Ghost<Seq<Fleet>>,Ghost(events):Ghost<Seq<(Job,Action)>>,
        Ghost(cap):Ghost<nat>,Ghost(j):Ghost<Job>,Ghost(w):Ghost<nat>,Ghost(at):Ghost<int>,
        Ghost(other):Ghost<Job>)
        ->(out:(F,u64,Option<O>,Option<O>,crate::live::Closing,bool,Option<usize>))
    requires states.len()==events.len()+1,consistent(states[0],cap),
        follows(states,events,cap),held_for_callback(states[0],j,w),
        forall|i:int|0<=i<events.len() ==> concurrent(j,events[i]),
        0<=at<events.len(),events[at]==(j,Action::Request),j==identity(j.home,job),
        j.home!=w,j!=other,states[events.len() as int].jobs.contains_key(other),
        states[events.len() as int].jobs[other].owner==j.home,
        lane_represents(*old(dst),states[events.len() as int].workers[w],prior),pending.holds(prior),
        !old(dst).closed,
    ensures out.4.holds(0),!out.4.armed(),out.5==pending.armed(),out.6==Some(final(dst).live),
        final(dst).live+prior+1==old(dst).live,final(dst).queue@==old(dst).queue@,
        out.0==job.1,out.1==j.serial,
        if withdrawn {out.2==Some(observer) && out.3.is_none()}
        else {out.2.is_none() && out.3==Some(observer)},({
            let end=states[events.len() as int];
            let claimed=claimed_local(end,j);
            let next=evolve(claimed,j,Action::Release);
            &&& consistent(next,cap)
            &&& lane_represents(*final(dst),next.workers[w],0)
            &&& next.workers[j.home]==end.workers[j.home] && next.jobs[other]==end.jobs[other]
            &&& next.jobs[j].released && !allowed(next,cap,j,Action::Release)
            &&& forall|u:Rights| #![trigger dispatch(take_ticket(),Event::Begin,u)]
                dispatch(take_ticket(),Event::Begin,u) ==>
                    !allowed(claimed,cap,j,Action::Local(Event::Begin,u))
        }),
{
    proof {
        let end=states[events.len() as int];
        callback_interval(states,events,cap,events.len(),j,w);
        assert(end.jobs[j].aborted);
        local_headroom(*old(dst),end,cap,j,w,prior);
        abort_held(end,cap,j,w);
        assert(end.workers.contains_key(j.home));
        assert(ties(end,w,j));
        assert(end.workers[w].queued.remove(j) =~= end.workers[w].queued);
    }
    let (body,serial,removed,signal,posted,asked)=crate::live::aborted(
        job,observer,withdrawn,pending,Ghost(prior));
    let (empty,reported)=read_outstanding(dst,posted,Ghost((prior+1) as usize));
    (body,serial,removed,signal,empty,asked,reported)
}
}

// No close or request won before the post-callback recheck. The
// first poll installs its concrete wake and consumes the claim.
verus! {
spec fn polling_right()->Rights {
    Rights{state:State::Running,polling:1,claimed:0,..take_ticket()}
}

spec fn began(f:Fleet,j:Job)->Fleet {
    evolve(claimed_local(f,j),j,Action::Local(Event::Begin,polling_right()))
}

#[verifier::spinoff_prover]
proof fn begin_granted(f:Fleet,cap:nat,j:Job,w:nat)
    requires consistent(f,cap),held_for_callback(f,j,w),!f.jobs[j].aborted,!f.workers[w].closed,
    ensures allowed(claimed_local(f,j),cap,j,Action::Local(Event::Begin,polling_right())),
        dispatch(take_ticket(),Event::Begin,polling_right()),
        consistent(began(f,j),cap),began(f,j).workers==f.workers,
        began(f,j).jobs[j].rights.polling==1,began(f,j).jobs[j].owner==w,
        began(f,j).jobs[j].local && !began(f,j).jobs[j].released,
        !allowed(began(f,j),cap,j,Action::Local(Event::Begin,polling_right())),
{
    let publish=Action::Local(Event::Wake,queue_ticket());
    let claim=Action::Local(Event::Wake,take_ticket());
    let a=evolve(f,j,publish);
    let b=claimed_local(f,j);
    assert(queue_or_join(fresh(),queue_ticket()));
    preserve(f,cap,j,publish);
    assert(queue_or_join(queue_ticket(),take_ticket()));
    preserve(a,cap,j,claim);
    assert(dispatch(take_ticket(),Event::Begin,polling_right()));
    preserve(b,cap,j,Action::Local(Event::Begin,polling_right()));
}

#[verifier::spinoff_prover]
fn begin_after_callback<H>(worker:&mut Option<Option<H>>,wake:H,
        Ghost(states):Ghost<Seq<Fleet>>,Ghost(events):Ghost<Seq<(Job,Action)>>,
        Ghost(cap):Ghost<nat>,Ghost(j):Ghost<Job>,Ghost(w):Ghost<nat>)
        ->(out:(bool,Option<H>))
    requires states.len()==events.len()+1,consistent(states[0],cap),
        follows(states,events,cap),held_for_callback(states[0],j,w),
        forall|i:int|0<=i<events.len() ==> concurrent(j,events[i]),
        !states[events.len() as int].workers[w].closed,
        !states[events.len() as int].jobs[j].aborted,*old(worker)==Some(None),
    ensures out==(true,None),*final(worker)==Some(Some(wake)),({
        let end=states[events.len() as int];
        &&& consistent(began(end,j),cap)
        &&& running_owner(began(end,j),j,w) && !began(end,j).jobs[j].aborted
        &&& began(end,j).jobs[j].rights.polling==1
        &&& began(end,j).workers==end.workers
        &&& forall|i:int|0<=i<events.len() ==> #[trigger] events[i]!=(j,Action::Request)
        &&& forall|i:int|0<=i<=events.len() ==> !(#[trigger] states[i]).workers[w].closed
    }),
{
    proof {
        callback_interval(states,events,cap,events.len(),j,w);
        begin_granted(states[events.len() as int],cap,j,w);
    }
    arm(worker,wake)
}
}

// A disarmed registration hands one concrete wake to the requester.
// Delivering it during a poll or after Pending ends at the same queued
// cancellation turn. The in-flight poll may not start another user poll.
verus! {
spec fn idle_right()->Rights {
    Rights{state:State::Idle,polling:0,..polling_right()}
}
spec fn notified_right()->Rights {
    Rights{state:State::Notified,..polling_right()}
}
spec fn pending_cut(f:Fleet,j:Job)->Fleet {
    evolve(f,j,Action::Local(Event::Pending,idle_right()))
}
spec fn request_cut(f:Fleet,j:Job,early:bool)->Fleet {
    evolve(if early {f} else {pending_cut(f,j)},j,Action::Request)
}
spec fn delivered(f:Fleet,j:Job,early:bool)->Fleet {
    let asked=request_cut(f,j,early);
    if early {
        let awake=evolve(asked,j,Action::Local(Event::Wake,notified_right()));
        evolve(awake,j,Action::Local(Event::Pending,fresh()))
    } else {
        evolve(asked,j,Action::Local(Event::Wake,fresh()))
    }
}

#[verifier::spinoff_prover]
proof fn pending_converges(f:Fleet,j:Job,w:nat,cap:nat,early:bool)
    requires consistent(f,cap),f.jobs.contains_key(j),!f.jobs[j].aborted,
        f.jobs[j].owner==w,f.jobs[j].local,!f.jobs[j].released,f.jobs[j].rights==polling_right(),
    ensures consistent(delivered(f,j,early),cap),held_for_callback(delivered(f,j,early),j,w),
        delivered(f,j,early).jobs[j].aborted,delivered(f,j,early).workers==f.workers,
        delivered(f,j,true)==delivered(f,j,false),
{
    let p=pending_cut(f,j);
    let a=evolve(f,j,Action::Request);
    let b=evolve(p,j,Action::Request);
    let n=evolve(a,j,Action::Local(Event::Wake,notified_right()));
    assert(dispatch(polling_right(),Event::Pending,idle_right()));
    preserve(f,cap,j,Action::Local(Event::Pending,idle_right()));
    preserve(f,cap,j,Action::Request);
    preserve(p,cap,j,Action::Request);
    assert(dispatch(polling_right(),Event::Wake,notified_right()));
    preserve(a,cap,j,Action::Local(Event::Wake,notified_right()));
    assert(dispatch(notified_right(),Event::Pending,fresh()));
    preserve(n,cap,j,Action::Local(Event::Pending,fresh()));
    assert(dispatch(idle_right(),Event::Wake,fresh()));
    preserve(b,cap,j,Action::Local(Event::Wake,fresh()));
    let early_done=delivered(f,j,true);
    let late_done=delivered(f,j,false);
    assert(early_done.jobs[j]==late_done.jobs[j]);
    assert(early_done.jobs =~= late_done.jobs);
}

#[verifier::spinoff_prover]
fn request_across_pending<H>(worker:&mut Option<Option<H>>,early:bool,
        Ghost(f):Ghost<Fleet>,Ghost(cap):Ghost<nat>,Ghost(j):Ghost<Job>,Ghost(w):Ghost<nat>)
        ->(out:Option<H>)
    requires consistent(f,cap),f.jobs.contains_key(j),!f.jobs[j].aborted,
        f.jobs[j].owner==w,f.jobs[j].local,!f.jobs[j].released,f.jobs[j].rights==polling_right(),
        old(worker).is_some(),old(worker).unwrap().is_some(),
    ensures out==old(worker).unwrap(),final(worker).is_none(),
        consistent(delivered(f,j,early),cap),held_for_callback(delivered(f,j,early),j,w),
        delivered(f,j,early).jobs[j].aborted,delivered(f,j,early).workers==f.workers,
        delivered(f,j,true)==delivered(f,j,false),
{
    let ghost before=if early {f} else {pending_cut(f,j)};
    proof {
        if !early {preserve(f,cap,j,Action::Local(Event::Pending,idle_right()));}
        pending_converges(f,j,w,cap,early);
    }
    let wake=abort(Ghost(before),Ghost(cap),Ghost(j),worker);
    let repeated=disarm(worker);
    assert(repeated.is_none());
    wake
}
}

// A request racing an already-running poll cannot take its result.
// The release linearizes before publication, the final ready return,
// owner cleanup and observation by the joiner.
verus! {
spec fn ready_right()->Rights {
    Rights{state:State::Terminal,polling:0,cleanup:1,..resolution(polling_right())}
}
spec fn cleared_right()->Rights {
    Rights{cleanup:0,destroyed:1,..ready_right()}
}
spec fn taken_right()->Rights {
    Rights{available:0,consumed:1,..cleared_right()}
}
spec fn running_owner(f:Fleet,j:Job,w:nat)->bool {
    &&& f.jobs.contains_key(j)
    &&& f.jobs[j].owner==w && f.jobs[j].local && !f.jobs[j].released
    &&& f.jobs[j].rights==polling_right()
}

spec fn published_result(f:Fleet,j:Job)->Fleet {
    let released=evolve(f,j,Action::Release);
    evolve(released,j,Action::Local(Event::Wake,resolution(polling_right())))
}

spec fn joined_result(f:Fleet,j:Job)->Fleet {
    let ready=evolve(published_result(f,j),j,Action::Local(Event::Ready,ready_right()));
    let cleared=evolve(ready,j,Action::Local(Event::Wake,cleared_right()));
    evolve(cleared,j,Action::Local(Event::Wake,taken_right()))
}

#[verifier::spinoff_prover]
proof fn release_to_result(f:Fleet,cap:nat,j:Job,w:nat)
    requires consistent(f,cap),running_owner(f,j,w),
    ensures consistent(published_result(f,j),cap),published_result(f,j).jobs[j].released,
        owes_result(evolve(f,j,Action::Release),j,w),
        published_result(f,j).jobs[j].rights==resolution(polling_right()),
        published_result(f,j).workers==f.workers.insert(w,remove(f.workers[w],j)),
        published_result(f,j).workers[w].live+1==f.workers[w].live,
{
    let released=evolve(f,j,Action::Release);
    assert(ties(f,w,j));
    super::release(f.workers[w],j,cap);
    preserve(f,cap,j,Action::Release);
    assert(queue_or_join(polling_right(),resolution(polling_right())));
    preserve(released,cap,j,Action::Local(Event::Wake,resolution(polling_right())));
}

#[verifier::spinoff_prover]
proof fn complete_running(f:Fleet,cap:nat,j:Job,w:nat)
    requires consistent(f,cap),running_owner(f,j,w),
    ensures ({
        let done=joined_result(f,j);
        &&& consistent(done,cap)
        &&& done.workers==f.workers.insert(w,remove(f.workers[w],j))
        &&& done.workers[w].live+1==f.workers[w].live
        &&& done.jobs[j].aborted==f.jobs[j].aborted
        &&& done.jobs[j].rights==taken_right() && done.jobs[j].released
        &&& !allowed(done,cap,j,Action::Release)
        &&& !allowed(done,cap,j,Action::Local(Event::Begin,polling_right()))
    }),
{
    release_to_result(f,cap,j,w);
    let p=published_result(f,j);
    let ready=evolve(p,j,Action::Local(Event::Ready,ready_right()));
    let cleared=evolve(ready,j,Action::Local(Event::Wake,cleared_right()));
    assert(dispatch(resolution(polling_right()),Event::Ready,ready_right()));
    preserve(p,cap,j,Action::Local(Event::Ready,ready_right()));
    assert(queue_or_join(ready_right(),cleared_right()));
    preserve(ready,cap,j,Action::Local(Event::Wake,cleared_right()));
    assert(queue_or_join(cleared_right(),taken_right()));
    preserve(cleared,cap,j,Action::Local(Event::Wake,taken_right()));
}
}

// An abort can extract the registered wake just before a successful
// poll returns. Either resolution or the requester receives that wake,
// while the joiner receives the value exactly once in both orders.
verus! {
#[verifier::spinoff_prover]
fn ready_with_abort<F,H,R,O,B>(dst:&mut Locked<F,H>,worker:&mut Option<Option<B>>,
        value:R,observer:O,requested:bool,
        pending:crate::live::Closing,Ghost(prior):Ghost<usize>,
        Ghost(f):Ghost<Fleet>,Ghost(cap):Ghost<nat>,Ghost(j):Ghost<Job>,Ghost(w):Ghost<nat>)
        ->(out:(Option<B>,Option<B>,Option<O>,Option<R>,crate::live::Closing,bool,Option<usize>))
    requires consistent(f,cap),running_owner(f,j,w),!f.jobs[j].aborted,
        old(worker).is_some(),old(worker).unwrap().is_some(),
        lane_represents(*old(dst),f.workers[w],prior),pending.holds(prior),
    ensures final(worker).is_none(),out.2==Some(observer),out.3==Some(value),
        if requested {out.0==old(worker).unwrap() && out.1.is_none()}
        else {out.0.is_none() && out.1==old(worker).unwrap()},
        out.4.holds(0),!out.4.armed(),out.5==pending.armed(),out.6==Some(final(dst).live),
        final(dst).live+prior+1==old(dst).live,final(dst).queue@==old(dst).queue@,({
            let before=if requested {evolve(f,j,Action::Request)} else {f};
            let done=joined_result(before,j);
            &&& consistent(done,cap)
            &&& lane_represents(*final(dst),done.workers[w],0)
            &&& done.jobs[j].rights==taken_right() && done.jobs[j].aborted==requested
            &&& !allowed(done,cap,j,Action::Release)
        }),
{
    let mut slot=Slot::<R,O>::Waiting(Some(observer));
    let early=if requested {abort(Ghost(f),Ghost(cap),Ghost(j),worker)} else {None};
    proof {
        let before=if requested {evolve(f,j,Action::Request)} else {f};
        local_headroom(*old(dst),f,cap,j,w,prior);
        complete_running(before,cap,j,w);
        assert(ties(f,w,j));
        assert(f.workers[w].queued.remove(j) =~= f.workers[w].queued);
    }
    let (posted,asked)=pending.add(Ghost(prior));
    let ghost waiting=slot;
    let (old_wake,signal)=resolve_pair(worker,&mut slot,value);
    proof {
        assert(represents(polling_right(),waiting));
        let granted=finish_refines_resolution(polling_right(),waiting,value,slot,signal);
        assert(granted==resolution(polling_right()));
        conservation(granted,ready_right(),Event::Ready);
        conservation(ready_right(),cleared_right(),Event::Wake);
        assert(represents(cleared_right(),slot));
    }
    let (empty,reported)=read_outstanding(dst,posted,Ghost((prior+1) as usize));
    let callback=match signal {
        Ok(w)=>w,
        Err(_)=>{assert(false); None}
    };
    let ghost completed=slot;
    let (taken,extra)=observe(&mut slot,None);
    proof {
        let consumed=observe_refines_consumption(cleared_right(),completed,None,slot,(taken,extra));
        assert(consumed==taken_right());
    }
    let ghost spent=slot;
    let (again,unused)=observe(&mut slot,None);
    proof {
        let repeated=observe_refines_consumption(taken_right(),spent,None,slot,(again,unused));
        assert(repeated==taken_right() && again==Slot::<R,O>::Taken);
    }
    let Slot::Finished(value)=taken else {assert(false);unreachable!()};
    (early,old_wake,callback,Some(value),empty,asked,reported)
}
}

// A delayed wake can arrive after the abort race resolved and the
// owner slot was reused by a different job. Track the old identity
// through all enabled interference, without pinning the other jobs.
verus! {
#[verifier::spinoff_prover]
proof fn settled_history(states:Seq<Fleet>,events:Seq<(Job,Action)>,n:nat,j:Job,cap:nat)
    requires states.len()==events.len()+1,n<=events.len(),consistent(states[0],cap),
        follows(states,events,cap),states[0].jobs.contains_key(j),
        states[0].jobs[j].released,states[0].jobs[j].rights==taken_right(),
    ensures ({
        let end=states[n as int];
        &&& consistent(end,cap) && end.jobs.contains_key(j)
        &&& end.jobs[j].released && end.jobs[j].rights==taken_right()
        &&& !allowed(end,cap,j,Action::Admit) && !allowed(end,cap,j,Action::Release)
        &&& forall|t:Rights| #[trigger] allowed(end,cap,j,Action::Local(Event::Wake,t))
            ==> t==taken_right()
        &&& forall|w:nat| #[trigger] end.workers.contains_key(w) ==>
            !end.workers[w].held.contains(j) && !end.workers[w].queued.contains(j)
    }),
    decreases n,
{
    if n>0 {
        settled_history(states,events,(n-1) as nat,j,cap);
        let i=n-1;
        let pre=states[i];
        let (k,a)=events[i];
        let end=states[i+1];
        assert(end==evolve(pre,k,a));
        preserve(pre,cap,k,a);
        no_reuse(pre,cap,k,a,j);
        assert(end.jobs[j].rights==taken_right()) by {
            if j==k {
                match a {
                    Action::Local(e,t)=> {
                        assert(!queue_or_join(taken_right(),t));
                        assert(dispatch(taken_right(),e,t));
                        match e {
                            Event::Wake=>{},Event::Begin=>{},Event::Pending=>{},
                            Event::Ready=>{},Event::Cancel=>{},
                        }
                    }
                    _=>{}
                }
            }
        }
    }
    let end=states[n as int];
    assert forall|w:nat| #[trigger] end.workers.contains_key(w) implies
        !end.workers[w].held.contains(j) && !end.workers[w].queued.contains(j) by {
        assert(ties(end,w,j));
    }
}
}

// Release runs capacity callbacks before resolving the old join. A
// reentrant submitter may consume the returned credit in this interval.
verus! {
spec fn released_local(f:Fleet,j:Job,w:nat)->bool {
    &&& f.jobs.contains_key(j)
    &&& f.jobs[j].owner==w && f.jobs[j].local && f.jobs[j].released
}

spec fn owes_result(f:Fleet,j:Job,w:nat)->bool {
    released_local(f,j,w) && f.jobs[j].rights==polling_right()
}

spec fn requested_during(events:Seq<(Job,Action)>,n:nat,j:Job)->bool
    decreases n,
{
    n>0 && (requested_during(events,(n-1) as nat,j) || events[n-1]==(j,Action::Request))
}

// A stale local wake in the gap after release can mark the running
// poll as notified. It cannot publish another queue item for this job.
spec fn release_action(s:Fleet,j:Job,edit:(Job,Action))->bool {
    concurrent(j,edit) || (edit.0==j && match edit.1 {
        Action::Local(Event::Wake,t)=>dispatch(s.jobs[j].rights,Event::Wake,t),
        _=>false,
    })
}

#[verifier::spinoff_prover]
proof fn wake_interval(states:Seq<Fleet>,events:Seq<(Job,Action)>,n:nat,j:Job,w:nat,cap:nat)
    requires states.len()==events.len()+1,n<=events.len(),consistent(states[0],cap),
        follows(states,events,cap),released_local(states[0],j,w),
        states[0].jobs[j].rights==polling_right() || states[0].jobs[j].rights==owner_retire(take_ticket()),
        forall|i:int|0<=i<n ==> #[trigger] release_action(states[i],j,events[i]),
    ensures consistent(states[n as int],cap),released_local(states[n as int],j,w),
        states[n as int].jobs[j].rights==states[0].jobs[j].rights ||
            (states[0].jobs[j].rights==polling_right() && states[n as int].jobs[j].rights==notified_right()),
        states[n as int].jobs[j].aborted==(states[0].jobs[j].aborted || requested_during(events,n,j)),
        !allowed(states[n as int],cap,j,Action::Release),
        !states[n as int].workers[w].held.contains(j),
    decreases n,
{
    if n>0 {
        wake_interval(states,events,(n-1) as nat,j,w,cap);
        let i=n-1;
        let (k,a)=events[i];
        let pre=states[i];
        assert(states[i+1]==evolve(pre,k,a));
        preserve(pre,cap,k,a);
        no_reuse(pre,cap,k,a,j);
        assert(release_action(pre,j,events[i]));
        assert(requested_during(events,n,j)==(requested_during(events,(n-1) as nat,j)
            || events[i]==(j,Action::Request)));
        match a {
            Action::Stop(_)=>{},
            Action::Request=>{},
            Action::Local(e,t)=>{
                if k==j {
                    assert(e==Event::Wake && dispatch(pre.jobs[j].rights,e,t));
                    if pre.jobs[j].rights==owner_retire(take_ticket()) {
                        assert(t==pre.jobs[j].rights);
                    } else {assert(t==notified_right());}
                }
            },
            _=>{assert(j!=k);}
        }
        assert(states[i+1].jobs[j].aborted==(pre.jobs[j].aborted || events[i]==(j,Action::Request)));
    }
    assert(ties(states[n as int],w,j));
}

#[verifier::spinoff_prover]
fn resolve_after_refill<R,O,B>(worker:&mut Option<Option<B>>,value:R,observer:O,
        Ghost(states):Ghost<Seq<Fleet>>,Ghost(events):Ghost<Seq<(Job,Action)>>,
        Ghost(cap):Ghost<nat>,Ghost(j):Ghost<Job>,Ghost(w):Ghost<nat>,Ghost(other):Ghost<Job>)
        ->(out:(Option<B>,Option<O>,Slot<R,O>))
    requires states.len()==events.len()+1,consistent(states[0],cap),
        follows(states,events,cap),owes_result(states[0],j,w),
        forall|i:int|0<=i<events.len() ==> #[trigger] release_action(states[i],j,events[i]),
        states[events.len() as int].workers[w].held.contains(other),
    ensures final(worker).is_none(),out.0==match *old(worker) {Some(prior)=>prior,None=>None},
        out.1==Some(observer),out.2==Slot::Finished(value),({
            let end=states[events.len() as int];
            let published=evolve(end,j,Action::Local(Event::Wake,resolution(end.jobs[j].rights)));
            &&& consistent(published,cap) && published.workers==end.workers
            &&& published.jobs.contains_key(j) && published.jobs[j].released && j!=other
            &&& (published.jobs[j].rights==resolution(polling_right())
                 || published.jobs[j].rights==resolution(notified_right()))
            &&& published.jobs[other]==end.jobs[other] && published.workers[w].held.contains(other)
            &&& !allowed(published,cap,j,Action::Release)
            &&& represents(published.jobs[j].rights,out.2)
        }),
{
    proof {
        wake_interval(states,events,events.len(),j,w,cap);
        let end=states[events.len() as int];
        assert(j!=other);
        assert(queue_or_join(end.jobs[j].rights,resolution(end.jobs[j].rights)));
        preserve(end,cap,j,Action::Local(Event::Wake,resolution(end.jobs[j].rights)));
    }
    let mut slot=Slot::<R,O>::Waiting(Some(observer));
    let ghost pre=slot;
    let (wake,result)=resolve_pair(worker,&mut slot,value);
    proof {
        let end=states[events.len() as int];
        assert(represents(end.jobs[j].rights,pre));
        let right=finish_refines_resolution(end.jobs[j].rights,pre,value,slot,result);
        assert(right==resolution(end.jobs[j].rights));
    }
    let signal=match result {Ok(w)=>w,Err(_)=>{assert(false);None}};
    (wake,signal,slot)
}
}

// Complete the original job after its callback has already reused a seat.
// These three local actions cannot change the replacement's admission.
verus! {
spec fn joined_after_refill(p:Fleet,j:Job)->Fleet {
    let ready=evolve(p,j,Action::Local(Event::Ready,ready_right()));
    let cleared=evolve(ready,j,Action::Local(Event::Wake,cleared_right()));
    evolve(cleared,j,Action::Local(Event::Wake,taken_right()))
}

#[verifier::spinoff_prover]
proof fn complete_after_refill(p:Fleet,j:Job,other:Job,cap:nat)
    requires consistent(p,cap),p.jobs.contains_key(j),p.jobs[j].released,j!=other,
        p.jobs[j].rights==resolution(polling_right()) || p.jobs[j].rights==resolution(notified_right()),
    ensures valid(cleared_right()),({
        let done=joined_after_refill(p,j);
        &&& consistent(done,cap) && done.workers==p.workers && done.jobs[other]==p.jobs[other]
        &&& done.jobs.contains_key(j) && done.jobs[j].released && done.jobs[j].rights==taken_right()
        &&& !allowed(done,cap,j,Action::Release)
        &&& !allowed(done,cap,j,Action::Local(Event::Begin,polling_right()))
    }),
{
    let ready=evolve(p,j,Action::Local(Event::Ready,ready_right()));
    let cleared=evolve(ready,j,Action::Local(Event::Wake,cleared_right()));
    assert(dispatch(p.jobs[j].rights,Event::Ready,ready_right()));
    preserve(p,cap,j,Action::Local(Event::Ready,ready_right()));
    assert(queue_or_join(ready_right(),cleared_right()));
    preserve(ready,cap,j,Action::Local(Event::Wake,cleared_right()));
    assert(queue_or_join(cleared_right(),taken_right()));
    preserve(cleared,cap,j,Action::Local(Event::Wake,taken_right()));
    assert(cleared.jobs.contains_key(j));
    assert(valid(cleared.jobs[j].rights));
}
}

// A synchronous receipt observer can consume while Submitted::poll is
// still on the stack. Check the same terminal state in that order.
verus! {
spec fn early_consumption(r:Rights)->Rights {
    Rights{available:0,consumed:1,..r}
}

#[verifier::spinoff_prover]
proof fn early_join(p:Fleet,j:Job,cap:nat,read:Rights)
    requires consistent(p,cap),p.jobs.contains_key(j),p.jobs[j].released,
        p.jobs[j].rights==resolution(polling_right()) || p.jobs[j].rights==resolution(notified_right()),
        read==early_consumption(p.jobs[j].rights),
    ensures ({
        let observed=evolve(p,j,Action::Local(Event::Wake,read));
        let resume=Action::Local(Event::Ready,early_consumption(ready_right()));
        let ready=evolve(observed,j,resume);
        let clear=Action::Local(Event::Wake,taken_right());
        &&& allowed(p,cap,j,Action::Local(Event::Wake,read))
        &&& allowed(observed,cap,j,resume)
        &&& allowed(ready,cap,j,clear)
        &&& evolve(ready,j,clear)==joined_after_refill(p,j)
        &&& consistent(joined_after_refill(p,j),cap)
    }),
{
    let r=p.jobs[j].rights;
    let observed=evolve(p,j,Action::Local(Event::Wake,read));
    let resume=Action::Local(Event::Ready,early_consumption(ready_right()));
    let ready=evolve(observed,j,resume);
    let clear=Action::Local(Event::Wake,taken_right());
    assert(queue_or_join(r,read));
    preserve(p,cap,j,Action::Local(Event::Wake,read));
    assert(dispatch(read,Event::Ready,early_consumption(ready_right())));
    preserve(observed,cap,j,resume);
    assert(queue_or_join(early_consumption(ready_right()),taken_right()));
    preserve(ready,cap,j,clear);
    assert(evolve(ready,j,clear).jobs =~= joined_after_refill(p,j).jobs);
}
}

// Rank on the physical FIFO. A head claim may be made by the owner
// or an eligible thief. Interior steals cannot increase the rank.
verus! {
enum LaneEdit { Keep,Offer(Job),Take(int) }

spec fn changed(q:Seq<Job>,t:Seq<Job>,edit:LaneEdit)->bool {
    match edit {
        LaneEdit::Keep=>t==q,
        LaneEdit::Offer(j)=>!q.contains(j) && t==q.push(j),
        LaneEdit::Take(i)=>0<=i<q.len() && t==q.remove(i),
    }
}

spec fn grants(q:Seq<Job>,edit:LaneEdit,j:Job)->bool {
    match edit {
        LaneEdit::Take(i)=>0<=i<q.len() && q[i]==j,
        _=>false,
    }
}

spec fn head_cost(edit:LaneEdit)->nat {
    if edit==LaneEdit::Take(0) {1} else {0}
}

proof fn rank_step(q:Seq<Job>,t:Seq<Job>,edit:LaneEdit,j:Job,i:int)
    requires changed(q,t,edit),0<=i<q.len(),q[i]==j,!grants(q,edit,j),
    ensures exists|k:int|0<=k<t.len() && #[trigger] t[k]==j && k+head_cost(edit)<=i,
{
    match edit {
        LaneEdit::Take(at)=>{
            assert(i!=at);
            let k=if i<at {i} else {i-1};
            assert(t[k]==j && k+head_cost(edit)<=i);
        },
        _=>{assert(t[i]==j && i+head_cost(edit)<=i);}
    }
}
}

// Charge only successful head removals, never a scan that found no
// worker capacity. No bound on the number of intervening edits is used.
verus! {
spec fn head_claims(edits:Seq<LaneEdit>,n:nat)->nat
    recommends n<=edits.len(),
    decreases n,
{
    if n==0 {0} else {
        head_claims(edits,(n-1) as nat)+head_cost(edits[n-1])
    }
}

spec fn lane_history(cuts:Seq<Seq<Job>>,edits:Seq<LaneEdit>)->bool {
    &&& cuts.len()==edits.len()+1
    &&& forall|i:int|0<=i<edits.len() ==> changed(cuts[i],#[trigger] cuts[i+1],edits[i])
}

#[verifier::spinoff_prover]
proof fn surviving_rank(cuts:Seq<Seq<Job>>,edits:Seq<LaneEdit>,n:nat,j:Job,initial:int)
    requires lane_history(cuts,edits),n<=edits.len(),
        0<=initial<cuts[0].len(),cuts[0][initial]==j,
        forall|i:int|0<=i<n ==> !(#[trigger] grants(cuts[i],edits[i],j)),
    ensures exists|k:int|0<=k<cuts[n as int].len() && #[trigger] cuts[n as int][k]==j &&
        k+head_claims(edits,n)<=initial,
    decreases n,
{
    if n==0 {
        assert(cuts[n as int][initial]==j);
    } else {
        let m=(n-1) as nat;
        let i=n-1;
        surviving_rank(cuts,edits,m,j,initial);
        let pos=choose|k:int|0<=k<cuts[i].len() && #[trigger] cuts[i][k]==j && k+head_claims(edits,m)<=initial;
        assert(changed(cuts[i],cuts[i+1],edits[i]));
        rank_step(cuts[i],cuts[i+1],edits[i],j,pos);
        let next=choose|k:int|0<=k<cuts[i+1].len() && #[trigger] cuts[i+1][k]==j && k+head_cost(edits[i])<=pos;
        assert(cuts[n as int][next]==j && next+head_claims(edits,n)<=initial);
    }
}

proof fn fifo_service(cuts:Seq<Seq<Job>>,edits:Seq<LaneEdit>,j:Job,initial:int)
    requires lane_history(cuts,edits),0<=initial<cuts[0].len(),cuts[0][initial]==j,
        head_claims(edits,edits.len())>initial,
    ensures exists|i:int|0<=i<edits.len() && #[trigger] grants(cuts[i],edits[i],j),
{
    if !(exists|i:int|0<=i<edits.len() && #[trigger] grants(cuts[i],edits[i],j)) {
        surviving_rank(cuts,edits,edits.len(),j,initial);
        assert(false);
    }
}
}

// At admission the number of earlier tasks is strictly below capacity.
// Feed the returned serial straight into the history result. The later
// lane edits are universally quantified, including arbitrary appends.
verus! {
#[verifier::spinoff_prover]
fn admitted_service<F,H>(inbox:&mut Locked<F,H>,cap:usize,returned:usize,
        movable:bool,directory:bool,future:F,serial:u64,Ghost(f):Ghost<Fleet>,Ghost(w):Ghost<nat>,
        Ghost(cuts):Ghost<Seq<Seq<Job>>>,Ghost(edits):Ghost<Seq<LaneEdit>>)
        ->(out:(u64,Option<H>))
    requires consistent(f,cap as nat),f.workers.contains_key(w),
        lane_represents(*old(inbox),f.workers[w],returned),old(inbox).live<=cap,
        !old(inbox).closed,!old(inbox).refusing,f.workers[w].live<cap,movable ==> directory,
        !f.jobs.contains_key(identity(w,(movable,future,serial))),
        lane_history(cuts,edits),head_claims(edits,edits.len())>=cap,
        cuts[0]==queue_ids(w,old(inbox).queue@).push(identity(w,(movable,future,serial))),
    ensures out==(serial,old(inbox).waiter),final(inbox).live+returned==old(inbox).live+1,
        cuts[0]==queue_ids(w,final(inbox).queue@),({
        let j=identity(w,(movable,future,out.0));
        let after=evolve(f,j,Action::Admit);
        &&& consistent(after,cap as nat)
        &&& lane_represents(*final(inbox),after.workers[w],0)
        &&& exists|i:int|0<=i<edits.len() && #[trigger] grants(cuts[i],edits[i],j)
    }),
{
    let ghost j=identity(w,(movable,future,serial));
    let ghost prior=queue_ids(w,old(inbox).queue@);
    let out=checked_admit(inbox,cap,returned,movable,directory,future,serial,Ghost(f),Ghost(w));
    proof {
        assert(cuts[0][prior.len() as int]==j);
        assert(prior.len()<cap);
        fifo_service(cuts,edits,j,prior.len() as int);
    }
    out
}
}

// Closing consumes the parked owner wake but preserves all payloads.
// Owner::drop later detaches an entire queue under the same lock.
verus! {
fn stop_entry<F,H>(inbox:&mut Locked<F,H>)->(out:Option<H>)
    ensures out==old(inbox).waiter,final(inbox).waiter.is_none(),final(inbox).closed,
        final(inbox).queue@==old(inbox).queue@,final(inbox).live==old(inbox).live,
        final(inbox).movable==old(inbox).movable,
{
    // STOP_ENTRY
}

#[verifier::spinoff_prover]
fn checked_stop<F,H>(inbox:&mut Locked<F,H>,Ghost(f):Ghost<Fleet>,Ghost(w):Ghost<nat>,
        Ghost(cap):Ghost<nat>,Ghost(prior_count):Ghost<usize>,Ghost(label):Ghost<Job>)
        ->(out:Option<H>)
    requires consistent(f,cap),f.workers.contains_key(w),
        lane_represents(*old(inbox),f.workers[w],prior_count),
    ensures out==old(inbox).waiter,final(inbox).waiter.is_none(),final(inbox).closed,
        final(inbox).queue@==old(inbox).queue@,final(inbox).live==old(inbox).live,({
        let after=evolve(f,label,Action::Stop(w));
        &&& consistent(after,cap) && after.jobs==f.jobs
        &&& lane_represents(*final(inbox),after.workers[w],prior_count)
        &&& forall|j:Job|j.home==w ==> !(#[trigger] allowed(after,cap,j,Action::Admit))
    }),
{
    proof {preserve(f,cap,label,Action::Stop(w));}
    stop_entry(inbox)
}

// The closed inbox still owns the physical credit count. The local
// detached batch now represents the logical queued identities.
spec fn retiring<F,H>(lane:Locked<F,H>,batch:Seq<(bool,F,u64)>,s:Inbox,returned:usize)->bool {
    let ids=queue_ids(s.worker,batch);
    &&& lane.closed && s.closed && lane.queue.len()==0
    &&& lane.live==s.live+returned && batch.len()<=s.live
    &&& ids.no_duplicates() && ids.to_set()==s.queued
}

fn detach_closed<F,H>(inbox:&mut Locked<F,H>,Ghost(f):Ghost<Fleet>,Ghost(w):Ghost<nat>,
        Ghost(cap):Ghost<nat>,Ghost(prior_count):Ghost<usize>)
        ->(out:Vec<(bool,F,u64)>)
    requires consistent(f,cap),f.workers.contains_key(w),old(inbox).closed,
        lane_represents(*old(inbox),f.workers[w],prior_count),
    ensures out@==old(inbox).queue@,final(inbox).live==old(inbox).live,
        retiring(*final(inbox),out@,f.workers[w],prior_count),
{
    // DETACH_ENTRY
    discarded
}
}

// Unknown destruction order. Select one exact queued identity and
// return the payload-retirement token to the external destructor.
verus! {
#[verifier::spinoff_prover]
fn discard_closed<F,H>(lane:&Locked<F,H>,batch:&mut Vec<(bool,F,u64)>,at:usize,
        pending:crate::live::Closing,Ghost(f):Ghost<Fleet>,Ghost(w):Ghost<nat>,
        Ghost(cap):Ghost<nat>,Ghost(prior_count):Ghost<usize>)
        ->(out:((bool,F,u64),crate::live::Closing,bool))
    requires consistent(f,cap),f.workers.contains_key(w),
        retiring(*lane,old(batch)@,f.workers[w],prior_count),pending.holds(prior_count),
        at<old(batch).len(),
    ensures out.0==old(batch)@[at as int],final(batch)@==old(batch)@.remove(at as int),
        prior_count < usize::MAX,out.1.holds((prior_count+1) as usize),!out.1.armed(),out.2==pending.armed(),({
            let j=identity(w,out.0);
            let next=evolve(f,j,Action::Release);
            &&& allowed(f,cap,j,Action::Release) && consistent(next,cap)
            &&& next.workers.contains_key(w)
            &&& retiring(*lane,final(batch)@,next.workers[w],(prior_count+1) as usize)
            &&& next.jobs[j].owner==w && next.jobs[j].released
            &&& !allowed(next,cap,j,Action::Release)
            &&& next.jobs[j].rights==owner_retire(fresh())
        }),
{
    proof {
        let q=old(batch)@;
        let j=identity(w,q[at as int]);
        assert(queue_ids(w,q)[at as int]==j);
        assert(f.workers[w].queued.contains(j));
        assert(ties(f,w,j));
        assert(sound(f.jobs[j]));
        super::release(f.workers[w],j,cap);
        preserve(f,cap,j,Action::Release);
        remove_ids(w,q,at as int);
    }
    let token=batch.remove(at);
    let (next,asked)=pending.add(Ghost(prior_count));
    (token,next,asked)
}
}

// A permutation is encoded by the index in the shrinking batch at each
// step. This client retains the tokens instead of executing arbitrary
// user destructors. The final serial drain can leave owner-local jobs.
verus! {
// A concurrent count query on a valid worker reaches this cut under
// the inbox mutex. It must report the post-drain live count.
fn read_outstanding<F,H>(inbox:&mut Locked<F,H>,pending:crate::live::Closing,Ghost(n):Ghost<usize>)
        ->(out:(crate::live::Closing,Option<usize>))
    requires pending.holds(n),n<=old(inbox).live,
    ensures out.0.holds(0),out.0.armed()==pending.armed(),
        final(inbox).live+n==old(inbox).live,out.1==Some(final(inbox).live),
        final(inbox).queue@==old(inbox).queue@,final(inbox).closed==old(inbox).closed,
        final(inbox).waiter==old(inbox).waiter,final(inbox).movable==old(inbox).movable,
        final(inbox).refusing==old(inbox).refusing,final(inbox).idle==old(inbox).idle,
        final(inbox).work==old(inbox).work,
{
    // READ_ENTRY
}

// Recover the exact typed packet at each destructor cut, even when
// the caller's destruction order differs from the FIFO traversal.
spec fn pending_batch<T>(source:Seq<T>,order:Seq<usize>,n:nat)->Seq<T>
    decreases n,
{
    if n==0 || n>order.len() {source}
    else {
        let prior=pending_batch(source,order,(n-1) as nat);
        let at=order[n-1] as int;
        if at<prior.len() {prior.remove(at)} else {prior}
    }
}

spec fn retirement_entry<T>(source:Seq<T>,order:Seq<usize>,log:Seq<T>,i:int)->bool {
    let before=pending_batch(source,order,i as nat);
    &&& order[i]<before.len()
    &&& log[i]==before[order[i] as int]
}

spec fn retirement_log<T>(source:Seq<T>,order:Seq<usize>,log:Seq<T>)->bool {
    &&& log.len()<=order.len()
    &&& forall|i:int| 0<=i<log.len() ==> #[trigger] retirement_entry(source,order,log,i)
}

proof fn log_step<T>(source:Seq<T>,order:Seq<usize>,log:Seq<T>,rest:Seq<T>,at:usize)
    requires retirement_log(source,order,log),log.len()<order.len(),
        rest==pending_batch(source,order,log.len()),at==order[log.len() as int],at<rest.len(),
    ensures retirement_log(source,order,log.push(rest[at as int])),
        pending_batch(source,order,log.len()+1)==rest.remove(at as int),
{
    let out=log.push(rest[at as int]);
    assert(out.len()<=order.len());
    assert forall|i:int| 0<=i<out.len() implies #[trigger] retirement_entry(source,order,out,i) by {
        if i<log.len() {
            assert(retirement_entry(source,order,log,i));
            assert(out[i]==log[i]);
        } else {
            assert(i==log.len());
            assert(out[i]==rest[at as int]);
        }
    }
    assert(retirement_log(source,order,out));
}

#[verifier::spinoff_prover]
fn finish_closed<F,H>(lane:&mut Locked<F,H>,batch:&mut Vec<(bool,F,u64)>,
        order:&Vec<usize>,drains:&Vec<bool>,prior_count:usize,armed:bool,Ghost(f):Ghost<Fleet>,Ghost(w):Ghost<nat>,
        Ghost(cap):Ghost<nat>)->(out:(Vec<(bool,F,u64)>,bool,Ghost<Fleet>))
    requires consistent(f,cap),f.workers.contains_key(w),
        retiring(*old(lane),old(batch)@,f.workers[w],prior_count),
        order.len()==old(batch).len(),
        forall|i:int|0<=i<order.len() ==> #[trigger] order@[i]<order.len()-i,
    ensures final(batch).len()==0,out.0.len()==old(batch).len(),
        retirement_log(old(batch)@,order@,out.0@),
        out.1==(armed && old(batch).len()>0),
        final(lane).live+prior_count+old(batch).len()==old(lane).live,
        consistent(out.2@,cap),out.2@.workers.contains_key(w),
        retiring(*final(lane),final(batch)@,out.2@.workers[w],0),
        out.2@.workers[w].queued.is_empty(),
{
    let mut pending=crate::live::Closing::window(prior_count,armed);
    let mut tokens=Vec::new();
    let mut asked=false;
    let ghost mut due=prior_count;
    let ghost mut current=f;
    while batch.len()>0
        invariant
            consistent(current,cap),current.workers.contains_key(w),
            retiring(*lane,batch@,current.workers[w],due),pending.holds(due),
            lane.live+prior_count+tokens.len()==old(lane).live+due,
            tokens.len()+batch.len()==old(batch).len(),order.len()==old(batch).len(),
            retirement_log(old(batch)@,order@,tokens@),
            batch@==pending_batch(old(batch)@,order@,tokens.len() as nat),
            asked==(armed && tokens.len()>0),
            pending.armed()==(armed && tokens.len()==0),
            forall|i:int|0<=i<order.len() ==> #[trigger] order@[i]<order.len()-i,
        decreases batch.len(),
    {
        let index=tokens.len();
        // A live-count reader can drain earlier publications between
        // callbacks. The same pending and scan permissions stay live.
        if index<drains.len() && drains[index] {
            let (drained,count)=read_outstanding(lane,pending,Ghost(due));
            assert(count==Some(lane.live));
            pending=drained;
            proof {due=0usize;}
            assert(pending.holds(due));
            assert(retiring(*lane,batch@,current.workers[w],due));
        }
        assert(order@[index as int]<order.len()-index);
        let at=order[index];
        proof {log_step(old(batch)@,order@,tokens@,batch@,at);}
        let (token,next,wake)=discard_closed(lane,batch,at,pending,
            Ghost(current),Ghost(w),Ghost(cap),Ghost(due));
        proof {
            current=evolve(current,identity(w,token),Action::Release);
            due=(due+1) as usize;
        }
        assert(!(asked && wake));
        asked=asked || wake;
        pending=next;
        tokens.push(token);
    }
    let (drained,count)=read_outstanding(lane,pending,Ghost(due));
    assert(count==Some(lane.live));
    assert(drained.holds(0));
    assert(current.workers[w].worker==w);
    assert(queue_ids(w,batch@).len()==0);
    assert(queue_ids(w,batch@).to_set() =~= Set::<Job>::empty());
    (tokens,asked,Ghost(current))
}
}

// One armed worker poll up to, but excluding, its next queue publication.
// Other tasks may take arbitrary valid fleet steps. Wake delivery and
// request are separate actions, including multiple stale wakes.
verus! {
struct PollMarks {
    requested:bool,
    woken:bool,
    suspended:bool,
}

spec fn marks_rights(m:PollMarks)->Rights {
    if m.suspended {
        if m.woken {fresh()} else {idle_right()}
    } else if m.woken {notified_right()} else {polling_right()}
}

spec fn marks_after(m:PollMarks,j:Job,k:Job,a:Action)->PollMarks {
    if j!=k {m} else {
        match a {
            Action::Request=>PollMarks{requested:true,..m},
            Action::Local(Event::Wake,_)=>PollMarks{woken:true,..m},
            Action::Local(Event::Pending,_)=>PollMarks{suspended:true,..m},
            _=>m,
        }
    }
}

spec fn poll_marks(events:Seq<(Job,Action)>,j:Job,n:nat)->PollMarks
    decreases n,
{
    if n==0 {PollMarks{requested:false,woken:false,suspended:false}}
    else {
        let (k,a)=events[n-1];
        marks_after(poll_marks(events,j,(n-1) as nat),j,k,a)
    }
}

spec fn poll_action(s:Fleet,j:Job,k:Job,a:Action)->bool {
    j!=k || match a {
        Action::Stop(_)=>true,
        Action::Request=>true,
        Action::Local(e,t)=>(e==Event::Wake || e==Event::Pending) && dispatch(s.jobs[j].rights,e,t),
        _=>false,
    }
}

spec fn at_poll(s:Fleet,j:Job,w:nat,m:PollMarks)->bool {
    &&& s.jobs.contains_key(j) && s.jobs[j].owner==w
    &&& s.jobs[j].local && !s.jobs[j].released
    &&& s.jobs[j].aborted==m.requested
    &&& s.jobs[j].rights==marks_rights(m)
}

#[verifier::spinoff_prover]
proof fn advance_poll(s:Fleet,cap:nat,j:Job,w:nat,m:PollMarks,k:Job,a:Action)
    requires consistent(s,cap),at_poll(s,j,w,m),allowed(s,cap,k,a),poll_action(s,j,k,a),
    ensures at_poll(evolve(s,k,a),j,w,marks_after(m,j,k,a)),
{
    if k==j {
        match a {
            Action::Local(e,t)=>{
                assert(dispatch(marks_rights(m),e,t));
                if e==Event::Pending {assert(!m.suspended);}
            },
            _=>{},
        }
    }
}

#[verifier::spinoff_prover]
proof fn poll_prefix(states:Seq<Fleet>,events:Seq<(Job,Action)>,cap:nat,j:Job,w:nat,n:nat)
    requires states.len()==events.len()+1,n<=events.len(),consistent(states[0],cap),
        follows(states,events,cap),at_poll(states[0],j,w,poll_marks(events,j,0)),
        forall|i:int|0<=i<n ==> #[trigger] poll_action(states[i],j,events[i].0,events[i].1),
    ensures consistent(states[n as int],cap),
        at_poll(states[n as int],j,w,poll_marks(events,j,n)),
    decreases n,
{
    if n>0 {
        let i=n-1;
        let (k,a)=events[i];
        poll_prefix(states,events,cap,j,w,i as nat);
        assert(states[i+1]==evolve(states[i],k,a));
        assert(poll_action(states[i],j,k,a));
        advance_poll(states[i],cap,j,w,poll_marks(events,j,i as nat),k,a);
        preserve(states[i],cap,k,a);
    }
}

proof fn after_request(events:Seq<(Job,Action)>,j:Job,request_index:nat,n:nat)
    requires request_index < n <= events.len(),events[request_index as int]==(j,Action::Request),
    ensures poll_marks(events,j,n).requested,
    decreases n,
{
    if request_index+1 < n {after_request(events,j,request_index,(n-1) as nat);}
    let (k,a)=events[n-1];
    if request_index+1==n {assert(k==j && a==Action::Request);}
    else {
        match a {
            Action::Local(e,_)=>{match e {Event::Wake=>{},Event::Pending=>{},_=>{}}},
            _=>{},
        }
    }
}

// The supplied index selects an actual lock acquisition that disarms the
// worker. Other requests may follow. The first one takes the only wake.
#[verifier::spinoff_prover]
fn interrupted_poll<H>(worker:&mut Option<Option<H>>,
        Ghost(states):Ghost<Seq<Fleet>>,Ghost(events):Ghost<Seq<(Job,Action)>>,
        Ghost(cap):Ghost<nat>,Ghost(j):Ghost<Job>,Ghost(w):Ghost<nat>,Ghost(request_index):Ghost<nat>)
        ->(wake:Option<H>)
    requires states.len()==events.len()+1,request_index < events.len(),consistent(states[0],cap),
        follows(states,events,cap),at_poll(states[0],j,w,poll_marks(events,j,0)),
        forall|i:int|0<=i<events.len() ==> #[trigger] poll_action(states[i],j,events[i].0,events[i].1),
        events[request_index as int]==(j,Action::Request),!poll_marks(events,j,request_index).requested,
        old(worker).is_some(),old(worker).unwrap().is_some(),
        poll_marks(events,j,events.len()).woken,poll_marks(events,j,events.len()).suspended,
    ensures wake==old(worker).unwrap(),final(worker).is_none(),
        consistent(states[events.len() as int],cap),
        held_for_callback(states[events.len() as int],j,w),
        states[events.len() as int].jobs[j].aborted,
{
    proof {
        poll_prefix(states,events,cap,j,w,request_index);
        poll_prefix(states,events,cap,j,w,events.len());
        assert(allowed(states[request_index as int],cap,j,Action::Request));
        assert(states[(request_index+1) as int]==evolve(states[request_index as int],j,Action::Request));
        after_request(events,j,request_index,events.len());
    }
    abort(Ghost(states[request_index as int]),Ghost(cap),Ghost(j),worker)
}
}

// The cancellation ticket must be claimed without another user Begin,
// even if this is the only job in a one-worker runtime.
verus! {
// Closing the owner lets it invalidate the unissued local ticket directly.
// This reaches the same accounting state as issuing and claiming it.
spec fn cancellation_release(f:Fleet,j:Job)->Fleet {
    evolve(claimed_local(f,j),j,Action::Release)
}
spec fn settled_cancel(f:Fleet,j:Job,withdrawn:bool)->Fleet {
    let released=cancellation_release(f,j);
    let resolved=evolve(released,j,Action::Local(Event::Wake,cleared_right()));
    if withdrawn {evolve(resolved,j,Action::Local(Event::Wake,taken_right()))} else {resolved}
}

#[verifier::spinoff_prover]
proof fn cancellation_receipt(f:Fleet,j:Job,w:nat,cap:nat,withdrawn:bool)
    requires consistent(f,cap),held_for_callback(f,j,w),f.jobs[j].aborted,
    ensures ({
        let released=cancellation_release(f,j);
        let done=settled_cancel(f,j,withdrawn);
        let rights=done.jobs[j].rights;
        &&& f.workers[w].closed ==> allowed(f,cap,j,Action::Release)
            && released==evolve(f,j,Action::Release)
        &&& consistent(done,cap) && done.workers==released.workers
        &&& done.jobs[j].released && !allowed(done,cap,j,Action::Release)
        &&& rights==if withdrawn {taken_right()} else {cleared_right()}
        &&& rights.destroyed==1 && rights.written==1 && tickets(rights)==0
        &&& rights.consumed==if withdrawn {1nat}else{0nat}
        &&& rights.available==if withdrawn {0nat}else{1nat}
    }),
{
    abort_held(f,cap,j,w);
    let released=cancellation_release(f,j);
    let direct=evolve(f,j,Action::Release);
    if f.workers[w].closed {
        assert(owner_retire(take_ticket())==owner_retire(fresh()));
        assert(released.workers==direct.workers);
        assert(released.jobs =~= direct.jobs);
    }
    let resolve=Action::Local(Event::Wake,cleared_right());
    let resolved=evolve(released,j,resolve);
    assert(queue_or_join(owner_retire(take_ticket()),cleared_right()));
    preserve(released,cap,j,resolve);
    if withdrawn {
        assert(queue_or_join(cleared_right(),taken_right()));
        preserve(resolved,cap,j,Action::Local(Event::Wake,taken_right()));
    }
}

// A local job is outside this owner's exact FIFO projection. Its physical
// count therefore has room for a distinct release even with undrained credit.
#[verifier::spinoff_prover]
proof fn local_headroom<F,H>(lane:Locked<F,H>,f:Fleet,cap:nat,j:Job,w:nat,prior:usize)
    requires consistent(f,cap),f.jobs.contains_key(j),f.jobs[j].owner==w,
        f.jobs[j].local,!f.jobs[j].released,lane_represents(lane,f.workers[w],prior),
    ensures lane.queue.len()+prior < lane.live,prior < usize::MAX,
{
    let owner=f.workers[w];
    assert(f.workers.contains_key(w));
    assert(ties(f,w,j));
    assert(owner.held.contains(j) && !owner.queued.contains(j));
    assert(owner.queued.subset_of(owner.held.remove(j)));
    vstd::set_lib::lemma_len_subset(owner.queued,owner.held.remove(j));
    let ids=queue_ids(owner.worker,lane.queue@);
    ids.unique_seq_to_set();
    assert(ids.len()==lane.queue.len());
}

#[verifier::spinoff_prover]
fn settle_interrupted<F,H,B,O>(dst:&mut Locked<F,H>,worker:&mut Option<Option<B>>,
        job:(bool,F,u64),observer:O,withdrawn:bool,
        pending:crate::live::Closing,Ghost(prior):Ghost<usize>,
        wake:Option<B>,Ghost(end):Ghost<Fleet>,Ghost(cap):Ghost<nat>,Ghost(j):Ghost<Job>,Ghost(w):Ghost<nat>)
        ->(out:(Option<B>,F,Option<O>,Result<Option<O>,u64>,Slot<u64,O>,
            crate::live::Closing,bool,Option<usize>))
    requires consistent(end,cap),held_for_callback(end,j,w),end.jobs[j].aborted,
        old(worker).is_none(),j==identity(j.home,job),
        lane_represents(*old(dst),end.workers[w],prior),pending.holds(prior),
    ensures out.0==wake,final(worker).is_none(),out.1==job.1,
        final(dst).live+prior+1==old(dst).live,final(dst).queue@==old(dst).queue@,
        out.5.holds(0),!out.5.armed(),out.6==pending.armed(),out.7==Some(final(dst).live),
        if withdrawn {
            out.2==Some(observer) && out.3==Err(job.2) && out.4==Slot::<u64,O>::Taken
        } else {
            out.2.is_none() && out.3==Ok(Some(observer)) && out.4==Slot::<u64,O>::Finished(job.2)
        },({
            let claimed=claimed_local(end,j);
            let next=evolve(claimed,j,Action::Release);
            let done=settled_cancel(end,j,withdrawn);
            &&& end.workers[w].closed ==> next==evolve(end,j,Action::Release)
            &&& consistent(done,cap) && done.workers==next.workers
            &&& done.jobs[j].rights==if withdrawn {taken_right()} else {cleared_right()}
            &&& done.jobs[j].rights.destroyed==1 && done.jobs[j].rights.written==1
            &&& represents(done.jobs[j].rights,out.4)
            &&& consistent(next,cap)
            &&& lane_represents(*final(dst),next.workers[w],0)
            &&& forall|other:Job|other!=j && end.jobs.contains_key(other) ==>
                #[trigger] next.jobs[other]==end.jobs[other]
            &&& forall|lane:nat|lane!=w && end.workers.contains_key(lane) ==>
                #[trigger] next.workers[lane]==end.workers[lane]
            &&& next.jobs[j].released && !allowed(next,cap,j,Action::Release)
            &&& forall|u:Rights| #![trigger dispatch(take_ticket(),Event::Begin,u)]
                dispatch(take_ticket(),Event::Begin,u) ==>
                    !allowed(claimed,cap,j,Action::Local(Event::Begin,u))
        }),
{
    proof {
        local_headroom(*old(dst),end,cap,j,w,prior);
        abort_held(end,cap,j,w);
        cancellation_receipt(end,j,w,cap,withdrawn);
        assert(end.workers[w].worker==w);
    }
    let mut slot=Slot::<u64,O>::Waiting(Some(observer));
    let removed=if withdrawn {
        let (old,prior)=withdraw_pair(worker,&mut slot);
        assert(old.is_none());
        let Slot::Waiting(displaced)=prior else {assert(false);unreachable!()};
        displaced
    } else {None};
    let (posted,asked)=pending.add(Ghost(prior));
    let (stale,result)=resolve_pair(worker,&mut slot,job.2);
    assert(stale.is_none());
    let (empty,reported)=read_outstanding(dst,posted,Ghost((prior+1) as usize));
    proof {
        let done=settled_cancel(end,j,withdrawn);
        assert(done.jobs.contains_key(j));
        assert(sound(done.jobs[j]));
        assert(represents(done.jobs[j].rights,slot));
    }
    (wake,job.1,removed,result,slot,empty,asked,reported)
}

#[verifier::spinoff_prover]
fn finish_interrupted<F,H,B,O>(dst:&mut Locked<F,H>,worker:&mut Option<Option<B>>,
        job:(bool,F,u64),observer:O,withdrawn:bool,
        pending:crate::live::Closing,Ghost(prior):Ghost<usize>,
        Ghost(states):Ghost<Seq<Fleet>>,Ghost(events):Ghost<Seq<(Job,Action)>>,
        Ghost(cap):Ghost<nat>,Ghost(j):Ghost<Job>,Ghost(w):Ghost<nat>,Ghost(idx):Ghost<nat>)
        ->(out:(Option<B>,F,Option<O>,Result<Option<O>,u64>,Slot<u64,O>,
            crate::live::Closing,bool,Option<usize>))
    requires states.len()==events.len()+1,idx < events.len(),consistent(states[0],cap),
        follows(states,events,cap),at_poll(states[0],j,w,poll_marks(events,j,0)),
        forall|i:int|0<=i<events.len() ==> #[trigger] poll_action(states[i],j,events[i].0,events[i].1),
        events[idx as int]==(j,Action::Request),!poll_marks(events,j,idx).requested,
        old(worker).is_some(),old(worker).unwrap().is_some(),
        poll_marks(events,j,events.len()).woken,poll_marks(events,j,events.len()).suspended,
        j==identity(j.home,job),lane_represents(*old(dst),states[events.len() as int].workers[w],prior),
        pending.holds(prior),
    ensures out.0==old(worker).unwrap(),final(worker).is_none(),out.1==job.1,
        final(dst).live+prior+1==old(dst).live,final(dst).queue@==old(dst).queue@,
        out.5.holds(0),!out.5.armed(),out.6==pending.armed(),out.7==Some(final(dst).live),
        if withdrawn {
            out.2==Some(observer) && out.3==Err(job.2) && out.4==Slot::<u64,O>::Taken
        } else {
            out.2.is_none() && out.3==Ok(Some(observer)) && out.4==Slot::<u64,O>::Finished(job.2)
        },({
            let end=states[events.len() as int];
            let claimed=claimed_local(end,j);
            let next=evolve(claimed,j,Action::Release);
            let done=settled_cancel(end,j,withdrawn);
            &&& end.workers[w].closed ==> next==evolve(end,j,Action::Release)
            &&& consistent(done,cap) && done.workers==next.workers
            &&& done.jobs[j].rights==if withdrawn {taken_right()} else {cleared_right()}
            &&& done.jobs[j].rights.destroyed==1 && done.jobs[j].rights.written==1
            &&& represents(done.jobs[j].rights,out.4)
            &&& consistent(next,cap)
            &&& lane_represents(*final(dst),next.workers[w],0)
            &&& forall|other:Job|other!=j && end.jobs.contains_key(other) ==>
                #[trigger] next.jobs[other]==end.jobs[other]
            &&& forall|lane:nat|lane!=w && end.workers.contains_key(lane) ==>
                #[trigger] next.workers[lane]==end.workers[lane]
            &&& next.jobs[j].released && !allowed(next,cap,j,Action::Release)
            &&& forall|u:Rights| #![trigger dispatch(take_ticket(),Event::Begin,u)]
                dispatch(take_ticket(),Event::Begin,u) ==>
                    !allowed(claimed,cap,j,Action::Local(Event::Begin,u))
        }),
{
    let wake=interrupted_poll(worker,Ghost(states),Ghost(events),Ghost(cap),Ghost(j),Ghost(w),Ghost(idx));
    settle_interrupted(dst,worker,job,observer,withdrawn,pending,Ghost(prior),
        wake,Ghost(states[events.len() as int]),Ghost(cap),Ghost(j),Ghost(w))
}
}

// Apply the same physical count result produced by scan_after_registration.
// The queue and waiter stay protected by the inbox lock during this cut.
verus! {
#[verifier::spinoff_prover]
fn refill_service<F,H>(inbox:&mut Locked<F,H>,cap:usize,returned:usize,
        movable:bool,directory:bool,future:F,serial:u64,Ghost(f):Ghost<Fleet>,Ghost(w):Ghost<nat>,
        Ghost(cuts):Ghost<Seq<Seq<Job>>>,Ghost(edits):Ghost<Seq<LaneEdit>>,
        Ghost(selected):Ghost<usize>,Ghost(scan):Ghost<(usize,nat,nat,usize,bool)>)
        ->(out:(u64,Option<H>))
    requires consistent(f,cap as nat),f.workers.contains_key(w),
        lane_represents(*old(inbox),f.workers[w],returned),old(inbox).live==cap,
        !old(inbox).closed,!old(inbox).refusing,movable ==> directory,
        !f.jobs.contains_key(identity(w,(movable,future,serial))),
        crate::live::credited_cut(cap,returned,selected,scan.0,scan.1,scan.2,scan.3,scan.4),
        lane_history(cuts,edits),head_claims(edits,edits.len())>=cap,
        cuts[0]==queue_ids(w,old(inbox).queue@).push(identity(w,(movable,future,serial))),
    ensures out==(serial,old(inbox).waiter),final(inbox).live==scan.3,
        cuts[0]==queue_ids(w,final(inbox).queue@),({
            let j=identity(w,(movable,future,out.0));
            let after=evolve(f,j,Action::Admit);
            &&& consistent(after,cap as nat)
            &&& lane_represents(*final(inbox),after.workers[w],0)
            &&& exists|i:int|0<=i<edits.len() && #[trigger] grants(cuts[i],edits[i],j)
        }),
{
    assert(f.workers[w].live<cap);
    admitted_service(inbox,cap,returned,movable,directory,future,serial,
        Ghost(f),Ghost(w),Ghost(cuts),Ghost(edits))
}
}

// No competitor edits the queue between these two lock acquisitions.
// Other jobs may still own worker capacity. The physical queue is empty,
// so the successful submission must be the next owner dispatch.
verus! {
spec fn refill_install(f:Fleet,j:Job,w:nat)->Fleet {
    evolve(evolve(f,j,Action::Admit),j,Action::Install(w))
}

#[verifier::spinoff_prover]
fn refill_head<F,H>(inbox:&mut Locked<F,H>,cap:usize,returned:usize,
        movable:bool,directory:bool,future:F,serial:u64,park:H,Ghost(f):Ghost<Fleet>,Ghost(w):Ghost<nat>,
        Ghost(selected):Ghost<usize>,Ghost(scan):Ghost<(usize,nat,nat,usize,bool)>)
        ->(out:((bool,F,u64),Option<H>))
    requires consistent(f,cap as nat),f.workers.contains_key(w),
        lane_represents(*old(inbox),f.workers[w],returned),old(inbox).live==cap,
        old(inbox).queue.len()==0,!old(inbox).closed,!old(inbox).refusing,movable ==> directory,
        !f.jobs.contains_key(identity(w,(movable,future,serial))),
        crate::live::credited_cut(cap,returned,selected,scan.0,scan.1,scan.2,scan.3,scan.4),
    ensures out==((movable,future,serial),old(inbox).waiter),final(inbox).live==scan.3,
        final(inbox).waiter==Some(park),final(inbox).queue.len()==0,({
            let j=identity(w,out.0);
            let installed=refill_install(f,j,w);
            &&& consistent(installed,cap as nat)
            &&& lane_represents(*final(inbox),installed.workers[w],0)
            &&& held_for_callback(installed,j,w)
            &&& !installed.jobs[j].aborted && !installed.workers[w].closed
        }),
{
    let ghost j=identity(w,(movable,future,serial));
    let ghost admitted=evolve(f,j,Action::Admit);
    assert(f.workers[w].live<cap);
    let (id,notify)=checked_admit(inbox,cap,returned,movable,directory,future,serial,Ghost(f),Ghost(w));
    assert(inbox.queue.len()==1);
    assert(inbox.queue@[0]==(movable,future,serial));
    let (entry,more)=checked_dispatch(inbox,directory,park,
        Ghost(admitted),Ghost(w),Ghost(cap as nat),Ghost(0usize));
    proof {
        let installed=refill_install(f,j,w);
        assert(!admitted.jobs[j].aborted);
        assert(!installed.jobs[j].aborted);
    }
    (entry,notify)
}
}

verus! {
#[verifier::spinoff_prover]
fn refill_begin<F,H,B>(inbox:&mut Locked<F,H>,cap:usize,returned:usize,
        movable:bool,directory:bool,future:F,serial:u64,park:H,wake:B,
        Ghost(f):Ghost<Fleet>,Ghost(w):Ghost<nat>,
        Ghost(selected):Ghost<usize>,Ghost(scan):Ghost<(usize,nat,nat,usize,bool)>)
        ->(out:((bool,F,u64),Option<H>,Option<Option<B>>))
    requires consistent(f,cap as nat),f.workers.contains_key(w),
        lane_represents(*old(inbox),f.workers[w],returned),old(inbox).live==cap,
        old(inbox).queue.len()==0,!old(inbox).closed,!old(inbox).refusing,movable ==> directory,
        !f.jobs.contains_key(identity(w,(movable,future,serial))),
        crate::live::credited_cut(cap,returned,selected,scan.0,scan.1,scan.2,scan.3,scan.4),
    ensures out==((movable,future,serial),old(inbox).waiter,Some(Some(wake))),
        final(inbox).live==scan.3,final(inbox).queue.len()==0,({
            let j=identity(w,out.0);
            let run=began(refill_install(f,j,w),j);
            &&& consistent(run,cap as nat) && running_owner(run,j,w)
            &&& !run.jobs[j].aborted && lane_represents(*final(inbox),run.workers[w],0)
        }),
{
    let ghost j=identity(w,(movable,future,serial));
    let ghost installed=refill_install(f,j,w);
    let (entry,notify)=refill_head(inbox,cap,returned,movable,directory,future,serial,park,
        Ghost(f),Ghost(w),Ghost(selected),Ghost(scan));
    let mut worker=Some(None);
    let ghost states=seq![installed];
    let ghost events=Seq::<(Job,Action)>::empty();
    let armed=begin_after_callback(&mut worker,wake,Ghost(states),Ghost(events),
        Ghost(cap as nat),Ghost(j),Ghost(w));
    (entry,notify,worker)
}
}

// The replacement can win a racing abort with Ready. Follow the physical
// body through the owner dispatch, the real worker registration through
// publication, and the same serial through consumption and retirement.
verus! {
#[verifier::spinoff_prover]
fn refill_ready<F,H,R,O,B>(inbox:&mut Locked<F,H>,cap:usize,returned:usize,
        movable:bool,directory:bool,future:F,serial:u64,park:H,wake:B,
        value:R,observer:O,requested:bool,pending:crate::live::Closing,
        Ghost(f):Ghost<Fleet>,Ghost(w):Ghost<nat>,
        Ghost(selected):Ghost<usize>,Ghost(scan):Ghost<(usize,nat,nat,usize,bool)>)
        ->(out:(F,Option<H>,Option<B>,Option<B>,Option<O>,Option<R>,crate::live::Closing,bool))
    requires consistent(f,cap as nat),f.workers.contains_key(w),pending.holds(0),
        lane_represents(*old(inbox),f.workers[w],returned),old(inbox).live==cap,
        old(inbox).queue.len()==0,!old(inbox).closed,!old(inbox).refusing,movable ==> directory,
        !f.jobs.contains_key(identity(w,(movable,future,serial))),
        crate::live::credited_cut(cap,returned,selected,scan.0,scan.1,scan.2,scan.3,scan.4),
    ensures out.0==future,out.1==old(inbox).waiter,out.4==Some(observer),out.5==Some(value),
        if requested {out.2==Some(wake) && out.3.is_none()}
        else {out.2.is_none() && out.3==Some(wake)},
        out.6.holds(0),!out.6.armed(),out.7==pending.armed(),
        final(inbox).live+returned==cap,final(inbox).queue.len()==0,({
            let j=identity(w,(movable,future,serial));
            let run=began(refill_install(f,j,w),j);
            let end=joined_result(if requested {evolve(run,j,Action::Request)} else {run},j);
            &&& consistent(end,cap as nat)
            &&& lane_represents(*final(inbox),end.workers[w],0)
            &&& end.jobs[j].rights==taken_right() && end.jobs[j].aborted==requested
            &&& !allowed(end,cap as nat,j,Action::Release)
        }),
{
    let ghost j=identity(w,(movable,future,serial));
    let ghost installed=refill_install(f,j,w);
    let (entry,notify,mut worker)=refill_begin(inbox,cap,returned,movable,directory,future,serial,
        park,wake,Ghost(f),Ghost(w),Ghost(selected),Ghost(scan));
    let (abort,finish,signal,receipt,cleared,ask,left)=ready_with_abort(
        inbox,&mut worker,value,observer,requested,pending,Ghost(0usize),
        Ghost(began(installed,j)),Ghost(cap as nat),Ghost(j),Ghost(w));
    (entry.1,notify,abort,finish,signal,receipt,cleared,ask)
}
}

// Either side of the Pending boundary consumes exactly the worker wake
// installed for this replacement. A withdrawn receipt has no observer
// to notify and hands its cancellation value back to the publisher.
verus! {
#[verifier::spinoff_prover]
fn refill_cancel<F,H,O,B>(inbox:&mut Locked<F,H>,cap:usize,returned:usize,
        movable:bool,directory:bool,future:F,serial:u64,park:H,wake:B,
        observer:O,early:bool,withdrawn:bool,pending:crate::live::Closing,
        Ghost(f):Ghost<Fleet>,Ghost(w):Ghost<nat>,
        Ghost(selected):Ghost<usize>,Ghost(scan):Ghost<(usize,nat,nat,usize,bool)>)
        ->(out:(Option<H>,Option<B>,F,Option<O>,Result<Option<O>,u64>,Slot<u64,O>,
            crate::live::Closing,bool))
    requires consistent(f,cap as nat),f.workers.contains_key(w),pending.holds(0),
        lane_represents(*old(inbox),f.workers[w],returned),old(inbox).live==cap,
        old(inbox).queue.len()==0,!old(inbox).closed,!old(inbox).refusing,movable ==> directory,
        !f.jobs.contains_key(identity(w,(movable,future,serial))),
        crate::live::credited_cut(cap,returned,selected,scan.0,scan.1,scan.2,scan.3,scan.4),
    ensures out.0==old(inbox).waiter,out.1==Some(wake),out.2==future,
        if withdrawn {
            out.3==Some(observer) && out.4==Err(serial) && out.5==Slot::<u64,O>::Taken
        } else {
            out.3.is_none() && out.4==Ok(Some(observer)) && out.5==Slot::<u64,O>::Finished(serial)
        },
        out.6.holds(0),!out.6.armed(),out.7==pending.armed(),
        final(inbox).live+returned==cap,final(inbox).queue.len()==0,({
            let j=identity(w,(movable,future,serial));
            let run=began(refill_install(f,j,w),j);
            let end=delivered(run,j,early);
            let done=settled_cancel(end,j,withdrawn);
            &&& delivered(run,j,true)==delivered(run,j,false)
            &&& consistent(done,cap as nat)
            &&& lane_represents(*final(inbox),done.workers[w],0)
            &&& done.jobs[j].rights.destroyed==1 && done.jobs[j].rights.written==1
            &&& represents(done.jobs[j].rights,out.5)
        }),
{
    let ghost j=identity(w,(movable,future,serial));
    let ghost run=began(refill_install(f,j,w),j);
    let (entry,notify,mut worker)=refill_begin(inbox,cap,returned,movable,directory,future,serial,
        park,wake,Ghost(f),Ghost(w),Ghost(selected),Ghost(scan));
    let claimed=request_across_pending(&mut worker,early,Ghost(run),Ghost(cap as nat),Ghost(j),Ghost(w));
    let (signal,body,removed,result,slot,cleared,ask,left)=settle_interrupted(
        inbox,&mut worker,entry,observer,withdrawn,pending,Ghost(0usize),claimed,
        Ghost(delivered(run,j,early)),Ghost(cap as nat),Ghost(j),Ghost(w));
    (notify,signal,body,removed,result,slot,cleared,ask)
}
}
