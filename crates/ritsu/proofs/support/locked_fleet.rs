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
        &&& counter_step((old(inbox).live,returned),(final(inbox).live,0usize),cap as nat,
            counter_effect(f,w,(j,Action::Admit)),returned)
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
        &&& counter_step((old(inbox).live,prior_count),(final(inbox).live,prior_count),cap,
            counter_effect(f,w,(j,Action::Install(w))),0usize)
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
            &&& counter_step((old(src).live,stale),(final(src).live,stale),cap as nat,
                counter_effect(f,victim as nat,(j,Action::Install(id as nat))),0usize)
            &&& counter_step((old(dst).live,returned),(final(dst).live,0usize),cap as nat,
                counter_effect(f,id as nat,(j,Action::Install(id as nat))),returned)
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
        &&& counter_step((old(dst).live,prior),(final(dst).live,0usize),cap,
            counter_effect(end,w,(j,Action::Release)),(prior+1) as usize)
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
            &&& counter_step((old(dst).live,prior),(final(dst).live,0usize),cap,
                counter_effect(before,w,(j,Action::Release)),(prior+1) as usize)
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

// The destructor log is a permutation of physical identities. Neither
// equal payloads nor interleaved count reads can hide a duplicate.
spec fn ownership_split(original:Set<Job>,left:Seq<Job>,done:Seq<Job>)->bool {
    &&& left.no_duplicates() && done.no_duplicates()
    &&& forall|j:Job| #[trigger] original.contains(j)==
        (left.to_set().contains(j) || done.to_set().contains(j))
    &&& forall|j:Job| #[trigger] left.to_set().contains(j) ==> !done.to_set().contains(j)
}

#[verifier::spinoff_prover]
proof fn return_identity<F>(w:nat,original:Set<Job>,batch:Seq<(bool,F,u64)>,
        log:Seq<(bool,F,u64)>,at:int)
    requires 0<=at<batch.len(),ownership_split(original,queue_ids(w,batch),queue_ids(w,log)),
    ensures ownership_split(original,queue_ids(w,batch.remove(at)),queue_ids(w,log.push(batch[at]))),
{
    let left=queue_ids(w,batch);
    let done=queue_ids(w,log);
    let j=identity(w,batch[at]);
    assert(left[at]==j);
    assert(left.to_set().contains(j));
    assert(!done.to_set().contains(j));
    remove_ids(w,batch,at);
    append_ids(w,log,batch[at]);
    done.lemma_push_to_set_commute(j);
    assert(!done.contains(j));
    assert(done.push(j).no_duplicates());
    let rest=queue_ids(w,batch.remove(at));
    let after=queue_ids(w,log.push(batch[at]));
    assert forall|k:Job| #[trigger] original.contains(k)==
        (rest.to_set().contains(k) || after.to_set().contains(k)) by {
        assert(original.contains(k)==(left.to_set().contains(k) || done.to_set().contains(k)));
    }
    assert forall|k:Job| #[trigger] rest.to_set().contains(k) implies !after.to_set().contains(k) by {
        assert(k!=j);
        assert(left.to_set().contains(k));
    }
}

spec fn return_records(before:Fleet,after:Fleet,w:nat,cap:nat,done:Set<Job>)->bool {
    &&& after.jobs.dom()==before.jobs.dom()
    &&& forall|j:Job| #[trigger] done.contains(j) ==> {
        &&& after.jobs.contains_key(j) && after.jobs[j].owner==w
        &&& after.jobs[j].released && !allowed(after,cap,j,Action::Release)
        &&& after.jobs[j].rights==owner_retire(fresh())
    }
    &&& forall|j:Job| before.jobs.contains_key(j) && !done.contains(j) ==>
        #[trigger] after.jobs[j]==before.jobs[j]
}

#[verifier::spinoff_prover]
proof fn record_retirement<F>(before:Fleet,current:Fleet,w:nat,cap:nat,
        log:Seq<(bool,F,u64)>,token:(bool,F,u64))
    requires return_records(before,current,w,cap,queue_ids(w,log).to_set()),({
        let j=identity(w,token);
        let after=evolve(current,j,Action::Release);
        &&& allowed(current,cap,j,Action::Release)
        &&& after.jobs[j].owner==w && after.jobs[j].released
        &&& after.jobs[j].rights==owner_retire(fresh())
    }),
    ensures return_records(before,evolve(current,identity(w,token),Action::Release),
        w,cap,queue_ids(w,log.push(token)).to_set()),
{
    let j=identity(w,token);
    let after=evolve(current,j,Action::Release);
    let done=queue_ids(w,log).to_set();
    let next=queue_ids(w,log.push(token)).to_set();
    append_ids(w,log,token);
    queue_ids(w,log).lemma_push_to_set_commute(j);
    assert(next==done.insert(j));
    assert(current.jobs.contains_key(j));
    assert(after.jobs.dom() =~= before.jobs.dom());
    assert forall|k:Job| #[trigger] next.contains(k) implies {
        &&& after.jobs.contains_key(k) && after.jobs[k].owner==w
        &&& after.jobs[k].released && !allowed(after,cap,k,Action::Release)
        &&& after.jobs[k].rights==owner_retire(fresh())
    } by {
        if k!=j {
            assert(done.contains(k));
            assert(current.jobs.contains_key(k) && current.jobs[k].released);
            assert(after.jobs[k]==current.jobs[k]);
        }
    }
    assert forall|k:Job| before.jobs.contains_key(k) && !next.contains(k) implies
        #[trigger] after.jobs[k]==before.jobs[k] by {
        assert(!done.contains(k) && k!=j);
        assert(current.jobs[k]==before.jobs[k]);
    }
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
        queue_ids(w,out.0@).no_duplicates(),queue_ids(w,out.0@).to_set()==f.workers[w].queued,
        return_records(f,out.2@,w,cap,f.workers[w].queued),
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
    proof {
        assert(f.workers[w].worker==w);
        assert(queue_ids(w,tokens@).len()==0);
        assert(queue_ids(w,tokens@).to_set() =~= Set::<Job>::empty());
        assert(ownership_split(f.workers[w].queued,queue_ids(w,batch@),queue_ids(w,tokens@)));
        assert(return_records(f,f,w,cap,queue_ids(w,tokens@).to_set()));
    }
    while batch.len()>0
        invariant
            consistent(current,cap),current.workers.contains_key(w),
            retiring(*lane,batch@,current.workers[w],due),pending.holds(due),
            lane.live+prior_count+tokens.len()==old(lane).live+due,
            tokens.len()+batch.len()==old(batch).len(),order.len()==old(batch).len(),
            retirement_log(old(batch)@,order@,tokens@),
            ownership_split(f.workers[w].queued,queue_ids(w,batch@),queue_ids(w,tokens@)),
            return_records(f,current,w,cap,queue_ids(w,tokens@).to_set()),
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
        proof {
            log_step(old(batch)@,order@,tokens@,batch@,at);
            return_identity(w,f.workers[w].queued,batch@,tokens@,at as int);
        }
        let (token,next,wake)=discard_closed(lane,batch,at,pending,
            Ghost(current),Ghost(w),Ghost(cap),Ghost(due));
        proof {
            record_retirement(f,current,w,cap,tokens@,token);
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
    assert(queue_ids(w,tokens@).to_set() =~= f.workers[w].queued);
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
            &&& counter_step((old(dst).live,prior),(final(dst).live,0usize),cap,
                counter_effect(claimed,w,(j,Action::Release)),(prior+1) as usize)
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

// The physical live word includes published returns until the serial
// inbox holder drains them. A steal transfers a live unit directly.
// Only the owner at release time posts a deferred unit.
verus! {
spec fn counter_effect(p:Fleet,w:nat,e:(Job,Action))->(int,int) {
    let j=e.0;
    let owner=p.jobs[j].owner;
    match e.1 {
        Action::Admit=>if w==j.home {(1,0)} else {(0,0)},
        Action::Install(dst)=>if dst==owner {(0,0)}
            else if w==owner {(-1,0)} else if w==dst {(1,0)} else {(0,0)},
        Action::Release=>if w==owner {(0,1)} else {(0,0)},
        _=>(0,0),
    }
}

spec fn counters_fit(p:Fleet,w:nat,cap:nat,c:(usize,usize))->bool {
    &&& p.workers.contains_key(w)
    &&& c.0<=cap
    &&& c.0==p.workers[w].live+c.1
}

spec fn counter_step(old_count:(usize,usize),next:(usize,usize),
        cap:nat,effect:(int,int),drained:usize)->bool {
    &&& drained<=old_count.1+effect.1
    &&& next.0+drained==old_count.0+effect.0
    &&& next.1+drained==old_count.1+effect.1
    &&& effect.0==1 ==> old_count.0 < cap+drained
}

#[verifier::spinoff_prover]
proof fn counter_action(p:Fleet,w:nat,cap:nat,j:Job,a:Action)
    requires consistent(p,cap),p.workers.contains_key(w),allowed(p,cap,j,a),
    ensures ({
        let after=evolve(p,j,a);
        let delta=counter_effect(p,w,(j,a));
        &&& after.workers.contains_key(w)
        &&& after.workers[w].live+delta.1==p.workers[w].live+delta.0
        &&& delta.0<=1
    }),
{
    if p.jobs.contains_key(j) && p.jobs[j].owner==w && !p.jobs[j].released {
        assert(ties(p,w,j));
        assert(p.workers[w].held.contains(j));
        assert(p.workers[w].live>0);
    }
    match a {
        Action::Install(dst)=>{
            if dst!=p.jobs[j].owner && w==p.jobs[j].owner {
                assert(p.workers[w].live>0);
            }
        },
        Action::Release=>{if w==p.jobs[j].owner {assert(p.workers[w].live>0);}},
        _=>{},
    }
}

spec fn counter_history(states:Seq<Fleet>,events:Seq<(Job,Action)>,cap:nat,w:nat,
        counts:Seq<(usize,usize)>,drains:Seq<usize>)->bool {
    &&& states.len()==events.len()+1 && consistent(states[0],cap) && follows(states,events,cap)
    &&& counts.len()==states.len() && drains.len()==events.len()
    &&& counters_fit(states[0],w,cap,counts[0])
    &&& forall|i:int|0<=i<events.len() ==> counter_step(counts[i],#[trigger] counts[i+1],
        cap,counter_effect(states[i],w,events[i]),drains[i])
}

#[verifier::spinoff_prover]
proof fn counter_prefix(states:Seq<Fleet>,events:Seq<(Job,Action)>,cap:nat,w:nat,
        counts:Seq<(usize,usize)>,drains:Seq<usize>,n:nat)
    requires counter_history(states,events,cap,w,counts,drains),n<=events.len(),
    ensures counters_fit(states[n as int],w,cap,counts[n as int]),
    decreases n,
{
    if n>0 {
        let i=n-1;
        counter_prefix(states,events,cap,w,counts,drains,i as nat);
        trace(states,events,cap,i as nat);
        let (j,a)=events[i];
        let p=states[i];
        assert(states[i+1]==evolve(p,j,a));
        assert(allowed(p,cap,j,a));
        counter_action(p,w,cap,j,a);
        let delta=counter_effect(p,w,events[i]);
        assert(counter_step(counts[i],counts[i+1],cap,delta,drains[i]));
        assert(counts[i+1].0<=cap);
        assert(counts[i+1].0==states[i+1].workers[w].live+counts[i+1].1);
    }
}
}

// Derive the capacity side of the lane representation at the end of
// an arbitrary history. No per-cut agreement with abstract live counts
// is assumed. The physical and abstract queues are empty at this cut.
verus! {
#[verifier::spinoff_prover]
fn cancel_after_history<F,H,O,B>(inbox:&mut Locked<F,H>,cap:usize,returned:usize,
        movable:bool,directory:bool,future:F,serial:u64,park:H,wake:B,
        observer:O,early:bool,withdrawn:bool,pending:crate::live::Closing,
        Ghost(states):Ghost<Seq<Fleet>>,Ghost(events):Ghost<Seq<(Job,Action)>>,Ghost(w):Ghost<nat>,
        Ghost(counts):Ghost<Seq<(usize,usize)>>,Ghost(drains):Ghost<Seq<usize>>,
        Ghost(selected):Ghost<usize>,Ghost(scan):Ghost<(usize,nat,nat,usize,bool)>)
        ->(out:(Option<H>,Option<B>,F,Option<O>,Result<Option<O>,u64>,Slot<u64,O>,
            crate::live::Closing,bool))
    requires counter_history(states,events,cap as nat,w,counts,drains),pending.holds(0),
        counts.last()==(cap,returned),old(inbox).live==cap,old(inbox).movable==0,
        !states.last().workers[w].closed,states.last().workers[w].queued==Set::<Job>::empty(),
        old(inbox).queue.len()==0,!old(inbox).closed,!old(inbox).refusing,movable ==> directory,
        !states.last().jobs.contains_key(identity(w,(movable,future,serial))),
        crate::live::credited_cut(cap,returned,selected,scan.0,scan.1,scan.2,scan.3,scan.4),
    ensures final(inbox).live==states.last().workers[w].live,final(inbox).queue.len()==0,
        out.0==old(inbox).waiter,out.1==Some(wake),out.2==future,
        out.6.holds(0),!out.6.armed(),out.7==pending.armed(),
        if withdrawn {
            out.3==Some(observer) && out.4==Err(serial) && out.5==Slot::<u64,O>::Taken
        } else {
            out.3.is_none() && out.4==Ok(Some(observer)) && out.5==Slot::<u64,O>::Finished(serial)
        },
{
    let ghost f=states.last();
    proof {
        let n=events.len();
        counter_prefix(states,events,cap as nat,w,counts,drains,n);
        trace(states,events,cap as nat,n);
        assert(f==states[n as int]);
        assert(counts.last()==counts[n as int]);
        assert(counters_fit(f,w,cap as nat,(cap,returned)));
        assert(f.workers[w].worker==w);
        let ids=queue_ids(w,inbox.queue@);
        assert(ids.no_duplicates());
        assert(ids.to_set() =~= Set::<Job>::empty());
        assert(lane_represents(*inbox,f.workers[w],returned));
    }
    refill_cancel(inbox,cap,returned,movable,directory,future,serial,park,wake,
        observer,early,withdrawn,pending,Ghost(f),Ghost(w),Ghost(selected),Ghost(scan))
}
}

// Each concrete operation extends a history by its own two count
// observations. The next cut does not assume a fresh inbox.
verus! {
#[verifier::spinoff_prover]
proof fn existing_event(states:Seq<Fleet>,events:Seq<(Job,Action)>,cap:nat,i:int)
    requires follows(states,events,cap),states.len()==events.len()+1,0<=i<events.len(),
    ensures allowed(states[i],cap,events[i].0,events[i].1),
        states[i+1]==evolve(states[i],events[i].0,events[i].1),
{}

#[verifier::spinoff_prover]
proof fn append_follows(states:Seq<Fleet>,events:Seq<(Job,Action)>,cap:nat,j:Job,a:Action)
    requires follows(states,events,cap),states.len()==events.len()+1,allowed(states.last(),cap,j,a),
    ensures follows(states.push(evolve(states.last(),j,a)),events.push((j,a)),cap),
{
    let q=states.push(evolve(states.last(),j,a));
    let e=events.push((j,a));
    assert(follows(q,e,cap)) by {
        assert forall|i:int|0<=i<e.len() implies (
            allowed(q[i],cap,(#[trigger] e[i]).0,e[i].1)
            && q[i+1]==evolve(q[i],e[i].0,e[i].1)) by {
            if i<events.len() {
                existing_event(states,events,cap,i);
                assert(q[i]==states[i] && q[i+1]==states[i+1] && e[i]==events[i]);
            } else {
                assert(i==events.len() && q[i]==states.last() && e[i]==(j,a));
                assert(q[i+1]==evolve(states.last(),j,a));
            }
        }
        assert(forall|i:int| 0<=i<e.len() ==> (
            allowed(q[i],cap,(#[trigger] e[i]).0,e[i].1)
            && q[i+1]==evolve(q[i],e[i].0,e[i].1)));
    }
}

#[verifier::spinoff_prover]
proof fn extend_counters(states:Seq<Fleet>,events:Seq<(Job,Action)>,cap:nat,w:nat,
        counts:Seq<(usize,usize)>,drains:Seq<usize>,j:Job,a:Action,
        next:(usize,usize),drained:usize)
    requires counter_history(states,events,cap,w,counts,drains),
        allowed(states.last(),cap,j,a),
        counter_step(counts.last(),next,cap,counter_effect(states.last(),w,(j,a)),drained),
    ensures counter_history(states.push(evolve(states.last(),j,a)),events.push((j,a)),cap,w,
            counts.push(next),drains.push(drained)),
        counters_fit(evolve(states.last(),j,a),w,cap,next),
{
    let after=evolve(states.last(),j,a);
    let q=states.push(after);
    let e=events.push((j,a));
    let c=counts.push(next);
    let d=drains.push(drained);
    let n=events.len();
    assert(states.last()==states[n as int] && counts.last()==counts[n as int]);
    assert(follows(states,events,cap));
    append_follows(states,events,cap,j,a);
    assert forall|i:int|0<=i<e.len() implies
        counter_step(c[i],#[trigger] c[i+1],cap,counter_effect(q[i],w,e[i]),d[i]) by {
        if i<n {
            assert(counter_step(counts[i],counts[i+1],cap,counter_effect(states[i],w,events[i]),drains[i]));
        } else {assert(i==n);}
    }
    assert(states.len()>0 && counts.len()>0);
    assert(q[0]==states[0] && c[0]==counts[0]);
    assert(consistent(q[0],cap));
    assert(counters_fit(q[0],w,cap,c[0]));
    assert(follows(q,e,cap));
    assert(q.len()==e.len()+1 && q.len()==c.len() && e.len()==d.len());
    assert(counter_history(q,e,cap,w,c,d));
    counter_prefix(q,e,cap,w,c,d,e.len());
}
}

// A legal prior history and a physical lane ending at the last cut
// can be continued using the production submission projection.
verus! {
#[verifier::spinoff_prover]
fn append_admission<F,H>(inbox:&mut Locked<F,H>,cap:usize,returned:usize,
        movable:bool,directory:bool,future:F,serial:u64,Ghost(w):Ghost<nat>,
        Ghost(states):Ghost<Seq<Fleet>>,Ghost(events):Ghost<Seq<(Job,Action)>>,
        Ghost(counts):Ghost<Seq<(usize,usize)>>,Ghost(drains):Ghost<Seq<usize>>)
        ->(out:(u64,Option<H>))
    requires counter_history(states,events,cap as nat,w,counts,drains),
        counts.last()==(old(inbox).live,returned),old(inbox).live < cap+returned,
        lane_represents(*old(inbox),states.last().workers[w],returned),
        !old(inbox).closed,!old(inbox).refusing,movable ==> directory,
        !states.last().jobs.contains_key(identity(w,(movable,future,serial))),
    ensures out==(serial,old(inbox).waiter),final(inbox).waiter.is_none(),
        final(inbox).queue@==old(inbox).queue@.push((movable,future,serial)),({
            let j=identity(w,(movable,future,serial));
            let after=evolve(states.last(),j,Action::Admit);
            &&& counter_history(states.push(after),events.push((j,Action::Admit)),cap as nat,w,
                    counts.push((final(inbox).live,0usize)),drains.push(returned))
            &&& lane_represents(*final(inbox),after.workers[w],0)
            &&& counters_fit(after,w,cap as nat,(final(inbox).live,0usize))
        }),
{
    let ghost j=identity(w,(movable,future,serial));
    let ghost f=states.last();
    proof {
        let n=events.len();
        counter_prefix(states,events,cap as nat,w,counts,drains,n);
        trace(states,events,cap as nat,n);
        assert(f==states[n as int] && counts.last()==counts[n as int]);
        assert(f.workers[w].live<cap);
    }
    let issued=checked_admit(inbox,cap,returned,movable,directory,future,serial,Ghost(f),Ghost(w));
    proof {
        extend_counters(states,events,cap as nat,w,counts,drains,j,Action::Admit,(inbox.live,0usize),returned);
    }
    issued
}
}

// The same install event extends the two worker histories. Source
// returns are left pending; only the destination exchanges its count.
verus! {
#[verifier::spinoff_prover]
fn append_steal<F,H>(src:&mut Locked<F,H>,dst:&mut Locked<F,H>,id:usize,victim:usize,
        at:usize,returned:usize,cap:usize,Ghost(stale):Ghost<usize>,
        Ghost(states):Ghost<Seq<Fleet>>,Ghost(events):Ghost<Seq<(Job,Action)>>,
        Ghost(left):Ghost<Seq<(usize,usize)>>,Ghost(a):Ghost<Seq<usize>>,
        Ghost(right):Ghost<Seq<(usize,usize)>>,Ghost(b):Ghost<Seq<usize>>)
        ->(out:Option<((bool,F,u64),usize)>)
    requires id!=victim,
        counter_history(states,events,cap as nat,victim as nat,left,a),
        counter_history(states,events,cap as nat,id as nat,right,b),
        left.last()==(old(src).live,stale),right.last()==(old(dst).live,returned),
        lane_represents(*old(src),states.last().workers[victim as nat],stale),
        lane_represents(*old(dst),states.last().workers[id as nat],returned),
        !old(src).closed,!old(dst).closed,old(dst).live < cap+returned,
        old(dst).queue.len()==0,old(src).movable>0,
        at<old(src).queue.len(),old(src).queue@[at as int].0,
        forall|i:int|at<i<old(src).queue.len() ==> !(#[trigger] old(src).queue@[i]).0,
    ensures out==Some((old(src).queue@[at as int],id)),
        final(src).queue@==old(src).queue@.remove(at as int),
        final(src).live+final(dst).live+returned==old(src).live+old(dst).live,({
            let j=identity(victim as nat,old(src).queue@[at as int]);
            let after=evolve(states.last(),j,Action::Install(id as nat));
            let timeline=states.push(after);
            let trace2=events.push((j,Action::Install(id as nat)));
            &&& consistent(after,cap as nat) && held_for_callback(after,j,id as nat)
            &&& lane_represents(*final(src),after.workers[victim as nat],stale)
            &&& lane_represents(*final(dst),after.workers[id as nat],0)
            &&& counter_history(timeline,trace2,cap as nat,victim as nat,
                left.push((final(src).live,stale)),a.push(0usize))
            &&& counter_history(timeline,trace2,cap as nat,id as nat,
                right.push((final(dst).live,0usize)),b.push(returned))
        }),
{
    let ghost f=states.last();
    let ghost w=victim as nat;
    let ghost v=id as nat;
    let ghost j=identity(w,src.queue@[at as int]);
    proof {
        let n=events.len();
        counter_prefix(states,events,cap as nat,w,left,a,n);
        counter_prefix(states,events,cap as nat,v,right,b,n);
        trace(states,events,cap as nat,n);
        assert(f==states[n as int]);
        assert(left.last()==left[n as int] && right.last()==right[n as int]);
        assert(counters_fit(f,w,cap as nat,(src.live,stale)));
        assert(counters_fit(f,v,cap as nat,(dst.live,returned)));
        assert(f.workers[v].live<cap);
    }
    let claimed=checked_steal(src,dst,id,victim,at,returned,cap,Ghost(f),Ghost(stale));
    proof {
        let event=Action::Install(v);
        extend_counters(states,events,cap as nat,w,left,a,j,event,(src.live,stale),0usize);
        extend_counters(states,events,cap as nat,v,right,b,j,event,(dst.live,0usize),returned);
    }
    claimed
}
}

// The producer hands a reservation back before any admission scanner
// takes the counter. In particular, a stolen job charges the destination.
verus! {
#[verifier::spinoff_prover]
fn append_return(live:usize,pending:crate::live::Closing,Ghost(n):Ghost<usize>,
        Ghost(states):Ghost<Seq<Fleet>>,Ghost(events):Ghost<Seq<(Job,Action)>>,
        Ghost(counts):Ghost<Seq<(usize,usize)>>,Ghost(drains):Ghost<Seq<usize>>,
        Ghost(cap):Ghost<nat>,Ghost(w):Ghost<nat>,Ghost(j):Ghost<Job>)
        ->(out:(crate::live::Closing,bool))
    requires counter_history(states,events,cap,w,counts,drains),
        counts.last()==(live,n),pending.holds(n),
        allowed(states.last(),cap,j,Action::Release),states.last().jobs[j].owner==w,
    ensures n<live,out.0.holds((n+1) as usize),!out.0.armed(),out.1==pending.armed(),({
        let after=evolve(states.last(),j,Action::Release);
        let c=(live,(n+1) as usize);
        &&& counter_history(states.push(after),events.push((j,Action::Release)),cap,w,
            counts.push(c),drains.push(0usize))
        &&& counters_fit(after,w,cap,c)
        &&& consistent(after,cap) && !allowed(after,cap,j,Action::Release)
    }),
{
    proof {
        let f=states.last();
        let k=events.len();
        counter_prefix(states,events,cap,w,counts,drains,k);
        trace(states,events,cap,k);
        assert(f==states[k as int] && counts.last()==counts[k as int]);
        assert(ties(f,w,j));
        assert(f.workers[w].held.contains(j));
        assert(f.workers[w].live>0);
        assert(n<live);
        preserve(f,cap,j,Action::Release);
        extend_counters(states,events,cap,w,counts,drains,j,Action::Release,
            (live,(n+1) as usize),0usize);
    }
    pending.add(Ghost(n))
}
}

// A returning transfer callback finds its owner closed. Keep the
// already accepted body out of the queue, publish exactly one return,
// and observe the drained count through the worker query.
verus! {
#[verifier::spinoff_prover]
fn close_held_history<F,H>(inbox:&mut Locked<F,H>,pending:crate::live::Closing,
        Ghost(n):Ghost<usize>,Ghost(cap):Ghost<nat>,Ghost(w):Ghost<nat>,Ghost(j):Ghost<Job>,
        Ghost(states):Ghost<Seq<Fleet>>,Ghost(events):Ghost<Seq<(Job,Action)>>,
        Ghost(counts):Ghost<Seq<(usize,usize)>>,Ghost(drains):Ghost<Seq<usize>>)
        ->(out:(Option<H>,crate::live::Closing,bool,Option<usize>))
    requires counter_history(states,events,cap,w,counts,drains),
        counts.last()==(old(inbox).live,n),pending.holds(n),
        held_for_callback(states.last(),j,w),
        lane_represents(*old(inbox),states.last().workers[w],n),
    ensures out.0==old(inbox).waiter,out.1.holds(0),!out.1.armed(),
        out.2==pending.armed(),out.3==Some(final(inbox).live),
        final(inbox).closed && final(inbox).waiter.is_none(),
        final(inbox).queue@==old(inbox).queue@,final(inbox).live+n+1==old(inbox).live,({
            let stopped=evolve(states.last(),j,Action::Stop(w));
            let retired=evolve(stopped,j,Action::Release);
            &&& consistent(retired,cap) && !allowed(retired,cap,j,Action::Release)
            &&& lane_represents(*final(inbox),retired.workers[w],0)
            &&& counter_history(states.push(stopped).push(retired),
                events.push((j,Action::Stop(w))).push((j,Action::Release)),cap,w,
                counts.push(counts.last()).push((final(inbox).live,0usize)),
                drains.push(0usize).push((n+1) as usize))
        }),
{
    let ghost f=states.last();
    let ghost stopped=evolve(f,j,Action::Stop(w));
    proof {
        let k=events.len();
        counter_prefix(states,events,cap,w,counts,drains,k);
        trace(states,events,cap,k);
        assert(f==states[k as int] && counts.last()==counts[k as int]);
    }
    let notify=checked_stop(inbox,Ghost(f),Ghost(w),Ghost(cap),Ghost(n),Ghost(j));
    let ghost path=states.push(stopped);
    let ghost steps=events.push((j,Action::Stop(w)));
    let ghost cuts=counts.push(counts.last());
    let ghost scans=drains.push(0usize);
    proof {
        extend_counters(states,events,cap,w,counts,drains,j,Action::Stop(w),counts.last(),0usize);
        assert(path.last()==stopped && cuts.last()==(inbox.live,n));
        assert(stopped.workers[w].closed);
        assert(held_for_callback(stopped,j,w));
        assert(allowed(stopped,cap,j,Action::Release));
        local_headroom(*inbox,stopped,cap,j,w,n);
    }
    let (posted,asked)=append_return(inbox.live,pending,Ghost(n),Ghost(path),Ghost(steps),
        Ghost(cuts),Ghost(scans),Ghost(cap),Ghost(w),Ghost(j));
    let (cleared,report)=read_outstanding(inbox,posted,Ghost((n+1) as usize));
    proof {
        let after=evolve(stopped,j,Action::Release);
        let amount=(n+1) as usize;
        assert(ties(stopped,w,j));
        assert(stopped.workers[w].queued.remove(j) =~= stopped.workers[w].queued);
        assert(after.workers[w].queued==stopped.workers[w].queued);
        assert(lane_represents(*inbox,after.workers[w],0));
        extend_counters(path,steps,cap,w,cuts,scans,j,Action::Release,(inbox.live,0usize),amount);
    }
    (notify,cleared,asked,report)
}
}

// The callback can trigger shutdown synchronously. No further queue
// edit is needed to return the destination's newly charged credit.
verus! {
#[verifier::spinoff_prover]
fn steal_then_close<F,H>(src:&mut Locked<F,H>,dst:&mut Locked<F,H>,id:usize,victim:usize,
        at:usize,returned:usize,cap:usize,pending:crate::live::Closing,Ghost(stale):Ghost<usize>,
        Ghost(states):Ghost<Seq<Fleet>>,Ghost(events):Ghost<Seq<(Job,Action)>>,
        Ghost(left):Ghost<Seq<(usize,usize)>>,Ghost(a):Ghost<Seq<usize>>,
        Ghost(right):Ghost<Seq<(usize,usize)>>,Ghost(b):Ghost<Seq<usize>>)
        ->(out:((bool,F,u64),Option<H>,crate::live::Closing,bool,Option<usize>))
    requires id!=victim,pending.holds(0),
        counter_history(states,events,cap as nat,victim as nat,left,a),
        counter_history(states,events,cap as nat,id as nat,right,b),
        left.last()==(old(src).live,stale),right.last()==(old(dst).live,returned),
        lane_represents(*old(src),states.last().workers[victim as nat],stale),
        lane_represents(*old(dst),states.last().workers[id as nat],returned),
        !old(src).closed,!old(dst).closed,old(dst).live < cap+returned,
        old(dst).queue.len()==0,old(src).movable>0,
        at<old(src).queue.len(),old(src).queue@[at as int].0,
        forall|i:int|at<i<old(src).queue.len() ==> !(#[trigger] old(src).queue@[i]).0,
    ensures out.0==old(src).queue@[at as int],out.2.holds(0),!out.2.armed(),
        out.3==pending.armed(),out.4==Some(final(dst).live),
        final(dst).closed && final(dst).waiter.is_none(),
        final(src).queue@==old(src).queue@.remove(at as int),
        final(src).live+final(dst).live+returned+1==old(src).live+old(dst).live,({
            let w=id as nat;
            let j=identity(victim as nat,out.0);
            let held=evolve(states.last(),j,Action::Install(w));
            let stopped=evolve(held,j,Action::Stop(w));
            let retired=evolve(stopped,j,Action::Release);
            &&& consistent(retired,cap as nat) && !allowed(retired,cap as nat,j,Action::Release)
            &&& lane_represents(*final(dst),retired.workers[w],0)
            &&& lane_represents(*final(src),retired.workers[victim as nat],stale)
            &&& retired.jobs[j].released && retired.jobs[j].owner==w
        }),
{
    let ghost j=identity(victim as nat,src.queue@[at as int]);
    let ghost w=id as nat;
    let ghost f=states.last();
    let ghost held=evolve(f,j,Action::Install(w));
    let ghost path=states.push(held);
    let ghost steps=events.push((j,Action::Install(w)));
    let handover=append_steal(src,dst,id,victim,at,returned,cap,Ghost(stale),Ghost(states),
        Ghost(events),Ghost(left),Ghost(a),Ghost(right),Ghost(b));
    let ghost cuts=right.push((dst.live,0usize));
    let ghost scans=b.push(returned);
    assert(path.last()==held && cuts.last()==(dst.live,0usize));
    let (notify,cleared,asked,seen)=close_held_history(dst,pending,
        Ghost(0usize),Ghost(cap as nat),Ghost(w),Ghost(j),Ghost(path),Ghost(steps),Ghost(cuts),Ghost(scans));
    proof {
        let stopped=evolve(held,j,Action::Stop(w));
        let retired=evolve(stopped,j,Action::Release);
        assert(stopped.jobs[j].owner==w);
        assert(retired.workers[victim as nat]==held.workers[victim as nat]);
    }
    (handover.unwrap().0,notify,cleared,asked,seen)
}
}

// The stop may occur at any point. Other workers may continue
// taking and offering jobs during the callback. Its own reservation
// remains at the destination until this final retirement.
verus! {
#[verifier::spinoff_prover]
fn append_callback_close<F,H>(dst:&mut Locked<F,H>,pending:crate::live::Closing,
        Ghost(prior):Ghost<usize>,Ghost(states):Ghost<Seq<Fleet>>,
        Ghost(events):Ghost<Seq<(Job,Action)>>,Ghost(cap):Ghost<nat>,
        Ghost(j):Ghost<Job>,Ghost(w):Ghost<nat>,Ghost(at):Ghost<int>,
        Ghost(counts):Ghost<Seq<(usize,usize)>>,Ghost(drains):Ghost<Seq<usize>>)
        ->(out:(crate::live::Closing,bool,Option<usize>))
    requires counter_history(states,events,cap,w,counts,drains),
        counts.last()==(old(dst).live,prior),pending.holds(prior),
        held_for_callback(states[0],j,w),
        forall|i:int|0<=i<events.len() ==> concurrent(j,events[i]),
        0<=at<states.len(),states[at].workers[w].closed,
        lane_represents(*old(dst),states.last().workers[w],prior),
    ensures out.0.holds(0),!out.0.armed(),out.1==pending.armed(),out.2==Some(final(dst).live),
        final(dst).closed,final(dst).live+prior+1==old(dst).live,final(dst).queue@==old(dst).queue@,({
            let end=states.last();
            let retired=evolve(end,j,Action::Release);
            &&& consistent(retired,cap) && !allowed(retired,cap,j,Action::Release)
            &&& lane_represents(*final(dst),retired.workers[w],0)
            &&& retired.jobs[j].owner==w && retired.jobs[j].released
            &&& retired.jobs[j].rights==owner_retire(fresh())
            &&& counter_history(states.push(retired),events.push((j,Action::Release)),cap,w,
                    counts.push((final(dst).live,0usize)),drains.push((prior+1) as usize))
            &&& forall|k:nat|k!=w && end.workers.contains_key(k) ==>
                #[trigger] retired.workers[k]==end.workers[k]
        }),
{
    proof {
        assert(states.last()==states[events.len() as int]);
        retire_after_callback(states,events,cap,j,w,at);
    }
    let answer=retire_closed(dst,pending,Ghost(prior),Ghost(states),Ghost(events),
        Ghost(cap),Ghost(j),Ghost(w),Ghost(at));
    proof {
        extend_counters(states,events,cap,w,counts,drains,j,Action::Release,
            (dst.live,0usize),(prior+1) as usize);
    }
    answer
}
}

// Keep all four sequences together while appending local worker events.
// Wake, claim and reply transitions do not change either counter.
verus! {
struct CounterTrace {
    states:Seq<Fleet>,
    events:Seq<(Job,Action)>,
    counts:Seq<(usize,usize)>,
    drains:Seq<usize>,
}

impl CounterTrace {
    spec fn legal(self,w:nat,cap:nat)->bool {
        counter_history(self.states,self.events,cap,w,self.counts,self.drains)
    }

    spec fn end(self)->Fleet { self.states.last() }

    spec fn count(self)->(usize,usize) { self.counts.last() }

    spec fn append(self,j:Job,a:Action,count:(usize,usize),n:usize)->Self {
        CounterTrace {
            states:self.states.push(evolve(self.end(),j,a)),
            events:self.events.push((j,a)),
            counts:self.counts.push(count),
            drains:self.drains.push(n),
        }
    }

    spec fn wake(self,j:Job,r:Rights)->Self {
        self.append(j,Action::Local(Event::Wake,r),self.count(),0)
    }
}

#[verifier::spinoff_prover]
proof fn append_wake(t:CounterTrace,w:nat,cap:nat,j:Job,r:Rights)
    requires t.legal(w,cap),allowed(t.end(),cap,j,Action::Local(Event::Wake,r)),
    ensures t.wake(j,r).legal(w,cap),t.wake(j,r).count()==t.count(),
        t.wake(j,r).end()==evolve(t.end(),j,Action::Local(Event::Wake,r)),
        t.wake(j,r).events.len()==t.events.len()+1,
{
    let a=Action::Local(Event::Wake,r);
    assert(counter_effect(t.end(),w,(j,a))==(0int,0int));
    extend_counters(t.states,t.events,cap,w,t.counts,t.drains,j,a,t.count(),0usize);
}
}

// A cancellation counts only once, between the claim and the reply.
// Withdrawing the result consumes the receipt but no additional credit.
verus! {
spec fn cancel_path(t:CounterTrace,j:Job,withdrawn:bool,live:usize)->CounterTrace {
    let claimed=t.wake(j,queue_ticket()).wake(j,take_ticket());
    let released=claimed.append(j,Action::Release,(live,0usize),(t.count().1+1) as usize);
    let resolved=released.wake(j,cleared_right());
    if withdrawn {resolved.wake(j,taken_right())} else {resolved}
}

#[verifier::spinoff_prover]
proof fn append_claim(t:CounterTrace,w:nat,cap:nat,j:Job)
    requires t.legal(w,cap),consistent(t.end(),cap),held_for_callback(t.end(),j,w),
    ensures ({
        let claimed=t.wake(j,queue_ticket()).wake(j,take_ticket());
        &&& claimed.legal(w,cap) && claimed.end()==claimed_local(t.end(),j)
        &&& claimed.count()==t.count() && claimed.events.len()==t.events.len()+2
    }),
{
    assert(queue_or_join(fresh(),queue_ticket()));
    append_wake(t,w,cap,j,queue_ticket());
    assert(queue_or_join(queue_ticket(),take_ticket()));
    append_wake(t.wake(j,queue_ticket()),w,cap,j,take_ticket());
}

#[verifier::spinoff_prover]
proof fn append_reply(t:CounterTrace,w:nat,cap:nat,j:Job,withdrawn:bool)
    requires t.legal(w,cap),t.end().jobs.contains_key(j),t.end().jobs[j].released,
        t.end().jobs[j].rights==owner_retire(take_ticket()),
    ensures ({
        let resolved=t.wake(j,cleared_right());
        let done=if withdrawn {resolved.wake(j,taken_right())} else {resolved};
        &&& done.legal(w,cap) && done.count()==t.count()
        &&& done.events.len()==t.events.len()+(if withdrawn {2int}else{1int})
    }),
{
    assert(queue_or_join(owner_retire(take_ticket()),cleared_right()));
    append_wake(t,w,cap,j,cleared_right());
    if withdrawn {
        assert(queue_or_join(cleared_right(),taken_right()));
        append_wake(t.wake(j,cleared_right()),w,cap,j,taken_right());
    }
}

#[verifier::spinoff_prover]
proof fn append_cancel_sequence(t:CounterTrace,w:nat,cap:nat,j:Job,withdrawn:bool,live:usize)
    requires t.legal(w,cap),consistent(t.end(),cap),held_for_callback(t.end(),j,w),
        t.end().jobs[j].aborted,live+t.count().1+1==t.count().0,
    ensures ({
        let done=cancel_path(t,j,withdrawn,live);
        &&& done.legal(w,cap) && done.count()==(live,0usize)
        &&& done.end()==settled_cancel(t.end(),j,withdrawn)
        &&& done.events.len()==t.events.len()+(if withdrawn {5int}else{4int})
    }),
{
    append_claim(t,w,cap,j);
    let claimed=t.wake(j,queue_ticket()).wake(j,take_ticket());
    let count=(live,0usize);
    let n=(t.count().1+1) as usize;
    let released=claimed.append(j,Action::Release,count,n);
    abort_held(t.end(),cap,j,w);
    assert(claimed.end().jobs[j].owner==w);
    assert(counter_step(claimed.count(),count,cap,
        counter_effect(claimed.end(),w,(j,Action::Release)),n));
    extend_counters(claimed.states,claimed.events,cap,w,claimed.counts,claimed.drains,
        j,Action::Release,count,n);
    assert(released.end()==cancellation_release(t.end(),j));
    assert(released.end().jobs.contains_key(j));
    append_reply(released,w,cap,j,withdrawn);
}
}

verus! {
#[verifier::spinoff_prover]
fn counted_interrupt<F,H,B,O>(dst:&mut Locked<F,H>,worker:&mut Option<Option<B>>,
        job:(bool,F,u64),observer:O,withdrawn:bool,
        pending:crate::live::Closing,Ghost(prior):Ghost<usize>,
        Ghost(t):Ghost<CounterTrace>,
        Ghost(cap):Ghost<nat>,Ghost(j):Ghost<Job>,Ghost(w):Ghost<nat>,Ghost(idx):Ghost<nat>)
        ->(out:(Option<B>,F,Option<O>,Result<Option<O>,u64>,Slot<u64,O>,
            crate::live::Closing,bool,Option<usize>))
    requires t.legal(w,cap),t.count()==(old(dst).live,prior),idx < t.events.len(),
        at_poll(t.states[0],j,w,poll_marks(t.events,j,0)),
        forall|i:int|0<=i<t.events.len() ==> #[trigger] poll_action(t.states[i],j,t.events[i].0,t.events[i].1),
        t.events[idx as int]==(j,Action::Request),!poll_marks(t.events,j,idx).requested,
        old(worker).is_some(),old(worker).unwrap().is_some(),
        poll_marks(t.events,j,t.events.len()).woken,poll_marks(t.events,j,t.events.len()).suspended,
        j==identity(j.home,job),lane_represents(*old(dst),t.end().workers[w],prior),
        pending.holds(prior),
    ensures out.0==old(worker).unwrap(),final(worker).is_none(),out.1==job.1,
        final(dst).live+prior+1==old(dst).live,final(dst).queue@==old(dst).queue@,
        out.5.holds(0),!out.5.armed(),out.6==pending.armed(),out.7==Some(final(dst).live),
        if withdrawn {
            out.2==Some(observer) && out.3==Err(job.2) && out.4==Slot::<u64,O>::Taken
        } else {
            out.2.is_none() && out.3==Ok(Some(observer)) && out.4==Slot::<u64,O>::Finished(job.2)
        },({
            let next=cancel_path(t,j,withdrawn,final(dst).live);
            &&& next.legal(w,cap) && next.count()==(final(dst).live,0usize)
            &&& next.end()==settled_cancel(t.end(),j,withdrawn)
            &&& next.events.len()==t.events.len()+(if withdrawn {5int}else{4int})
            &&& consistent(next.end(),cap)
            &&& lane_represents(*final(dst),next.end().workers[w],0)
            &&& next.end().jobs[j].rights.destroyed==1 && next.end().jobs[j].rights.written==1
            &&& represents(next.end().jobs[j].rights,out.4)
        }),
{
    let wake=interrupted_poll(worker,Ghost(t.states),Ghost(t.events),Ghost(cap),Ghost(j),Ghost(w),Ghost(idx));
    assert(t.end()==t.states[t.events.len() as int]);
    let answer=settle_interrupted(dst,worker,job,observer,withdrawn,pending,Ghost(prior),
        wake,Ghost(t.end()),Ghost(cap),Ghost(j),Ghost(w));
    proof {append_cancel_sequence(t,w,cap,j,withdrawn,dst.live);}
    answer
}
}

// A replacement may have consumed the old job's returned credit before
// that job publishes its result. None of the remaining local transitions
// may spend a second credit, including on a late wake during cleanup.
verus! {
spec fn settle_path(t:CounterTrace,j:Job)->CounterTrace {
    let published=t.wake(j,resolution(t.end().jobs[j].rights));
    let ready=published.append(j,Action::Local(Event::Ready,ready_right()),t.count(),0);
    ready.wake(j,cleared_right()).wake(j,taken_right())
}

#[verifier::spinoff_prover]
proof fn append_consumption(t:CounterTrace,w:nat,cap:nat,j:Job)
    requires t.legal(w,cap),t.end().jobs.contains_key(j),t.end().jobs[j].released,
        t.end().jobs[j].rights==resolution(polling_right()) ||
            t.end().jobs[j].rights==resolution(notified_right()),
    ensures ({
        let ready=t.append(j,Action::Local(Event::Ready,ready_right()),t.count(),0);
        let done=ready.wake(j,cleared_right()).wake(j,taken_right());
        &&& done.legal(w,cap) && done.count()==t.count()
        &&& done.end()==joined_after_refill(t.end(),j)
        &&& done.events.len()==t.events.len()+3
    }),
{
    let a=Action::Local(Event::Ready,ready_right());
    let ready=t.append(j,a,t.count(),0);
    assert(dispatch(t.end().jobs[j].rights,Event::Ready,ready_right()));
    extend_counters(t.states,t.events,cap,w,t.counts,t.drains,j,a,t.count(),0usize);
    assert(ready.legal(w,cap) && ready.count()==t.count());
    assert(ready.end()==evolve(t.end(),j,a));
    assert(queue_or_join(ready_right(),cleared_right()));
    append_wake(ready,w,cap,j,cleared_right());
    assert(queue_or_join(cleared_right(),taken_right()));
    append_wake(ready.wake(j,cleared_right()),w,cap,j,taken_right());
}
}

verus! {
#[verifier::spinoff_prover]
fn counted_refill_join<R,O,B>(worker:&mut Option<Option<B>>,value:R,observer:O,
        Ghost(t):Ghost<CounterTrace>,Ghost(cap):Ghost<nat>,Ghost(j):Ghost<Job>,
        Ghost(w):Ghost<nat>,Ghost(other):Ghost<Job>)
        ->(out:(Option<B>,Option<O>,R))
    requires t.legal(w,cap),owes_result(t.states[0],j,w),
        forall|i:int|0<=i<t.events.len() ==> #[trigger] release_action(t.states[i],j,t.events[i]),
        t.end().workers[w].held.contains(other),
    ensures final(worker).is_none(),out.0==match *old(worker) {Some(prior)=>prior,None=>None},
        out.1==Some(observer),out.2==value,({
            let done=settle_path(t,j);
            &&& done.legal(w,cap) && done.count()==t.count()
            &&& done.events.len()==t.events.len()+4
            &&& consistent(done.end(),cap)
            &&& done.end().workers==t.end().workers
            &&& done.end().jobs[other]==t.end().jobs[other]
            &&& done.end().jobs[j].rights==taken_right()
            &&& !allowed(done.end(),cap,j,Action::Release)
        }),
{
    assert(t.end()==t.states[t.events.len() as int]);
    let (wake,signal,mut slot)=resolve_after_refill(worker,value,observer,
        Ghost(t.states),Ghost(t.events),Ghost(cap),Ghost(j),Ghost(w),Ghost(other));
    proof {
        wake_interval(t.states,t.events,t.events.len(),j,w,cap);
        let right=resolution(t.end().jobs[j].rights);
        assert(queue_or_join(t.end().jobs[j].rights,right));
        append_wake(t,w,cap,j,right);
        let p=t.wake(j,right);
        complete_after_refill(p.end(),j,other,cap);
        append_consumption(p,w,cap,j);
    }
    let ghost prior=slot;
    let (taken,extra)=observe(&mut slot,None);
    proof {
        let consumed=observe_refines_consumption(cleared_right(),prior,None,slot,(taken,extra));
        assert(consumed==taken_right());
    }
    let Slot::Finished(result)=taken else {assert(false);unreachable!()};
    (wake,signal,result)
}
}

// A single worker's view of a global event. The two endpoints of a
// transfer use the same transfer_live operation with opposite roles.
verus! {
struct CounterOp {
    offer:bool,
    receive:bool,
    send:bool,
    post:bool,
}

spec fn implements_effect(op:CounterOp,change:(int,int),a:Action)->bool {
    &&& op.offer==(change.0==1 && a is Admit)
    &&& op.receive==(change.0==1 && a is Install)
    &&& op.send==(change.0== -1)
    &&& op.post==(change.1==1)
}

spec fn incoming(op:CounterOp)->bool {op.offer || op.receive}

spec fn posted_count(op:CounterOp,n:usize)->usize {
    if op.post {(n+1) as usize} else {n}
}

spec fn exchanged(op:CounterOp,n:usize,scan:bool)->usize {
    if scan || incoming(op) {posted_count(op,n)} else {0}
}

spec fn pending_count(op:CounterOp,n:usize,scan:bool)->usize {
    if scan || incoming(op) {0} else {posted_count(op,n)}
}

#[verifier::spinoff_prover]
fn execute_counter(live:&mut usize,peer:&mut usize,pending:crate::live::Closing,op:CounterOp,scan:bool,
        Ghost(n):Ghost<usize>,Ghost(f):Ghost<Fleet>,Ghost(j):Ghost<Job>,Ghost(a):Ghost<Action>,
        Ghost(w):Ghost<nat>,Ghost(cap):Ghost<nat>)->(out:(crate::live::Closing,bool))
    requires consistent(f,cap),allowed(f,cap,j,a),counters_fit(f,w,cap,(*old(live),n)),
        implements_effect(op,counter_effect(f,w,(j,a)),a),pending.holds(n),
        op.receive ==> *old(peer)>0,op.send ==> *old(peer)<usize::MAX,
    ensures out.0.holds(pending_count(op,n,scan)),
        out.1==(op.post && pending.armed()),out.0.armed()==(!op.post && pending.armed()),
        if op.receive {*final(peer)+1==*old(peer)} else if op.send {*final(peer)==*old(peer)+1}
        else {*final(peer)==*old(peer)},
        counter_step((*old(live),n),(*final(live),pending_count(op,n,scan)),cap,
            counter_effect(f,w,(j,a)),exchanged(op,n,scan)),
{
    proof {
        let delta=counter_effect(f,w,(j,a));
        counter_action(f,w,cap,j,a);
        preserve(f,cap,j,a);
        assert(evolve(f,j,a).workers[w].live<=cap);
        assert(incoming(op)==(delta.0==1));
        assert(delta.0==(if incoming(op) {1int} else if op.send {-1int} else {0int}));
        assert(delta.1==(if op.post {1int} else {0int}));
        assert((op.post || op.send) ==> n < *live);
        assert(incoming(op) ==> *live < cap+n);
        assert(posted_count(op,n)<=*live);
    }
    let (posted,asked)=if op.post {
        pending.add(Ghost(n))
    } else {
        (pending,false)
    };
    let rest=if scan || op.offer || op.receive {
        posted.drain(live,Ghost(posted_count(op,n)))
    } else {posted};
    if op.offer {
        crate::live::admit_live(live);
    } else if op.receive {
        transfer_live(peer,live);
    } else if op.send {
        transfer_live(live,peer);
    }
    (rest,asked)
}
}

verus! {
#[verifier::spinoff_prover]
fn replay_counter(live:&mut usize,peer:&mut usize,pending:crate::live::Closing,op:CounterOp,scan:bool,
        Ghost(t):Ghost<CounterTrace>,Ghost(j):Ghost<Job>,Ghost(a):Ghost<Action>,
        Ghost(w):Ghost<nat>,Ghost(cap):Ghost<nat>)->(out:(crate::live::Closing,bool,Ghost<CounterTrace>))
    requires t.legal(w,cap),allowed(t.end(),cap,j,a),*old(live)==t.count().0,pending.holds(t.count().1),
        implements_effect(op,counter_effect(t.end(),w,(j,a)),a),
        op.receive ==> *old(peer)>0,op.send ==> *old(peer)<usize::MAX,
    ensures out.2@.legal(w,cap),out.2@.end()==evolve(t.end(),j,a),
        out.2@.events==t.events.push((j,a)),
        out.2@.states==t.states.push(evolve(t.end(),j,a)),
        out.2@.counts==t.counts.push((*final(live),pending_count(op,t.count().1,scan))),
        out.2@.drains==t.drains.push(exchanged(op,t.count().1,scan)),
        out.0.holds(out.2@.count().1),out.2@.count().0==*final(live),
        counters_fit(out.2@.end(),w,cap,out.2@.count()),
        out.1==(op.post && pending.armed()),out.0.armed()==(!op.post && pending.armed()),
        if op.receive {*final(peer)+1==*old(peer)} else if op.send {*final(peer)==*old(peer)+1}
        else {*final(peer)==*old(peer)},
{
    let ghost n=t.count().1;
    proof {
        let len=t.events.len();
        counter_prefix(t.states,t.events,cap,w,t.counts,t.drains,len);
        trace(t.states,t.events,cap,len);
        assert(t.end()==t.states[len as int] && t.count()==t.counts[len as int]);
    }
    let (remaining,ask)=execute_counter(live,peer,pending,op,scan,
        Ghost(n),Ghost(t.end()),Ghost(j),Ghost(a),Ghost(w),Ghost(cap));
    let ghost next=(*live,pending_count(op,n,scan));
    let ghost drained=exchanged(op,n,scan);
    proof {
        extend_counters(t.states,t.events,cap,w,t.counts,t.drains,j,a,next,drained);
    }
    (remaining,ask,Ghost(t.append(j,a,next,drained)))
}
}

// Both projections share the exact same event stream. An incoming
// transfer drains the destination and subtracts directly at the source.
// No second invocation of the transfer operation is necessary.
verus! {
spec fn paired_counts(t:CounterTrace,u:CounterTrace,w:nat,v:nat,cap:nat)->bool {
    &&& w!=v && t.legal(w,cap) && u.legal(v,cap)
    &&& t.states==u.states && t.events==u.events
}

spec fn charged_here(p:Fleet,j:Job,a:Action,w:nat,v:nat)->bool {
    match a {
        Action::Admit=>j.home==w,
        Action::Install(d)=>d==w && (p.jobs[j].owner==v || p.jobs[j].owner==w),
        Action::Release=>p.jobs[j].owner==w,
        _=>true,
    }
}

#[verifier::spinoff_prover]
proof fn peer_effect(t:CounterTrace,u:CounterTrace,w:nat,v:nat,cap:nat,j:Job,a:Action,op:CounterOp)
    requires paired_counts(t,u,w,v,cap),allowed(t.end(),cap,j,a),
        charged_here(t.end(),j,a,w,v),implements_effect(op,counter_effect(t.end(),w,(j,a)),a),
    ensures !op.send,
        counter_effect(u.end(),v,(j,a))==if op.receive {(-1int,0int)} else {(0int,0int)},
        op.receive ==> u.count().1 < u.count().0,
{
    let k=u.events.len();
    counter_prefix(u.states,u.events,cap,v,u.counts,u.drains,k);
    trace(u.states,u.events,cap,k);
    assert(u.end()==u.states[k as int] && u.count()==u.counts[k as int]);
    assert(t.end()==u.end());
    counter_action(u.end(),v,cap,j,a);
    if op.receive {
        assert(counter_effect(u.end(),v,(j,a))==(-1int,0int));
        assert(u.end().workers[v].live>0);
    }
}

#[verifier::spinoff_prover]
fn replay_pair(live:&mut usize,peer:&mut usize,pending:crate::live::Closing,
        untouched:crate::live::Closing,op:CounterOp,scan:bool,
        Ghost(t):Ghost<CounterTrace>,Ghost(u):Ghost<CounterTrace>,Ghost(j):Ghost<Job>,
        Ghost(a):Ghost<Action>,Ghost(w):Ghost<nat>,Ghost(v):Ghost<nat>,Ghost(cap):Ghost<nat>)
        ->(out:(crate::live::Closing,crate::live::Closing,bool,Ghost<CounterTrace>,Ghost<CounterTrace>))
    requires paired_counts(t,u,w,v,cap),allowed(t.end(),cap,j,a),charged_here(t.end(),j,a,w,v),
        *old(live)==t.count().0,*old(peer)==u.count().0,
        pending.holds(t.count().1),untouched.holds(u.count().1),
        implements_effect(op,counter_effect(t.end(),w,(j,a)),a),
    ensures paired_counts(out.3@,out.4@,w,v,cap),
        out.3@.events==t.events.push((j,a)),out.3@.end()==evolve(t.end(),j,a),
        out.3@.states==t.states.push(evolve(t.end(),j,a)),
        out.0.holds(out.3@.count().1),out.3@.count().0==*final(live),
        out.4@.count()==(*final(peer),u.count().1),out.1==untouched,
        out.1.holds(out.4@.count().1),out.2==(op.post && pending.armed()),
        out.0.armed()==(!op.post && pending.armed()),
        if op.receive {*final(peer)+1==*old(peer)} else {*final(peer)==*old(peer)},
{
    proof {peer_effect(t,u,w,v,cap,j,a,op);}
    let (word,ask,Ghost(active))=replay_counter(live,peer,pending,op,scan,
        Ghost(t),Ghost(j),Ghost(a),Ghost(w),Ghost(cap));
    let ghost next=(*peer,u.count().1);
    let ghost passive=u.append(j,a,next,0usize);
    proof {
        extend_counters(u.states,u.events,cap,v,u.counts,u.drains,j,a,next,0usize);
        assert(passive.legal(v,cap));
        assert(passive.states==active.states);
    }
    (word,untouched,ask,Ghost(active),Ghost(passive))
}
}

// A worker action selects the destination side of a steal or the
// owner of a newly posted return. A scan is optional except on entry.
verus! {
spec fn routes(op:(bool,bool,CounterOp),p:Fleet,e:(Job,Action),w:nat,v:nat)->bool {
    let dst=if op.0 {w} else {v};
    let src=if op.0 {v} else {w};
    &&& charged_here(p,e.0,e.1,dst,src)
    &&& implements_effect(op.2,counter_effect(p,dst,e),e.1)
}

spec fn flags(l:crate::live::Closing,r:crate::live::Closing)->nat {
    (if l.armed() {1nat}else{0nat})+(if r.armed() {1nat}else{0nat})
}

#[verifier::spinoff_prover]
fn replay_turn(left:&mut usize,right:&mut usize,l:crate::live::Closing,r:crate::live::Closing,
        op:(bool,bool,CounterOp),Ghost(t):Ghost<CounterTrace>,Ghost(u):Ghost<CounterTrace>,
        Ghost(e):Ghost<(Job,Action)>,Ghost(w):Ghost<nat>,Ghost(v):Ghost<nat>,Ghost(cap):Ghost<nat>)
        ->(out:(crate::live::Closing,crate::live::Closing,bool,Ghost<CounterTrace>,Ghost<CounterTrace>))
    requires paired_counts(t,u,w,v,cap),allowed(t.end(),cap,e.0,e.1),routes(op,t.end(),e,w,v),
        *old(left)==t.count().0,*old(right)==u.count().0,
        l.holds(t.count().1),r.holds(u.count().1),
    ensures paired_counts(out.3@,out.4@,w,v,cap),
        out.3@.events==t.events.push(e),out.3@.end()==evolve(t.end(),e.0,e.1),
        out.3@.states==t.states.push(evolve(t.end(),e.0,e.1)),
        out.0.holds(out.3@.count().1),out.3@.count().0==*final(left),
        out.1.holds(out.4@.count().1),out.4@.count().0==*final(right),
        flags(out.0,out.1)+(if out.2 {1nat}else{0nat})==flags(l,r),
{
    if op.0 {
        replay_pair(left,right,l,r,op.2,op.1,Ghost(t),Ghost(u),Ghost(e.0),Ghost(e.1),
            Ghost(w),Ghost(v),Ghost(cap))
    } else {
        let (b,a,signal,next,other)=replay_pair(right,left,r,l,op.2,op.1,
            Ghost(u),Ghost(t),Ghost(e.0),Ghost(e.1),Ghost(v),Ghost(w),Ghost(cap));
        (a,b,signal,other,next)
    }
}
}

// Between two re-arms, a return consumes at most one token per lane.
// Each prefix tracks both physical live counts and pending words, even
// when the destination of the next transfer reverses direction.
verus! {
spec fn routed(steps:Seq<(bool,bool,CounterOp)>,states:Seq<Fleet>,events:Seq<(Job,Action)>,
        w:nat,v:nat,cap:nat)->bool {
    &&& states.len()==events.len()+1 && events.len()==steps.len() && follows(states,events,cap)
    &&& forall|i:int|0<=i<events.len() ==> routes(#[trigger] steps[i],states[i],events[i],w,v)
}

#[verifier::spinoff_prover]
fn replay_fleet(left:&mut usize,right:&mut usize,l:crate::live::Closing,r:crate::live::Closing,
        steps:Vec<(bool,bool,CounterOp)>,Ghost(t):Ghost<CounterTrace>,Ghost(u):Ghost<CounterTrace>,
        Ghost(states):Ghost<Seq<Fleet>>,Ghost(events):Ghost<Seq<(Job,Action)>>,
        Ghost(w):Ghost<nat>,Ghost(v):Ghost<nat>,Ghost(cap):Ghost<nat>)
        ->(out:(crate::live::Closing,crate::live::Closing,usize,Ghost<CounterTrace>,Ghost<CounterTrace>))
    requires paired_counts(t,u,w,v,cap),routed(steps@,states,events,w,v,cap),states[0]==t.end(),
        *old(left)==t.count().0,*old(right)==u.count().0,
        l.holds(t.count().1),r.holds(u.count().1),
    ensures paired_counts(out.3@,out.4@,w,v,cap),
        out.3@.events==t.events+events,out.3@.end()==states.last(),
        out.0.holds(out.3@.count().1),out.3@.count().0==*final(left),
        out.1.holds(out.4@.count().1),out.4@.count().0==*final(right),
        flags(out.0,out.1)+out.2==flags(l,r),out.2<=2,
{
    let ghost initial=flags(l,r);
    assert(initial<=2);
    assert(t.events + events.take(0) =~= t.events);
    let mut i=0usize;
    let mut signals=0usize;
    let mut p=l;
    let mut q=r;
    let ghost mut a=t;
    let ghost mut b=u;
    while i<steps.len()
        invariant
            i<=steps.len(),initial<=2,routed(steps@,states,events,w,v,cap),
            paired_counts(a,b,w,v,cap),a.events==t.events+events.take(i as int),
            a.end()==states[i as int],
            *left==a.count().0,*right==b.count().0,
            p.holds(a.count().1),q.holds(b.count().1),
            signals+flags(p,q)==initial,
        decreases steps.len()-i,
    {
        let item=&steps[i];
        let op=(item.0,item.1,CounterOp{offer:item.2.offer,receive:item.2.receive,
            send:item.2.send,post:item.2.post});
        let ghost e=events[i as int];
        proof {
            existing_event(states,events,cap,i as int);
            assert(op==steps@[i as int]);
            assert(routes(op,a.end(),e,w,v));
        }
        let (next,other,asked,Ghost(x),Ghost(y))=replay_turn(left,right,p,q,op,
            Ghost(a),Ghost(b),Ghost(e),Ghost(w),Ghost(v),Ghost(cap));
        if asked {signals+=1;}
        p=next;
        q=other;
        proof {
            assert(events.take(i+1) =~= events.take(i as int).push(e));
            assert(x.events =~= t.events+events.take(i+1));
            a=x;
            b=y;
        }
        i+=1;
    }
    assert(events.take(i as int) =~= events);
    (p,q,signals,Ghost(a),Ghost(b))
}
}

// Every allowed event on the original pair has an implementation
// independent of the caller's choice of intermediate drain points.
verus! {
#[verifier::spinoff_prover]
proof fn same_worker_keys(p:Fleet,cap:nat,j:Job,a:Action)
    requires consistent(p,cap),allowed(p,cap,j,a),
    ensures evolve(p,j,a).workers.dom()==p.workers.dom(),
{
    if p.jobs.contains_key(j) {
        assert(p.workers.contains_key(p.jobs[j].owner));
    }
    assert(evolve(p,j,a).workers.dom() =~= p.workers.dom());
}

#[verifier::spinoff_prover]
proof fn domain_at(states:Seq<Fleet>,events:Seq<(Job,Action)>,cap:nat,k:nat)
    requires states.len()==events.len()+1,follows(states,events,cap),consistent(states[0],cap),
        k<=events.len(),
    ensures states[k as int].workers.dom()==states[0].workers.dom(),
        consistent(states[k as int],cap),
    decreases k,
{
    if k>0 {
        let i=k-1;
        domain_at(states,events,cap,i as nat);
        existing_event(states,events,cap,i);
        same_worker_keys(states[i],cap,events[i].0,events[i].1);
        preserve(states[i],cap,events[i].0,events[i].1);
    }
}

spec fn cut_op(p:Fleet,e:(Job,Action),w:nat,scan:bool)->(bool,bool,CounterOp) {
    let owner=p.jobs[e.0].owner;
    let active=match e.1 {
        Action::Admit=>e.0.home,
        Action::Install(d)=>d,
        Action::Stop(d)=>d,
        _=>owner,
    };
    let moved=match e.1 {Action::Install(d)=>d!=owner,_=>false};
    (active==w,scan,CounterOp{offer:e.1 is Admit,receive:moved,send:false,post:e.1 is Release})
}

#[verifier::spinoff_prover]
proof fn cut_routes(p:Fleet,cap:nat,e:(Job,Action),w:nat,v:nat,scan:bool)
    requires w!=v,p.workers.dom()==Set::<nat>::empty().insert(w).insert(v),
        consistent(p,cap),allowed(p,cap,e.0,e.1),
    ensures routes(cut_op(p,e,w,scan),p,e,w,v),
{
    if p.jobs.contains_key(e.0) {
        assert(p.workers.contains_key(p.jobs[e.0].owner));
        assert(p.jobs[e.0].owner==w || p.jobs[e.0].owner==v);
    }
    match e.1 {
        Action::Install(d)=>{assert(d==w || d==v);}
        Action::Admit=>{assert(e.0.home==w || e.0.home==v);}
        _=>{}
    }
}
}

verus! {
spec fn cut_ops(states:Seq<Fleet>,events:Seq<(Job,Action)>,w:nat,scans:Seq<bool>)
        ->Seq<(bool,bool,CounterOp)> {
    Seq::new(events.len(),|i:int|cut_op(states[i],events[i],w,scans[i]))
}

#[verifier::spinoff_prover]
proof fn route_pair(states:Seq<Fleet>,events:Seq<(Job,Action)>,w:nat,v:nat,cap:nat,scans:Seq<bool>)
    requires w!=v,scans.len()==events.len(),states.len()==events.len()+1,
        states[0].workers.dom()==Set::<nat>::empty().insert(w).insert(v),
        consistent(states[0],cap),follows(states,events,cap),
    ensures routed(cut_ops(states,events,w,scans),states,events,w,v,cap),
{
    let steps=cut_ops(states,events,w,scans);
    assert forall|i:int|0<=i<events.len() implies
        routes(#[trigger] steps[i],states[i],events[i],w,v) by {
        domain_at(states,events,cap,i as nat);
        existing_event(states,events,cap,i);
        cut_routes(states[i],cap,events[i],w,v,scans[i]);
        assert(steps[i]==cut_op(states[i],events[i],w,scans[i]));
    }
}
}

// All workers observe the same abstract cut. Only the two worker
// locks participating in the action need to return physical evidence.
verus! {
struct Ledger {
    states:Seq<Fleet>,
    events:Seq<(Job,Action)>,
    lanes:Map<nat,CounterTrace>,
}

impl Ledger {
    spec fn end(self)->Fleet { self.states.last() }

    spec fn synced(self,id:nat,cap:nat)->bool {
        &&& self.lanes[id].states==self.states
        &&& self.lanes[id].events==self.events
        &&& self.lanes[id].legal(id,cap)
    }

    spec fn valid(self,cap:nat)->bool {
        &&& self.states.len()==self.events.len()+1
        &&& consistent(self.end(),cap)
        &&& self.lanes.dom()==self.end().workers.dom()
        &&& forall|id:nat| #[trigger] self.lanes.contains_key(id) ==> self.synced(id,cap)
    }

    spec fn apply(self,e:(Job,Action),w:nat,v:nat,x:CounterTrace,y:CounterTrace)->Self {
        Ledger {
            states:self.states.push(evolve(self.end(),e.0,e.1)),
            events:self.events.push(e),
            lanes:Map::new(self.lanes.dom(),|id:nat|
                if id==w {x} else if id==v {y} else {
                    let t=self.lanes[id];
                    t.append(e.0,e.1,t.count(),0)
                }),
        }
    }
}

#[verifier::spinoff_prover]
proof fn quiet_lane(t:CounterTrace,id:nat,cap:nat,e:(Job,Action),w:nat,v:nat)
    requires t.legal(id,cap),id!=w,id!=v,allowed(t.end(),cap,e.0,e.1),
        charged_here(t.end(),e.0,e.1,w,v),
    ensures t.append(e.0,e.1,t.count(),0).legal(id,cap),
        t.append(e.0,e.1,t.count(),0).count()==t.count(),
{
    assert(counter_effect(t.end(),id,e)==(0int,0int));
    extend_counters(t.states,t.events,cap,id,t.counts,t.drains,e.0,e.1,t.count(),0);
}
}

verus! {
#[verifier::spinoff_prover]
proof fn apply_pair(book:Ledger,e:(Job,Action),w:nat,v:nat,x:CounterTrace,y:CounterTrace,cap:nat)
    requires book.valid(cap),book.lanes.contains_key(w),book.lanes.contains_key(v),
        allowed(book.end(),cap,e.0,e.1),charged_here(book.end(),e.0,e.1,w,v),
        paired_counts(x,y,w,v,cap),
        x.states==book.states.push(evolve(book.end(),e.0,e.1)),
        x.events==book.events.push(e),
    ensures book.apply(e,w,v,x,y).valid(cap),
        book.apply(e,w,v,x,y).lanes[w]==x,book.apply(e,w,v,x,y).lanes[v]==y,
        forall|id:nat| book.lanes.contains_key(id) && id!=w && id!=v ==>
            (#[trigger] book.apply(e,w,v,x,y).lanes[id]).count()==book.lanes[id].count(),
{
    let next=book.apply(e,w,v,x,y);
    preserve(book.end(),cap,e.0,e.1);
    same_worker_keys(book.end(),cap,e.0,e.1);
    assert(next.end()==evolve(book.end(),e.0,e.1));
    assert forall|id:nat| #[trigger] next.lanes.contains_key(id) implies next.synced(id,cap) by {
        assert(book.lanes.contains_key(id));
        if id!=w && id!=v {
            assert(book.synced(id,cap));
            quiet_lane(book.lanes[id],id,cap,e,w,v);
        }
    }
    assert forall|id:nat| book.lanes.contains_key(id) && id!=w && id!=v implies
        (#[trigger] next.lanes[id]).count()==book.lanes[id].count() by {
        assert(next.lanes.contains_key(id));
    }
}
}

verus! {
#[verifier::spinoff_prover]
fn step_ledger(active:&mut usize,peer:&mut usize,l:crate::live::Closing,r:crate::live::Closing,
        op:CounterOp,scan:bool,Ghost(book):Ghost<Ledger>,Ghost(e):Ghost<(Job,Action)>,
        Ghost(w):Ghost<nat>,Ghost(v):Ghost<nat>,Ghost(cap):Ghost<nat>)
        ->(out:(crate::live::Closing,crate::live::Closing,bool,Ghost<Ledger>))
    requires book.valid(cap),w!=v,book.lanes.contains_key(w),book.lanes.contains_key(v),
        allowed(book.end(),cap,e.0,e.1),charged_here(book.end(),e.0,e.1,w,v),
        implements_effect(op,counter_effect(book.end(),w,e),e.1),
        *old(active)==book.lanes[w].count().0,*old(peer)==book.lanes[v].count().0,
        l.holds(book.lanes[w].count().1),r.holds(book.lanes[v].count().1),
    ensures out.3@.valid(cap),out.3@.states==book.states.push(evolve(book.end(),e.0,e.1)),
        out.3@.events==book.events.push(e),out.3@.lanes.dom()==book.lanes.dom(),
        out.0.holds(out.3@.lanes[w].count().1),out.3@.lanes[w].count().0==*final(active),
        out.1.holds(out.3@.lanes[v].count().1),out.3@.lanes[v].count().0==*final(peer),
        out.1==r,out.2==(op.post && l.armed()),out.0.armed()==(!op.post && l.armed()),
        forall|id:nat| book.lanes.contains_key(id) && id!=w && id!=v ==>
            (#[trigger] out.3@.lanes[id]).count()==book.lanes[id].count(),
{
    assert(book.synced(w,cap) && book.synced(v,cap));
    let (a,b,signal,Ghost(x),Ghost(y))=replay_pair(active,peer,l,r,op,scan,
        Ghost(book.lanes[w]),Ghost(book.lanes[v]),Ghost(e.0),Ghost(e.1),Ghost(w),Ghost(v),Ghost(cap));
    proof {apply_pair(book,e,w,v,x,y,cap);}
    (a,b,signal,Ghost(book.apply(e,w,v,x,y)))
}
}

verus! {
spec fn idle_fleet(workers:Set<nat>)->Fleet {
    Fleet{
        workers:Map::new(workers,|k:nat|Inbox{
            worker:k,closed:false,live:0,held:Set::empty(),queued:Set::empty()}),
        jobs:Map::empty(),
    }
}

spec fn first_book(workers:Set<nat>)->Ledger {
    let start=seq![idle_fleet(workers)];
    let events=Seq::<(Job,Action)>::empty();
    Ledger {
        states:start,events,
        lanes:Map::new(workers,|id:nat|CounterTrace{
            states:start,events,counts:seq![(0usize,0usize)],drains:Seq::empty()}),
    }
}

#[verifier::spinoff_prover]
proof fn open_book(workers:Set<nat>,cap:nat)
    requires 0<cap<=usize::MAX,
    ensures first_book(workers).valid(cap),
        first_book(workers).lanes.dom()==workers,
        forall|id:nat| workers.contains(id) ==>
            (#[trigger] first_book(workers).lanes[id]).count()==(0usize,0usize),
{
    initial(workers,cap);
    let book=first_book(workers);
    assert(consistent(book.end(),cap));
    assert forall|id:nat| #[trigger] book.lanes.contains_key(id) implies book.synced(id,cap) by {
        assert(book.end().workers.contains_key(id));
        assert(book.lanes[id].legal(id,cap));
    }
}

#[verifier::spinoff_prover]
proof fn balanced_at(book:Ledger,id:nat,cap:nat)
    requires book.valid(cap),book.lanes.contains_key(id),
    ensures counters_fit(book.end(),id,cap,book.lanes[id].count()),
{
    let t=book.lanes[id];
    assert(book.synced(id,cap));
    counter_prefix(t.states,t.events,cap,id,t.counts,t.drains,t.events.len());
    assert(t.end()==t.states[t.events.len() as int] && t.count()==t.counts[t.events.len() as int]);
}
}

// A fixed vector keeps the physical pending permissions. An exclusive
// pair borrow takes the words out temporarily and restores both before
// exposing the next cut.
verus! {
struct PhysicalCount {
    live:usize,
    pending:crate::live::Closing,
}

spec fn matches_lane(slot:Option<PhysicalCount>,count:(usize,usize))->bool {
    slot.is_some() && slot.unwrap().live==count.0 && slot.unwrap().pending.holds(count.1)
}

spec fn indexed(slots:Seq<Option<PhysicalCount>>,book:Ledger,cap:nat)->bool {
    &&& book.valid(cap)
    &&& forall|id:nat| #[trigger] book.lanes.contains_key(id)==(id<slots.len())
    &&& forall|i:int| 0<=i<slots.len() ==>
        matches_lane(#[trigger] slots[i],book.lanes[i as nat].count())
}

fn unseat(slots:&mut Vec<Option<PhysicalCount>>,id:usize)->(out:PhysicalCount)
    requires id<old(slots).len(),old(slots)@[id as int].is_some(),
    ensures out==old(slots)@[id as int].unwrap(),
        final(slots)@==old(slots)@.update(id as int,None),
{
    slots[id].take().unwrap()
}

#[verifier::spinoff_prover]
fn run_lanes(slots:&mut Vec<Option<PhysicalCount>>,dst:usize,src:usize,op:CounterOp,scan:bool,
        Ghost(book):Ghost<Ledger>,Ghost(e):Ghost<(Job,Action)>,Ghost(cap):Ghost<nat>)
        ->(out:(bool,Ghost<Ledger>))
    requires indexed(old(slots)@,book,cap),dst!=src,dst<old(slots).len(),src<old(slots).len(),
        allowed(book.end(),cap,e.0,e.1),charged_here(book.end(),e.0,e.1,dst as nat,src as nat),
        implements_effect(op,counter_effect(book.end(),dst as nat,e),e.1),
    ensures indexed(final(slots)@,out.1@,cap),final(slots).len()==old(slots).len(),
        out.1@.states==book.states.push(evolve(book.end(),e.0,e.1)),
        out.1@.events==book.events.push(e),
        out.0==(op.post && old(slots)@[dst as int].unwrap().pending.armed()),
        forall|id:int|0<=id<old(slots).len() ==> #[trigger] gates(final(slots)@)[id]==(
            gates(old(slots)@)[id] && !(op.post && dst==id)),
        forall|i:int| 0<=i<old(slots).len() && i!=dst && i!=src ==>
            #[trigger] final(slots)@[i]==old(slots)@[i],
{
    let ghost before=slots@;
    assert(book.lanes.contains_key(dst as nat) && book.lanes.contains_key(src as nat));
    let a=unseat(slots,dst);
    let b=unseat(slots,src);
    let mut live=a.live;
    let mut peer=b.live;
    let (left,right,signal,Ghost(next))=step_ledger(&mut live,&mut peer,a.pending,b.pending,
        op,scan,Ghost(book),Ghost(e),Ghost(dst as nat),Ghost(src as nat),Ghost(cap));
    slots[dst]=Some(PhysicalCount{live,pending:left});
    slots[src]=Some(PhysicalCount{live:peer,pending:right});
    proof {
        assert forall|id:nat| #[trigger] next.lanes.contains_key(id)==(id<slots.len()) by {
            assert(book.lanes.contains_key(id)==(id<before.len()));
        }
        assert forall|i:int| 0<=i<slots.len() implies
            matches_lane(#[trigger] slots@[i],next.lanes[i as nat].count()) by {
            if i!=src && i!=dst {
                assert(book.lanes.contains_key(i as nat));
                assert(next.lanes[i as nat].count()==book.lanes[i as nat].count());
                assert(slots@[i]==before[i]);
            }
        }
    }
    assert forall|id:int|0<=id<before.len() implies #[trigger] gates(slots@)[id]==(
        gates(before)[id] && !(op.post && dst==id)) by {
        if id!=src && id!=dst {assert(slots@[id]==before[id]);}
    }
    (signal,Ghost(next))
}
}

verus! {
spec fn lane_ids(n:nat)->Set<nat>
    decreases n,
{
    if n==0 {Set::empty()} else {lane_ids((n-1) as nat).insert((n-1) as nat)}
}

proof fn id_range(n:nat)
    ensures forall|id:nat| #[trigger] lane_ids(n).contains(id)==(id<n),
    decreases n,
{
    if n>0 {
        let last=(n-1) as nat;
        id_range(last);
        assert forall|id:nat| #[trigger] lane_ids(n).contains(id)==(id<n) by {
            assert(lane_ids(last).contains(id)==(id<last));
        }
    }
}

#[verifier::spinoff_prover]
fn start_lanes(armed:&Vec<bool>,Ghost(cap):Ghost<nat>)->(out:Vec<Option<PhysicalCount>>)
    requires 0<cap<=usize::MAX,
    ensures indexed(out@,first_book(lane_ids(armed.len() as nat)),cap),out.len()==armed.len(),
        forall|i:int|0<=i<out.len() ==>
            (#[trigger] out@[i]).unwrap().pending.armed()==armed@[i],
{
    let mut slots=Vec::<Option<PhysicalCount>>::new();
    while slots.len()<armed.len()
        invariant slots.len()<=armed.len(),
            forall|i:int|0<=i<slots.len() ==> (
                matches_lane(#[trigger] slots@[i],(0usize,0usize)) &&
                slots@[i].unwrap().pending.armed()==armed@[i]),
        decreases armed.len()-slots.len(),
    {
        let pending=crate::live::Closing::window(0,armed[slots.len()]);
        slots.push(Some(PhysicalCount{live:0,pending}));
    }
    proof {
        let ids=lane_ids(armed.len() as nat);
        let book=first_book(ids);
        id_range(armed.len() as nat);
        open_book(ids,cap);
        assert forall|id:nat| #[trigger] book.lanes.contains_key(id)==(id<slots.len()) by {
            assert(ids.contains(id)==(id<slots.len()));
        }
        assert forall|i:int|0<=i<slots.len() implies
            matches_lane(#[trigger] slots@[i],book.lanes[i as nat].count()) by {
            assert(ids.contains(i as nat));
            assert(book.lanes[i as nat].count()==(0usize,0usize));
        }
    }
    slots
}
}

verus! {
struct LaneRun {
    dst:usize,
    src:usize,
    scan:bool,
    op:CounterOp,
}

spec fn edit_ready(run:LaneRun,p:Fleet,e:(Job,Action),n:nat)->bool {
    &&& run.dst<n && run.src<n && run.dst!=run.src
    &&& charged_here(p,e.0,e.1,run.dst as nat,run.src as nat)
    &&& implements_effect(run.op,counter_effect(p,run.dst as nat,e),e.1)
}

spec fn edits_ready(steps:Seq<LaneRun>,states:Seq<Fleet>,events:Seq<(Job,Action)>,n:nat,cap:nat)->bool {
    &&& states.len()==events.len()+1 && steps.len()==events.len() && follows(states,events,cap)
    &&& forall|i:int|0<=i<events.len() ==> edit_ready(#[trigger] steps[i],states[i],events[i],n)
}

#[verifier::spinoff_prover]
fn run_order(slots:&mut Vec<Option<PhysicalCount>>,steps:&Vec<LaneRun>,
        Ghost(book):Ghost<Ledger>,Ghost(states):Ghost<Seq<Fleet>>,
        Ghost(events):Ghost<Seq<(Job,Action)>>,Ghost(cap):Ghost<nat>)
        ->(out:(Vec<bool>,Ghost<Ledger>))
    requires indexed(old(slots)@,book,cap),states[0]==book.end(),
        edits_ready(steps@,states,events,old(slots).len() as nat,cap),
    ensures indexed(final(slots)@,out.1@,cap),final(slots).len()==old(slots).len(),
        out.1@.events==book.events+events,out.1@.end()==states.last(),out.0.len()==steps.len(),
        gate_history(gates(old(slots)@),steps@,out.0@,gates(final(slots)@)),
        forall|i:int|0<=i<out.0.len() && #[trigger] out.0@[i] ==> events[i].1 is Release,
{
    let mut signals=Vec::<bool>::new();
    let ghost n=slots.len() as nat;
    let ghost mut current=book;
    let ghost start=gates(slots@);
    assert(gate_history(start,steps@,signals@,gates(slots@)));
    assert(book.events+events.take(0) =~= book.events);
    while signals.len()<steps.len()
        invariant
            slots.len()==n,indexed(slots@,current,cap),edits_ready(steps@,states,events,n,cap),
            gate_history(start,steps@,signals@,gates(slots@)),
            signals.len()<=steps.len(),current.end()==states[signals.len() as int],
            current.events==book.events+events.take(signals.len() as int),
            forall|i:int|0<=i<signals.len() && #[trigger] signals@[i] ==> events[i].1 is Release,
        decreases steps.len()-signals.len(),
    {
        let k=signals.len();
        let item=&steps[k];
        let op=CounterOp{offer:item.op.offer,receive:item.op.receive,send:item.op.send,post:item.op.post};
        let ghost e=events[k as int];
        proof {
            existing_event(states,events,cap,k as int);
            assert(edit_ready(*item,current.end(),e,n));
            assert(op==item.op);
        }
        let ghost prev=gates(slots@);
        let (ask,Ghost(next))=run_lanes(slots,item.dst,item.src,op,item.scan,
            Ghost(current),Ghost(e),Ghost(cap));
        assert(ask ==> e.1 is Release);
        proof {record_gate(start,steps@,signals@,prev,gates(slots@),ask);}
        signals.push(ask);
        proof {
            assert(events.take(k+1) =~= events.take(k as int).push(e));
            assert(next.events =~= book.events+events.take(k+1));
            current=next;
        }
    }
    assert(events.take(signals.len() as int) =~= events);
    (signals,Ghost(current))
}
}

verus! {
spec fn assignment(p:Fleet,e:(Job,Action),scan:bool)->LaneRun {
    let owner=p.jobs[e.0].owner;
    let dst=match e.1 {
        Action::Admit=>e.0.home,
        Action::Install(d)=>d,
        Action::Stop(d)=>d,
        _=>owner,
    };
    let src=if (e.1 is Install) && owner!=dst {owner} else if dst==0 {1nat} else {0nat};
    LaneRun{dst:dst as usize,src:src as usize,scan,op:cut_op(p,e,dst,scan).2}
}

#[verifier::spinoff_prover]
proof fn assigned(p:Fleet,e:(Job,Action),n:nat,cap:nat,scan:bool)
    requires consistent(p,cap),allowed(p,cap,e.0,e.1),2<=n<=usize::MAX,
        p.workers.dom()==lane_ids(n),
    ensures edit_ready(assignment(p,e,scan),p,e,n),
{
    id_range(n);
    if p.jobs.contains_key(e.0) {
        assert(p.workers.contains_key(p.jobs[e.0].owner));
        assert(lane_ids(n).contains(p.jobs[e.0].owner));
        assert(p.jobs[e.0].owner<n);
    }
    match e.1 {
        Action::Install(d)=>{assert(lane_ids(n).contains(d));assert(d<n);}
        Action::Stop(d)=>{assert(lane_ids(n).contains(d));assert(d<n);}
        Action::Admit=>{assert(lane_ids(n).contains(e.0.home));assert(e.0.home<n);}
        _=>{}
    }
}

spec fn schedule_lanes(states:Seq<Fleet>,events:Seq<(Job,Action)>,scans:Seq<bool>)->Seq<LaneRun> {
    Seq::new(events.len(),|i:int|assignment(states[i],events[i],scans[i]))
}

#[verifier::spinoff_prover]
proof fn assign_history(states:Seq<Fleet>,events:Seq<(Job,Action)>,n:nat,cap:nat,scans:Seq<bool>)
    requires 2<=n<=usize::MAX,scans.len()==events.len(),states.len()==events.len()+1,
        states[0].workers.dom()==lane_ids(n),consistent(states[0],cap),follows(states,events,cap),
    ensures edits_ready(schedule_lanes(states,events,scans),states,events,n,cap),
{
    let steps=schedule_lanes(states,events,scans);
    assert forall|i:int|0<=i<events.len() implies edit_ready(#[trigger] steps[i],states[i],events[i],n) by {
        domain_at(states,events,cap,i as nat);
        existing_event(states,events,cap,i);
        assigned(states[i],events[i],n,cap,scans[i]);
        assert(steps[i]==assignment(states[i],events[i],scans[i]));
    }
}
}

verus! {
#[verifier::spinoff_prover]
fn replay_indexed(armed:&Vec<bool>,steps:&Vec<LaneRun>,
        Ghost(states):Ghost<Seq<Fleet>>,Ghost(events):Ghost<Seq<(Job,Action)>>,
        Ghost(scans):Ghost<Seq<bool>>,Ghost(cap):Ghost<nat>)
        ->(out:(Vec<Option<PhysicalCount>>,Vec<bool>,Ghost<Ledger>))
    requires 0<cap<=usize::MAX,armed.len()>=2,
        states.len()==events.len()+1,states[0]==idle_fleet(lane_ids(armed.len() as nat)),
        follows(states,events,cap),scans.len()==events.len(),steps@==schedule_lanes(states,events,scans),
    ensures out.0.len()==armed.len(),out.1.len()==events.len(),indexed(out.0@,out.2@,cap),
        out.2@.events==events,out.2@.end()==states.last(),
        gate_history(armed@,steps@,out.1@,gates(out.0@)),
        forall|i:int|0<=i<out.1.len() && #[trigger] out.1@[i] ==> events[i].1 is Release,
        forall|i:int|0<=i<out.0.len() ==> (
            (#[trigger] out.0@[i]).unwrap().live<=cap &&
            out.0@[i].unwrap().live==states.last().workers[i as nat].live+out.2@.lanes[i as nat].count().1),
{
    let mut slots=start_lanes(armed,Ghost(cap));
    let ghost n=armed.len() as nat;
    let ghost start=first_book(lane_ids(n));
    proof {
        assert(start.end()==states[0]);
        assert(gates(slots@) =~= armed@);
        assign_history(states,events,n,cap,scans);
    }
    let (signals,Ghost(book))=run_order(&mut slots,steps,Ghost(start),Ghost(states),Ghost(events),Ghost(cap));
    proof {
        assert(book.events =~= events);
        assert forall|i:int|0<=i<slots.len() implies (
            (#[trigger] slots@[i]).unwrap().live<=cap &&
            slots@[i].unwrap().live==states.last().workers[i as nat].live+book.lanes[i as nat].count().1) by {
            assert(book.lanes.contains_key(i as nat));
            balanced_at(book,i as nat,cap);
            assert(matches_lane(slots@[i],book.lanes[i as nat].count()));
        }
    }
    (slots,signals,Ghost(book))
}
}

verus! {
spec fn gates(slots:Seq<Option<PhysicalCount>>)->Seq<bool> {
    Seq::new(slots.len(),|i:int|slots[i].unwrap().pending.armed())
}

spec fn untouched_by(steps:Seq<LaneRun>,k:nat,id:int)->bool {
    forall|i:int| 0<=i<k ==> !( (#[trigger] steps[i]).op.post && steps[i].dst==id )
}

spec fn must_notify(start:Seq<bool>,steps:Seq<LaneRun>,i:int)->bool {
    let id=steps[i].dst as int;
    steps[i].op.post && start[id] && untouched_by(steps,i as nat,id)
}

spec fn gate_history(start:Seq<bool>,steps:Seq<LaneRun>,signals:Seq<bool>,now:Seq<bool>)->bool {
    &&& now.len()==start.len() && signals.len()<=steps.len()
    &&& forall|id:int|0<=id<start.len() ==> #[trigger] now[id]==(
        start[id] && untouched_by(steps,signals.len(),id))
    &&& forall|i:int|0<=i<signals.len() ==> #[trigger] signals[i]==must_notify(start,steps,i)
}

proof fn untouched_next(steps:Seq<LaneRun>,k:nat,id:int)
    requires k<steps.len(),
    ensures untouched_by(steps,k+1,id)==(untouched_by(steps,k,id) &&
        !(steps[k as int].op.post && steps[k as int].dst==id)),
{
    if untouched_by(steps,k+1,id) {
        assert(!(steps[k as int].op.post && steps[k as int].dst==id));
    }
}

#[verifier::spinoff_prover]
proof fn record_gate(start:Seq<bool>,steps:Seq<LaneRun>,signals:Seq<bool>,now:Seq<bool>,
        next:Seq<bool>,ask:bool)
    requires gate_history(start,steps,signals,now),signals.len()<steps.len(),next.len()==now.len(),
        steps[signals.len() as int].dst<now.len(),
        ask==(steps[signals.len() as int].op.post && now[steps[signals.len() as int].dst as int]),
        forall|id:int|0<=id<now.len() ==> #[trigger] next[id]==(now[id] &&
            !(steps[signals.len() as int].op.post && steps[signals.len() as int].dst==id)),
    ensures gate_history(start,steps,signals.push(ask),next),
{
    let k=signals.len();
    let updated=signals.push(ask);
    assert(ask==must_notify(start,steps,k as int));
    assert forall|id:int|0<=id<start.len() implies #[trigger] next[id]==(
            start[id] && untouched_by(steps,k+1,id)) by {
        untouched_next(steps,k,id);
    }
    assert forall|i:int|0<=i<updated.len() implies #[trigger] updated[i]==must_notify(start,steps,i) by {
        if i<k {assert(signals[i]==must_notify(start,steps,i));}
    }
}
}

// A scan is a stutter of the abstract fleet. It can change the physical
// live count and pending word while preserving the charged job count.
verus! {
spec fn scan_count(c:(usize,usize),cap:nat)->(usize,usize) {
    if c.0==cap {((c.0-c.1) as usize,0usize)} else {c}
}

#[verifier::spinoff_prover]
fn check_capacity(cell:PhysicalCount,cap:usize,Ghost(p):Ghost<Fleet>,
        Ghost(id):Ghost<nat>,Ghost(c):Ghost<(usize,usize)>)->(out:(PhysicalCount,bool))
    requires cap>0,matches_lane(Some(cell),c),counters_fit(p,id,cap as nat,c),
    ensures matches_lane(Some(out.0),scan_count(c,cap as nat)),
        counters_fit(p,id,cap as nat,scan_count(c,cap as nat)),
        out.1==(p.workers[id].live<cap),
        out.0.pending.armed()==(cell.pending.armed() || !out.1),
{
    let mut live=cell.live;
    let (pending,available)=crate::live::recheck(cell.pending,&mut live,cap,Ghost(c.1));
    (PhysicalCount{live,pending},available)
}

spec fn restart(book:Ledger,worker:nat,cap:nat)->Ledger {
    let states=seq![book.end()];
    let events=Seq::<(Job,Action)>::empty();
    Ledger{states,events,lanes:Map::new(book.lanes.dom(),|id:nat|{
        let c=book.lanes[id].count();
        let next=if id==worker {scan_count(c,cap)} else {c};
        CounterTrace{states,events,counts:seq![next],drains:Seq::empty()}
    })}
}

#[verifier::spinoff_prover]
proof fn worker_scan(book:Ledger,worker:nat,cap:nat)
    requires book.valid(cap),book.lanes.contains_key(worker),
    ensures restart(book,worker,cap).valid(cap),restart(book,worker,cap).end()==book.end(),
        restart(book,worker,cap).lanes.dom()==book.lanes.dom(),
        restart(book,worker,cap).lanes[worker].count()==scan_count(book.lanes[worker].count(),cap),
        forall|id:nat|book.lanes.contains_key(id) && id!=worker ==>
            (#[trigger] restart(book,worker,cap).lanes[id]).count()==book.lanes[id].count(),
{
    let next=restart(book,worker,cap);
    assert forall|id:nat| #[trigger] next.lanes.contains_key(id) implies next.synced(id,cap) by {
        assert(book.lanes.contains_key(id));
        balanced_at(book,id,cap);
        assert(counters_fit(book.end(),id,cap,next.lanes[id].count()));
        assert(next.lanes[id].legal(id,cap));
    }
}
}

verus! {
#[verifier::spinoff_prover]
fn recheck_lane(slots:&mut Vec<Option<PhysicalCount>>,worker:usize,cap:usize,
        Ghost(book):Ghost<Ledger>)->(out:bool)
    requires worker<old(slots).len(),indexed(old(slots)@,book,cap as nat),
    ensures indexed(final(slots)@,restart(book,worker as nat,cap as nat),cap as nat),
        final(slots).len()==old(slots).len(),out==(book.end().workers[worker as nat].live<cap),
        gates(final(slots)@)[worker as int]==(gates(old(slots)@)[worker as int] || !out),
        forall|i:int|0<=i<old(slots).len() && i!=worker ==> #[trigger] final(slots)@[i]==old(slots)@[i],
{
    let ghost before=slots@;
    let ghost w=worker as nat;
    let ghost n=cap as nat;
    proof {
        assert(book.lanes.contains_key(w));
        balanced_at(book,w,n);
        worker_scan(book,w,n);
    }
    let cell=unseat(slots,worker);
    let (new_cell,available)=check_capacity(cell,cap,Ghost(book.end()),Ghost(w),
        Ghost(book.lanes[w].count()));
    slots[worker]=Some(new_cell);
    proof {
        let next=restart(book,w,n);
        assert forall|id:nat| #[trigger] next.lanes.contains_key(id)==(id<slots.len()) by {
            assert(book.lanes.contains_key(id)==(id<before.len()));
        }
        assert forall|i:int|0<=i<slots.len() implies
            matches_lane(#[trigger] slots@[i],next.lanes[i as nat].count()) by {
            if i!=worker {
                assert(book.lanes.contains_key(i as nat));
                assert(next.lanes[i as nat].count()==book.lanes[i as nat].count());
                assert(slots@[i]==before[i]);
            }
        }
    }
    available
}
}

// Empty owner queue. The same dispatch prefix is checked for a
// closed inbox, an unavailable local slot and a stealing owner.
verus! {
#[verifier::spinoff_prover]
fn dispatch_empty<F,H>(inbox:&mut Locked<F,H>,directory:bool,waiter:H,available:bool,
        registered:crate::live::Closing,cap:usize,Ghost(n):Ghost<usize>)
        ->(out:(crate::live::Closing,bool,bool))
    requires old(inbox).queue.len()==0,n<=old(inbox).live<=cap,0<cap,registered.holds(n),
    ensures out.2==old(inbox).closed,final(inbox).closed==old(inbox).closed,
        final(inbox).queue@==old(inbox).queue@,final(inbox).movable==old(inbox).movable,
        final(inbox).work==old(inbox).work,final(inbox).refusing==old(inbox).refusing,
        final(inbox).waiter==if old(inbox).closed || old(inbox).waiter.is_some()
            {old(inbox).waiter} else {Some(waiter)},
        final(inbox).idle==(old(inbox).idle || out.1),
        if old(inbox).closed || !available || !directory {
            !out.1 && out.0==registered && final(inbox).live==old(inbox).live
        } else {
            &&& out.1==(old(inbox).live<cap || n>0)
            &&& out.0.armed()==(registered.armed() || !out.1)
            &&& out.0.holds(scan_count((old(inbox).live,n),cap as nat).1)
            &&& final(inbox).live==scan_count((old(inbox).live,n),cap as nat).0
        },
{
    let mut pending=registered;
    // EMPTY_DISPATCH
}
}

verus! {
#[verifier::spinoff_prover]
fn empty_owner<F,H>(inbox:&mut Locked<F,H>,waiter:H,pending:crate::live::Closing,cap:usize,
        Ghost(book):Ghost<Ledger>,Ghost(w):Ghost<nat>)->(out:(crate::live::Closing,bool))
    requires book.valid(cap as nat),book.lanes.contains_key(w),
        lane_represents(*old(inbox),book.end().workers[w],book.lanes[w].count().1),
        old(inbox).queue.len()==0,!old(inbox).closed,pending.holds(book.lanes[w].count().1),
    ensures ({
        let next=restart(book,w,cap as nat);
        &&& next.valid(cap as nat) && next.end()==book.end()
        &&& lane_represents(*final(inbox),next.end().workers[w],next.lanes[w].count().1)
        &&& out.0.holds(next.lanes[w].count().1)
        &&& out.1==(book.end().workers[w].live<cap)
        &&& out.1 ==> final(inbox).idle
        &&& !out.1 ==> out.0.armed() && final(inbox).live==cap && next.lanes[w].count().1==0
        &&& final(inbox).waiter==if old(inbox).waiter.is_some() {old(inbox).waiter} else {Some(waiter)}
    }),
{
    let ghost c=book.lanes[w].count();
    proof {
        balanced_at(book,w,cap as nat);
        worker_scan(book,w,cap as nat);
        assert(c.0==inbox.live);
    }
    let (after,scan,_)=dispatch_empty(inbox,true,waiter,true,pending,cap,Ghost(c.1));
    proof {
        let next=restart(book,w,cap as nat);
        balanced_at(next,w,cap as nat);
        assert(inbox.live==next.lanes[w].count().0);
    }
    (after,scan)
}
}

// An empty, saturated owner cannot lose a reservation to a thief.
// Until the first return changes its count, no admission or incoming
// steal can make a new source packet available there either.
verus! {
spec fn saturated(p:Fleet,id:nat,cap:nat)->bool {
    &&& p.workers.contains_key(id)
    &&& p.workers[id].live==cap && p.workers[id].queued.is_empty()
}

#[verifier::spinoff_prover]
proof fn saturated_edit(p:Fleet,e:(Job,Action),run:LaneRun,id:nat,cap:nat,n:nat)
    requires consistent(p,cap),saturated(p,id,cap),allowed(p,cap,e.0,e.1),edit_ready(run,p,e,n),
    ensures ({
        let next=evolve(p,e.0,e.1);
        let paid=run.dst==id && run.op.post;
        &&& paid==(next.workers[id].live<cap)
        &&& !paid ==> saturated(next,id,cap)
    }),
{
    let j=e.0;
    let a=e.1;
    let next=evolve(p,j,a);
    counter_action(p,id,cap,j,a);
    match a {
        Action::Install(d)=>{
            if p.jobs[j].owner==id {
                assert(ties(p,id,j));
                assert(p.workers[id].queued.contains(j));
                assert(false);
            }
            assert(d!=id);
        },
        Action::Admit=>{assert(j.home!=id);}
        Action::Release=>{assert(run.dst==p.jobs[j].owner);}
        _=>{}
    }
    assert(counter_effect(p,id,e).0==0);
    assert(counter_effect(p,id,e).1==if run.dst==id && run.op.post {1int}else{0int});
}
}

verus! {
spec fn sent_before(steps:Seq<LaneRun>,signals:Seq<bool>,id:nat,k:nat)->bool {
    exists|i:int|0<=i<k && (#[trigger] signals[i]) && steps[i].dst==id
}

#[verifier::spinoff_prover]
proof fn waiting_prefix(steps:Seq<LaneRun>,states:Seq<Fleet>,events:Seq<(Job,Action)>,
        signals:Seq<bool>,start:Seq<bool>,now:Seq<bool>,cap:nat,id:nat,k:nat)
    requires edits_ready(steps,states,events,start.len(),cap),consistent(states[0],cap),
        saturated(states[0],id,cap),id<start.len(),start[id as int],
        gate_history(start,steps,signals,now),k<=signals.len(),
        !sent_before(steps,signals,id,k),
    ensures saturated(states[k as int],id,cap),untouched_by(steps,k,id as int),
    decreases k,
{
    if k>0 {
        let i=k-1;
        if sent_before(steps,signals,id,i as nat) {
            let j=choose|j:int|0<=j<i && (#[trigger] signals[j]) && steps[j].dst==id;
            assert(sent_before(steps,signals,id,k));
        }
        waiting_prefix(steps,states,events,signals,start,now,cap,id,i as nat);
        domain_at(states,events,cap,i as nat);
        existing_event(states,events,cap,i);
        saturated_edit(states[i],events[i],steps[i],id,cap,start.len());
        if steps[i].dst==id && steps[i].op.post {
            assert(must_notify(start,steps,i));
            assert(signals[i]);
            assert(sent_before(steps,signals,id,k));
        }
        untouched_next(steps,i as nat,id as int);
    }
}
}

verus! {
#[verifier::spinoff_prover]
fn register_empty<F,H>(inbox:&mut Locked<F,H>,waiter:H,slots:&mut Vec<Option<PhysicalCount>>,
        worker:usize,cap:usize,Ghost(book):Ghost<Ledger>)->(scan:bool)
    requires worker<old(slots).len(),indexed(old(slots)@,book,cap as nat),
        lane_represents(*old(inbox),book.end().workers[worker as nat],
            book.lanes[worker as nat].count().1),
        old(inbox).queue.len()==0,!old(inbox).closed,
    ensures indexed(final(slots)@,restart(book,worker as nat,cap as nat),cap as nat),
        final(slots).len()==old(slots).len(),scan==(book.end().workers[worker as nat].live<cap),
        final(inbox).waiter==if old(inbox).waiter.is_some() {old(inbox).waiter} else {Some(waiter)},
        scan ==> final(inbox).idle,
        !scan ==> gates(final(slots)@)[worker as int] && saturated(book.end(),worker as nat,cap as nat),
{
    let ghost before=slots@;
    let ghost w=worker as nat;
    let ghost n=cap as nat;
    proof {
        assert(book.lanes.contains_key(w));
        balanced_at(book,w,n);
        worker_scan(book,w,n);
        let ids=queue_ids(book.end().workers[w].worker,inbox.queue@);
        assert(ids =~= Seq::<Job>::empty());
        assert(book.end().workers[w].queued.is_empty());
        assert(inbox.live==before[worker as int].unwrap().live);
    }
    let cell=unseat(slots,worker);
    let (pending,scan)=empty_owner(inbox,waiter,cell.pending,cap,Ghost(book),Ghost(w));
    slots[worker]=Some(PhysicalCount{live:inbox.live,pending});
    proof {
        let next=restart(book,w,n);
        balanced_at(next,w,n);
        assert(next.lanes[w].count().0==inbox.live);
        assert forall|id:nat| #[trigger] next.lanes.contains_key(id)==(id<slots.len()) by {
            assert(book.lanes.contains_key(id)==(id<before.len()));
        }
        assert forall|i:int|0<=i<slots.len() implies
            matches_lane(#[trigger] slots@[i],next.lanes[i as nat].count()) by {
            if i!=worker {
                assert(book.lanes.contains_key(i as nat));
                assert(next.lanes[i as nat].count()==book.lanes[i as nat].count());
                assert(slots@[i]==before[i]);
            }
        }
    }
    scan
}
}

verus! {
spec fn owns_signal(states:Seq<Fleet>,events:Seq<(Job,Action)>,signals:Seq<bool>,id:nat,i:int)->bool {
    0<=i<signals.len() && signals[i] && (events[i].1 is Release) &&
        states[i].jobs[events[i].0].owner==id
}

#[verifier::spinoff_prover]
proof fn exact_delivery(steps:Seq<LaneRun>,states:Seq<Fleet>,events:Seq<(Job,Action)>,
        signals:Seq<bool>,start:Seq<bool>,now:Seq<bool>,cap:nat,id:nat,k:nat)
    requires edits_ready(steps,states,events,start.len(),cap),consistent(states[0],cap),
        saturated(states[0],id,cap),id<start.len(),start[id as int],
        gate_history(start,steps,signals,now),k<=signals.len(),states[k as int].workers[id].live<cap,
    ensures exists|i:int| i<k && #[trigger] owns_signal(states,events,signals,id,i),
        forall|i:int,j:int| #[trigger] owns_signal(states,events,signals,id,i) &&
            #[trigger] owns_signal(states,events,signals,id,j) ==> i==j,
{
    if !sent_before(steps,signals,id,k) {
        waiting_prefix(steps,states,events,signals,start,now,cap,id,k);
    }
    assert forall|i:int| 0<=i<signals.len() && #[trigger] signals[i] implies
        steps[i].op.post && (events[i].1 is Release) && states[i].jobs[events[i].0].owner==steps[i].dst by {
        assert(must_notify(start,steps,i));
        assert(edit_ready(steps[i],states[i],events[i],start.len()));
    }
    let hit=choose|i:int|0<=i<k && (#[trigger] signals[i]) && steps[i].dst==id;
    assert(owns_signal(states,events,signals,id,hit));
    assert forall|i:int,j:int| #[trigger] owns_signal(states,events,signals,id,i) &&
        #[trigger] owns_signal(states,events,signals,id,j) implies i==j by {
        assert(steps[i].dst==id && steps[j].dst==id);
        if i<j {
            assert(untouched_by(steps,j as nat,id as int));
            assert(steps[i].op.post);
        }
        if j<i {
            assert(untouched_by(steps,i as nat,id as int));
            assert(steps[j].op.post);
        }
    }
}
}

verus! {
spec fn delivered_once(states:Seq<Fleet>,events:Seq<(Job,Action)>,signals:Seq<bool>,id:nat,k:int)->bool {
    &&& exists|i:int| i<k && #[trigger] owns_signal(states,events,signals,id,i)
    &&& forall|i:int,j:int| #[trigger] owns_signal(states,events,signals,id,i) &&
            #[trigger] owns_signal(states,events,signals,id,j) ==> i==j
}

#[verifier::spinoff_prover]
fn parked_window<F,H>(mut inbox:Locked<F,H>,waiter:H,
        slots:&mut Vec<Option<PhysicalCount>>,worker:usize,cap:usize,steps:&Vec<LaneRun>,
        Ghost(book):Ghost<Ledger>,Ghost(states):Ghost<Seq<Fleet>>,
        Ghost(events):Ghost<Seq<(Job,Action)>>,Ghost(scans):Ghost<Seq<bool>>)
        ->(out:(Option<H>,Vec<bool>,Ghost<Ledger>))
    requires 2<=old(slots).len(),worker<old(slots).len(),indexed(old(slots)@,book,cap as nat),
        lane_represents(inbox,book.end().workers[worker as nat],book.lanes[worker as nat].count().1),
        inbox.queue.len()==0,!inbox.closed,book.end().workers[worker as nat].live==cap,
        states.len()==events.len()+1,states[0]==book.end(),follows(states,events,cap as nat),
        scans.len()==events.len(),steps@==schedule_lanes(states,events,scans),
    ensures indexed(final(slots)@,out.2@,cap as nat),final(slots).len()==old(slots).len(),
        out.0==if inbox.waiter.is_some() {inbox.waiter} else {Some(waiter)},
        out.2@.end()==states.last(),out.1.len()==events.len(),
        edits_ready(steps@,states,events,old(slots).len() as nat,cap as nat),
        forall|i:int|0<=i<out.1.len() && #[trigger] out.1@[i] ==> events[i].1 is Release,
        forall|k:int|0<=k<states.len() && (#[trigger] states[k]).workers[worker as nat].live<cap ==>
            delivered_once(states,events,out.1@,worker as nat,k),
{
    let ghost n=slots.len() as nat;
    let ghost w=worker as nat;
    let ghost limit=cap as nat;
    proof {
        id_range(n);
        assert(book.end().workers.dom() =~= lane_ids(n)) by {
            assert forall|id:nat| #[trigger] book.end().workers.dom().contains(id)==lane_ids(n).contains(id)
                by {assert(book.lanes.contains_key(id)==(id<n));}
        }
        assign_history(states,events,n,limit,scans);
        assert(book.lanes.contains_key(w));
        worker_scan(book,w,limit);
    }
    let scan=register_empty(&mut inbox,waiter,slots,worker,cap,Ghost(book));
    assert(!scan);
    let ghost start=gates(slots@);
    let ghost after=restart(book,w,limit);
    let (signals,next)=run_order(slots,steps,Ghost(after),Ghost(states),Ghost(events),Ghost(limit));
    proof {
        assert forall|k:int|0<=k<states.len() && (#[trigger] states[k]).workers[w].live<limit implies
            delivered_once(states,events,signals@,w,k) by {
            exact_delivery(steps@,states,events,signals@,start,gates(slots@),limit,w,k as nat);
        }
    }
    (inbox.waiter,signals,next)
}
}

verus! {
#[verifier::spinoff_prover]
fn signal_for(steps:&Vec<LaneRun>,signals:&Vec<bool>,worker:usize,
        Ghost(states):Ghost<Seq<Fleet>>,Ghost(events):Ghost<Seq<(Job,Action)>>,Ghost(k):Ghost<int>,
        Ghost(n):Ghost<nat>,Ghost(cap):Ghost<nat>)->(at:usize)
    requires signals.len()==steps.len(),edits_ready(steps@,states,events,n,cap),
        delivered_once(states,events,signals@,worker as nat,k),k<=events.len(),
        forall|i:int|0<=i<signals.len() && #[trigger] signals@[i] ==> events[i].1 is Release,
    ensures at<k,signals@[at as int],steps@[at as int].dst==worker,
        owns_signal(states,events,signals@,worker as nat,at as int),
{
    let ghost hit=choose|i:int| i<k && #[trigger] owns_signal(states,events,signals@,worker as nat,i);
    proof {
        assert(edit_ready(steps@[hit],states[hit],events[hit],n));
        assert(steps@[hit].dst==worker);
    }
    let mut i=0usize;
    while i<signals.len()
        invariant
            i<=hit<k<=signals.len(),signals@[hit],steps@[hit].dst==worker,
            signals.len()==steps.len(),edits_ready(steps@,states,events,n,cap),
            forall|j:int|0<=j<signals.len() && #[trigger] signals@[j] ==> events[j].1 is Release,
        decreases signals.len()-i,
    {
        if signals[i] && steps[i].dst==worker {
            assert(edit_ready(steps@[i as int],states[i as int],events[i as int],n));
            return i;
        }
        i+=1;
    }
    assert(false);
    0
}
}

verus! {
#[verifier::spinoff_prover]
fn wake_owner<F,H>(inbox:&mut Locked<F,H>,asked:bool)->(out:Option<H>)
    ensures out==if asked {old(inbox).waiter} else {None},
        final(inbox).waiter==if asked {None} else {old(inbox).waiter},
        final(inbox).closed==old(inbox).closed,
{
    // WAKE_OWNER
}

// Model the two locks competing for the same registration. Once
// either lock takes the waker, later attempts see the empty slot.
#[verifier::spinoff_prover]
fn shutdown_race<F,H>(inbox:&mut Locked<F,H>,asked:bool,shutdown_first:bool)
        ->(out:(Option<H>,Option<H>))
    ensures final(inbox).waiter.is_none(),final(inbox).closed,
        out==if asked && !shutdown_first {(old(inbox).waiter,None)} else {(None,old(inbox).waiter)},
{
    if shutdown_first {
        let stopped=stop_entry(inbox);
        (wake_owner(inbox,asked),stopped)
    } else {
        let credit=wake_owner(inbox,asked);
        (credit,stop_entry(inbox))
    }
}
}

verus! {
// The pending release and close are the two contenders for this
// registration. Other lane fields may have changed since dispatch.
#[verifier::spinoff_prover]
fn notify_or_stop<F,H>(inbox:&mut Locked<F,H>,shutdown_first:bool,
        steps:&Vec<LaneRun>,signals:&Vec<bool>,worker:usize,
        Ghost(states):Ghost<Seq<Fleet>>,Ghost(events):Ghost<Seq<(Job,Action)>>,Ghost(k):Ghost<int>,
        Ghost(n):Ghost<nat>,Ghost(cap):Ghost<nat>)->(out:(usize,Option<H>,Option<H>))
    requires signals.len()==steps.len(),edits_ready(steps@,states,events,n,cap),
        delivered_once(states,events,signals@,worker as nat,k),k<=events.len(),
        forall|i:int|0<=i<signals.len() && #[trigger] signals@[i] ==> events[i].1 is Release,
    ensures out.0<k,owns_signal(states,events,signals@,worker as nat,out.0 as int),
        final(inbox).closed,final(inbox).waiter.is_none(),
        if shutdown_first {out.1.is_none() && out.2==old(inbox).waiter}
        else {out.1==old(inbox).waiter && out.2.is_none()},
{
    let at=signal_for(steps,signals,worker,Ghost(states),Ghost(events),Ghost(k),Ghost(n),Ghost(cap));
    let (credit,stop)=shutdown_race(inbox,signals[at],shutdown_first);
    (at,credit,stop)
}
}

verus! {
// Splice the registration into the inbox at the two contenders' lock
// boundary. The caller supplies the other fields, which may reflect
// intervening queue edits. The registration was not taken in between.
#[verifier::spinoff_prover]
fn parked_shutdown<F,H>(inbox:Locked<F,H>,waiter:H,at_lock:&mut Locked<F,H>,shutdown_first:bool,
        slots:&mut Vec<Option<PhysicalCount>>,worker:usize,cap:usize,steps:&Vec<LaneRun>,
        Ghost(book):Ghost<Ledger>,Ghost(states):Ghost<Seq<Fleet>>,Ghost(k):Ghost<int>,
        Ghost(events):Ghost<Seq<(Job,Action)>>,Ghost(scans):Ghost<Seq<bool>>)
        ->(out:(usize,Option<H>,Option<H>,Vec<bool>,Ghost<Ledger>))
    requires 2<=old(slots).len(),worker<old(slots).len(),indexed(old(slots)@,book,cap as nat),
        lane_represents(inbox,book.end().workers[worker as nat],book.lanes[worker as nat].count().1),
        inbox.queue.len()==0,!inbox.closed,book.end().workers[worker as nat].live==cap,
        states.len()==events.len()+1,states[0]==book.end(),follows(states,events,cap as nat),
        scans.len()==events.len(),steps@==schedule_lanes(states,events,scans),
        old(at_lock).waiter.is_none(),0<=k<states.len(),states[k].workers[worker as nat].live<cap,
    ensures indexed(final(slots)@,out.4@,cap as nat),final(slots).len()==old(slots).len(),
        final(at_lock).closed,final(at_lock).waiter.is_none(),
        out.0<k,owns_signal(states,events,out.3@,worker as nat,out.0 as int),
        ({
            let registered=if inbox.waiter.is_some() {inbox.waiter} else {Some(waiter)};
            if shutdown_first {out.1.is_none() && out.2==registered}
            else {out.1==registered && out.2.is_none()}
        }),
{
    let ghost n=slots.len() as nat;
    let (registration,signals,next)=parked_window(inbox,waiter,slots,worker,cap,steps,
        Ghost(book),Ghost(states),Ghost(events),Ghost(scans));
    at_lock.waiter=registration;
    let (index,credit,stop)=notify_or_stop(at_lock,shutdown_first,steps,&signals,worker,
        Ghost(states),Ghost(events),Ghost(k),Ghost(n),Ghost(cap as nat));
    (index,credit,stop,signals,next)
}
}

// Selection after a successful admission or a peer directory clear.
// The lock and callback cut is represented by returning the selected
// value and whether the peer search has to stop.
verus! {
enum TakeLock {
    Released(bool),
    Accepted,
    Peer(bool),
    Closed,
}

spec fn effective(action:TakeLock)->bool {
    match action {
        TakeLock::Released(asked)=>asked,
        TakeLock::Peer(cleared)=>cleared,
        _=>true,
    }
}

#[verifier::spinoff_prover]
fn choose_waiter<F,H>(inbox:&mut Locked<F,H>,action:&TakeLock)->(out:(Option<H>,bool))
    ensures out.0==if effective(*action) {old(inbox).waiter} else {None},
        final(inbox).waiter==if effective(*action) {None} else {old(inbox).waiter},
        out.1==(*action==TakeLock::Peer(true) && old(inbox).waiter.is_some()),
        final(inbox).closed==(old(inbox).closed || (*action is Closed)),
{
    match action {
        TakeLock::Released(asked)=>(wake_owner(inbox,*asked),false),
        TakeLock::Closed=>(stop_entry(inbox),false),
        TakeLock::Accepted=>{
            // WAKE_OFFER
        },
        TakeLock::Peer(value)=>{
            let cleared=*value;
            // WAKE_PEER
        },
    }
}
}

verus! {
spec fn first_lock(order:Seq<TakeLock>,i:int)->bool {
    &&& 0<=i<order.len() && effective(order[i])
    &&& forall|j:int|0<=j<i ==> !effective(#[trigger] order[j])
}

#[verifier::spinoff_prover]
fn arbitrate<F,H>(inbox:&mut Locked<F,H>,order:&Vec<TakeLock>,Ghost(due):Ghost<int>)
        ->(out:(usize,H,bool))
    requires old(inbox).waiter.is_some(),0<=due<order.len(),order@[due]==TakeLock::Released(true),
    ensures final(inbox).waiter.is_none(),Some(out.1)==old(inbox).waiter,out.0<=due,
        first_lock(order@,out.0 as int),out.2==(order@[out.0 as int]==TakeLock::Peer(true)),
{
    let mut chosen=None::<(usize,H,bool)>;
    let mut i=0usize;
    while i<order.len()
        invariant i<=order.len(),0<=due<order.len(),order@[due]==TakeLock::Released(true),
            old(inbox).waiter.is_some(),
            match chosen {
                None=>inbox.waiter==old(inbox).waiter && i<=due &&
                    forall|j:int|0<=j<i ==> !effective(#[trigger] order@[j]),
                Some((index,listener,stop))=>inbox.waiter.is_none() && index<i && index<=due &&
                    first_lock(order@,index as int) && Some(listener)==old(inbox).waiter &&
                    stop==(order@[index as int]==TakeLock::Peer(true)),
            },
        decreases order.len()-i,
    {
        let (selected,stop)=choose_waiter(inbox,&order[i]);
        if let Some(listener)=selected {
            assert(chosen.is_none());
            assert(first_lock(order@,i as int));
            chosen=Some((i,listener,stop));
        } else if chosen.is_none() {
            assert(!effective(order@[i as int]));
            assert(i<due);
            assert forall|j:int|0<=j<i+1 implies !effective(#[trigger] order@[j]) by {
                if j<i {assert(!effective(order@[j]));}
            }
        }
        i+=1;
    }
    chosen.unwrap()
}
}

verus! {
#[verifier::spinoff_prover]
fn take_until_credit<F,H>(inbox:&mut Locked<F,H>,prior:Vec<TakeLock>,
        steps:&Vec<LaneRun>,signals:&Vec<bool>,worker:usize,
        Ghost(states):Ghost<Seq<Fleet>>,Ghost(events):Ghost<Seq<(Job,Action)>>,Ghost(k):Ghost<int>,
        Ghost(n):Ghost<nat>,Ghost(cap):Ghost<nat>)->(out:(usize,usize,H,bool))
    requires signals.len()==steps.len(),edits_ready(steps@,states,events,n,cap),
        delivered_once(states,events,signals@,worker as nat,k),k<=events.len(),
        forall|i:int|0<=i<signals.len() && #[trigger] signals@[i] ==> events[i].1 is Release,
        prior.len() < usize::MAX,old(inbox).waiter.is_some(),
    ensures out.0<k,owns_signal(states,events,signals@,worker as nat,out.0 as int),
        final(inbox).waiter.is_none(),Some(out.2)==old(inbox).waiter,out.1<=prior.len(),
        first_lock(prior@.push(TakeLock::Released(true)),out.1 as int),
        out.3==(out.1<prior.len() && prior@[out.1 as int]==TakeLock::Peer(true)),
{
    let hit=signal_for(steps,signals,worker,Ghost(states),Ghost(events),Ghost(k),Ghost(n),Ghost(cap));
    let mut attempts=prior;
    let due=attempts.len();
    attempts.push(TakeLock::Released(signals[hit]));
    let (index,observer,stop)=arbitrate(inbox,&attempts,Ghost(due as int));
    assert(index<=due);
    if index==due {assert(!stop);}
    (hit,index,observer,stop)
}
}
verus! {
// From the actual empty registration through every competing waiter
// selection up to the return lock. Each projected selection preserves
// the registration or moves it to the first successful observer.
#[verifier::spinoff_prover]
fn parked_contention<F,H>(inbox:Locked<F,H>,waiter:H,at_lock:&mut Locked<F,H>,prior:Vec<TakeLock>,
        slots:&mut Vec<Option<PhysicalCount>>,worker:usize,cap:usize,steps:&Vec<LaneRun>,
        Ghost(book):Ghost<Ledger>,Ghost(states):Ghost<Seq<Fleet>>,Ghost(k):Ghost<int>,
        Ghost(events):Ghost<Seq<(Job,Action)>>,Ghost(scans):Ghost<Seq<bool>>)
        ->(out:(usize,usize,H,bool,Vec<bool>,Ghost<Ledger>))
    requires 2<=old(slots).len(),worker<old(slots).len(),indexed(old(slots)@,book,cap as nat),
        lane_represents(inbox,book.end().workers[worker as nat],book.lanes[worker as nat].count().1),
        inbox.queue.len()==0,!inbox.closed,book.end().workers[worker as nat].live==cap,
        states.len()==events.len()+1,states[0]==book.end(),follows(states,events,cap as nat),
        scans.len()==events.len(),steps@==schedule_lanes(states,events,scans),
        old(at_lock).waiter.is_none(),prior.len() < usize::MAX,0<=k<states.len(),states[k].workers[worker as nat].live<cap,
    ensures indexed(final(slots)@,out.5@,cap as nat),final(slots).len()==old(slots).len(),
        final(at_lock).waiter.is_none(),
        out.0<k,owns_signal(states,events,out.4@,worker as nat,out.0 as int),
        Some(out.2)==if inbox.waiter.is_some() {inbox.waiter} else {Some(waiter)},
        out.1<=prior.len(),first_lock(prior@.push(TakeLock::Released(true)),out.1 as int),
        out.3==(out.1<prior.len() && prior@[out.1 as int]==TakeLock::Peer(true)),
{
    let ghost n=slots.len() as nat;
    let (registration,signals,next)=parked_window(inbox,waiter,slots,worker,cap,steps,
        Ghost(book),Ghost(states),Ghost(events),Ghost(scans));
    at_lock.waiter=registration;
    let (hit,index,observer,stop)=take_until_credit(at_lock,prior,steps,&signals,worker,
        Ghost(states),Ghost(events),Ghost(k),Ghost(n),Ghost(cap as nat));
    (hit,index,observer,stop,signals,next)
}
}

// The owner listener is the root waker of this local executor. Project
// Queue::wake_by_ref and Queue::update inside the same ready lock.
use crate::root_probe::{OwnerWait,announce};
use crate::turn::{choose,Turn};
use std::collections::VecDeque;
// DISPATCH_MODULE
verus! {
struct ReadyCut {
    worker:usize,
    root:bool,
    hint:bool,
    mode:OwnerWait,
}

fn root_publish(ready:&mut ReadyCut)->(interrupt:bool)
    ensures final(ready).root,final(ready).mode==old(ready).mode,
        final(ready).worker==old(ready).worker,
        final(ready).hint==(old(ready).hint || old(ready).mode==OwnerWait::Probing),
        interrupt==(old(ready).mode==OwnerWait::Parked),
{
    // ROOT_PUBLISH
}

// The relaxed hint may be missed. The locked recheck and the next
// queue decision still observe the root ahead of any local task.
fn root_turn<T>(ready:&mut ReadyCut,tasks:&mut VecDeque<T>,misses:&mut u16)->(out:Turn)
    requires old(ready).root,
    ensures out==Turn::Root,final(tasks)@==old(tasks)@,!final(ready).root,final(ready).worker==old(ready).worker,
        old(ready).mode==OwnerWait::Probing ==> *final(misses)==0,
{
    if let OwnerWait::Probing=ready.mode {
        let again=crate::root_probe::recheck(misses,ready.root,!matches!(tasks.len(),0));
        assert(again);
    }
    let (turn,next)=dispatch_steps::next_turn(ready.root,tasks);
    assert(next.is_none());
    if let Turn::Root=turn {ready.root=false;}
    turn
}
}

verus! {
// Once the selected callback runs, the owner's next locked decision
// must service the root. Eventual callback and owner service are inputs.
#[verifier::spinoff_prover]
fn service_parked<F,T>(inbox:Locked<F,usize>,at_lock:&mut Locked<F,usize>,prior:Vec<TakeLock>,
        ready:&mut ReadyCut,tasks:&mut VecDeque<T>,misses:&mut u16,
        slots:&mut Vec<Option<PhysicalCount>>,worker:usize,cap:usize,steps:&Vec<LaneRun>,
        Ghost(book):Ghost<Ledger>,Ghost(states):Ghost<Seq<Fleet>>,Ghost(k):Ghost<int>,
        Ghost(events):Ghost<Seq<(Job,Action)>>,Ghost(scans):Ghost<Seq<bool>>)
        ->(out:(usize,usize,bool,Turn,Ghost<Ledger>))
    requires 2<=old(slots).len(),worker<old(slots).len(),indexed(old(slots)@,book,cap as nat),
        lane_represents(inbox,book.end().workers[worker as nat],book.lanes[worker as nat].count().1),
        inbox.queue.len()==0,!inbox.closed,book.end().workers[worker as nat].live==cap,
        states.len()==events.len()+1,states[0]==book.end(),follows(states,events,cap as nat),
        scans.len()==events.len(),steps@==schedule_lanes(states,events,scans),
        old(at_lock).waiter.is_none(),prior.len() < usize::MAX,0<=k<states.len(),states[k].workers[worker as nat].live<cap,
        old(ready).worker==worker,inbox.waiter.is_some() ==> inbox.waiter==Some(worker),
    ensures indexed(final(slots)@,out.4@,cap as nat),final(slots).len()==old(slots).len(),
        final(at_lock).waiter.is_none(),out.0<k,
        first_lock(prior@.push(TakeLock::Released(true)),out.1 as int),
        out.2==(old(ready).mode==OwnerWait::Parked),out.3==Turn::Root,
        !final(ready).root,final(ready).worker==worker,final(tasks)@==old(tasks)@,
        old(ready).mode==OwnerWait::Probing ==> *final(misses)==0,
{
    let (hit,taken,listener,stop,signals,next)=parked_contention(inbox,worker,at_lock,prior,
        slots,worker,cap,steps,Ghost(book),Ghost(states),Ghost(k),Ghost(events),Ghost(scans));
    assert(listener==ready.worker);
    let interrupt=root_publish(ready);
    let turn=root_turn(ready,tasks,misses);
    (hit,taken,interrupt,turn,next)
}
}

// After a pending root poll, LocalExecutor::step deliberately bypasses
// the root bit. This client allows an intervening append and another
// root publication before every step.
verus! {
#[verifier::spinoff_prover]
fn pending_step<T>(ready:&mut ReadyCut,tasks:&mut VecDeque<T>,new_task:Option<T>,rescan:bool)
        ->(out:T)
    requires !old(ready).root,0<old(tasks)@.len()<usize::MAX,
    ensures out==old(tasks)@[0],final(ready).root==rescan,final(ready).worker==old(ready).worker,
        final(tasks)@==match new_task {
            Some(t)=>old(tasks)@.skip(1).push(t),
            None=>old(tasks)@.skip(1),
        },
{
    let ghost before=tasks@;
    if let Some(item)=new_task {
        dispatch_steps::enqueue_task(tasks,item);
    }
    if rescan {let _=root_publish(ready);}
    let ghost batch=tasks@;
    let (_,next)=dispatch_steps::next_turn(false,tasks);
    proof {
        assert(batch.len()>0);
        assert(batch[0]==before[0]);
        assert(tasks@==batch.skip(1));
        if new_task.is_some() {
            assert(batch.skip(1) =~= before.skip(1).push(new_task.unwrap()));
        }
    }
    next.unwrap()
}
}

verus! {
#[verifier::spinoff_prover]
fn recurring_root<T>(ready:&mut ReadyCut,tasks:&mut VecDeque<T>,misses:&mut u16,
        arrivals:&mut VecDeque<Option<T>>,due:usize)->(served:Vec<T>)
    requires old(ready).root,due<old(tasks)@.len()<usize::MAX,due<old(arrivals)@.len(),
    ensures served@==old(tasks)@.take(due+1),served@[due as int]==old(tasks)@[due as int],
        final(ready).root,final(ready).worker==old(ready).worker,
        final(arrivals)@==old(arrivals)@.skip(due+1),
        old(tasks)@.len()<=final(tasks)@.len()+served.len(),
{
    let ghost original=tasks@;
    let ghost offered=arrivals@;
    let mut served=Vec::<T>::new();
    while served.len()<=due
        invariant
            due<original.len()<usize::MAX,due<offered.len(),served.len()<=due+1,
            ready.root,ready.worker==old(ready).worker,
            arrivals@==offered.skip(served.len() as int),
            served@==original.take(served.len() as int),
            tasks@.len()<=original.len()<=tasks@.len()+served.len(),
            forall|j:int|served.len()<=j<original.len() ==>
                #[trigger] original[j]==tasks@[j-served.len()],
        decreases due+1-served.len(),
    {
        let ghost i=served.len();
        let ghost batch=tasks@;
        assert(original[i as int]==batch[0]);
        let _=root_turn(ready,tasks,misses);
        let next=arrivals.pop_front().unwrap();
        let item=pending_step(ready,tasks,next,true);
        served.push(item);
        proof {
            assert(arrivals@ =~= offered.skip((i+1) as int));
            assert(served@ =~= original.take((i+1) as int));
            assert forall|j:int|i+1<=j<original.len() implies
                #[trigger] original[j]==tasks@[j-(i+1)] by {
                assert(original[j]==batch[j-i]);
                assert(tasks@[j-(i+1)]==batch.skip(1)[j-(i+1)]);
            }
        }
    }
    served
}
}

verus! {
// The serial distinguishes two live signal allocations for the same
// registry index. Equality is the Arc::ptr_eq result at dispatch.
#[verifier::spinoff_prover]
fn take_due<F>(ready:&mut ReadyCut,tasks:&mut VecDeque<(usize,u64)>,misses:&mut u16,
        arrivals:&mut VecDeque<Option<(usize,u64)>>,due:usize,index:usize,
        slot:&mut Option<(u64,F)>)->(out:Option<(u64,F)>)
    requires old(ready).root,due<old(tasks)@.len()<usize::MAX,due<old(arrivals)@.len(),
        old(tasks)@[due as int].0==index,
    ensures final(ready).root,final(ready).worker==old(ready).worker,
        if old(slot).is_some() && old(slot).unwrap().0==old(tasks)@[due as int].1 {
            out==*old(slot) && final(slot).is_none()
        } else {out.is_none() && *final(slot)==*old(slot)},
        out.is_some() ==> out.unwrap().0==old(tasks)@[due as int].1,
{
    let selected=recurring_root(ready,tasks,misses,arrivals,due);
    let tag=selected[due];
    assert(tag.0==index);
    let same=match slot.as_ref() {Some(job)=>job.0==tag.1,None=>false};
    dispatch_steps::take_job(slot,same)
}
}

verus! {
spec fn queued_local(f:Fleet,j:Job,w:nat)->bool {
    &&& f.jobs.contains_key(j) && f.jobs[j].owner==w && f.jobs[j].local
    &&& !f.jobs[j].released && !f.jobs[j].aborted && !f.workers[w].closed
    &&& f.jobs[j].rights==queue_ticket()
}

spec fn begin_due(t:CounterTrace,j:Job)->CounterTrace {
    let claimed=t.wake(j,take_ticket());
    claimed.append(j,Action::Local(Event::Begin,polling_right()),t.count(),0)
}

#[verifier::spinoff_prover]
proof fn begin_due_right(t:CounterTrace,j:Job,w:nat,cap:nat)
    requires t.legal(w,cap),queued_local(t.end(),j,w),
    ensures begin_due(t,j).legal(w,cap),begin_due(t,j).count()==t.count(),
        begin_due(t,j).events.len()==t.events.len()+2,
        running_owner(begin_due(t,j).end(),j,w),begin_due(t,j).end().jobs[j].rights.polling==1,
        !allowed(begin_due(t,j).end(),cap,j,Action::Local(Event::Begin,polling_right())),
{
    trace(t.states,t.events,cap,t.events.len());
    let f=t.end();
    assert(consistent(f,cap));
    let claim=Action::Local(Event::Wake,take_ticket());
    let begin=Action::Local(Event::Begin,polling_right());
    assert(queue_or_join(queue_ticket(),take_ticket()));
    preserve(f,cap,j,claim);
    append_wake(t,w,cap,j,take_ticket());
    let b=t.wake(j,take_ticket());
    assert(dispatch(take_ticket(),Event::Begin,polling_right()));
    preserve(b.end(),cap,j,begin);
    extend_counters(b.states,b.events,cap,w,b.counts,b.drains,j,begin,t.count(),0usize);
}

#[verifier::spinoff_prover]
fn selected_body<F,H>(ready:&mut ReadyCut,tasks:&mut VecDeque<(usize,u64)>,misses:&mut u16,
        arrivals:&mut VecDeque<Option<(usize,u64)>>,due:usize,index:usize,
        slot:&mut Option<(u64,F)>,control:&mut Option<Option<H>>,wake:H,state:&mut State,
        Ghost(t):Ghost<CounterTrace>,Ghost(j):Ghost<Job>,Ghost(cap):Ghost<nat>)
        ->(out:((u64,F),Ghost<CounterTrace>))
    requires old(ready).root,due<old(tasks)@.len()<usize::MAX,due<old(arrivals)@.len(),
        old(tasks)@[due as int].0==index,old(tasks)@[due as int].1==j.serial,
        old(slot).is_some(),old(slot).unwrap().0==j.serial,*old(control)==Some(None),*old(state)==State::Queued,
        t.legal(old(ready).worker as nat,cap),queued_local(t.end(),j,old(ready).worker as nat),
    ensures *final(state)==State::Running,final(slot).is_none(),Some(out.0)==*old(slot),*final(control)==Some(Some(wake)),
        out.1@==begin_due(t,j),out.1@.legal(old(ready).worker as nat,cap),
        running_owner(out.1@.end(),j,old(ready).worker as nat),out.1@.count()==t.count(),
        out.1@.end().jobs[j].rights.polling==1,
{
    let body=take_due(ready,tasks,misses,arrivals,due,index,slot).unwrap();
    let effect=signal_commit(state,tasks,(index,body.0),Event::Begin);
    assert(effect==Effect::Poll);
    let (authorized,prior)=arm(control,wake);
    assert(authorized && prior.is_none());
    proof {begin_due_right(t,j,ready.worker as nat,cap);}
    (body,Ghost(begin_due(t,j)))
}
}

// LIFECYCLE_CLIENT
verus! {
// Active executor: Weak<Queue>::upgrade succeeds, and the ready update
// executes before the signal lock is released. The interrupt is separate.
#[verifier::spinoff_prover]
fn signal_commit(state:&mut State,tasks:&mut VecDeque<(usize,u64)>,id:(usize,u64),event:Event)
        ->(effect:Effect)
    ensures (*final(state),effect)==step(*old(state),event),
        final(tasks)@==if apply(*old(state),event).2 {old(tasks)@.push(id)} else {old(tasks)@},
{
    // SIGNAL_COMMIT
}

#[verifier::spinoff_prover]
fn finish_service<F>(slot:&mut Option<(u64,F)>,body:(u64,F),state:&mut State,
        tasks:&mut VecDeque<(usize,u64)>,index:usize)
        ->(discarded:Option<(u64,F)>)
    requires old(slot).is_none(),running(*old(state)),
    ensures *final(state)==step(*old(state),Event::Pending).0,
        final(tasks)@==if *old(state)==State::Notified {old(tasks)@.push((index,body.0))}
            else {old(tasks)@},
        if *old(state)==State::Cancelling {
            discarded==Some(body) && final(slot).is_none()
        } else {
            discarded.is_none() && *final(slot)==Some(body)
        },
{
    let effect=signal_commit(state,tasks,(index,body.0),Event::Pending);
    dispatch_steps::finish_pending(slot,body,effect)
}
}

verus! {
spec fn live_poll(t:CounterTrace,cap:nat,w:nat,j:Job,woken:bool)->bool {
    let f=t.end();
    &&& t.legal(w,cap)
    &&& f.jobs.contains_key(j) && f.jobs[j].owner==w && f.jobs[j].local && !f.jobs[j].released
    &&& f.jobs[j].rights==if woken {notified_right()} else {polling_right()}
}

#[verifier::spinoff_prover]
proof fn mark_wake(t:CounterTrace,cap:nat,w:nat,j:Job,prior:bool)
    requires live_poll(t,cap,w,j,prior),
    ensures live_poll(t.wake(j,notified_right()),cap,w,j,true),
        t.wake(j,notified_right()).count()==t.count(),
        t.wake(j,notified_right()).events.len()==t.events.len()+1,
{
    let f=t.end();
    assert(dispatch(f.jobs[j].rights,Event::Wake,notified_right()));
    append_wake(t,w,cap,j,notified_right());
}

#[verifier::spinoff_prover]
fn coalesce_poll(state:&mut State,tasks:&mut VecDeque<(usize,u64)>,id:(usize,u64),amount:usize,
        Ghost(t):Ghost<CounterTrace>,Ghost(j):Ghost<Job>,Ghost(w):Ghost<nat>,Ghost(cap):Ghost<nat>)
        ->(out:Ghost<CounterTrace>)
    requires live_poll(t,cap,w,j,false),*old(state)==State::Running,id.1==j.serial,
    ensures live_poll(out@,cap,w,j,amount>0),out@.count()==t.count(),
        out@.events.len()==t.events.len()+amount,final(tasks)@==old(tasks)@,
        *final(state)==if amount>0 {State::Notified} else {State::Running},
{
    let ghost mut cut=t;
    let mut i=0usize;
    while i<amount
        invariant i<=amount,live_poll(cut,cap,w,j,i>0),cut.count()==t.count(),
            cut.events.len()==t.events.len()+i,tasks@==old(tasks)@,
            *state==if i>0 {State::Notified} else {State::Running},
        decreases amount-i,
    {
        let effect=signal_commit(state,tasks,id,Event::Wake);
        assert(effect==Effect::None);
        proof {
            mark_wake(cut,cap,w,j,i>0);
            cut=cut.wake(j,notified_right());
        }
        i+=1;
    }
    Ghost(cut)
}
}

verus! {
spec fn suspend_service(t:CounterTrace,j:Job,woken:bool)->CounterTrace {
    let right=if woken {fresh()} else {idle_right()};
    let after=t.append(j,Action::Local(Event::Pending,right),t.count(),0);
    if woken {after.wake(j,queue_ticket())} else {after}
}

#[verifier::spinoff_prover]
proof fn suspend_right(t:CounterTrace,cap:nat,w:nat,j:Job,woken:bool)
    requires live_poll(t,cap,w,j,woken),
    ensures ({
        let u=suspend_service(t,j,woken);
        &&& u.legal(w,cap) && u.count()==t.count()
        &&& u.events.len()==t.events.len()+(if woken {2nat}else{1nat})
        &&& u.end().jobs[j].owner==w && u.end().jobs[j].local && !u.end().jobs[j].released
        &&& u.end().jobs[j].rights==if woken {queue_ticket()} else {idle_right()}
    }),
{
    let right=if woken {fresh()} else {idle_right()};
    let a=Action::Local(Event::Pending,right);
    assert(dispatch(t.end().jobs[j].rights,Event::Pending,right));
    extend_counters(t.states,t.events,cap,w,t.counts,t.drains,j,a,t.count(),0);
    let after=t.append(j,a,t.count(),0);
    if woken {
        assert(queue_or_join(fresh(),queue_ticket()));
        append_wake(after,w,cap,j,queue_ticket());
    }
}

#[verifier::spinoff_prover]
fn suspend_live<F>(slot:&mut Option<(u64,F)>,body:(u64,F),state:&mut State,
        tasks:&mut VecDeque<(usize,u64)>,index:usize,free:&mut Vec<usize>,
        Ghost(t):Ghost<CounterTrace>,Ghost(j):Ghost<Job>,Ghost(w):Ghost<nat>,Ghost(cap):Ghost<nat>)
        ->(out:Ghost<CounterTrace>)
    requires old(slot).is_none(),body.0==j.serial,!old(free)@.contains(index),
        *old(state)==State::Running || *old(state)==State::Notified,
        live_poll(t,cap,w,j,*old(state)==State::Notified),
    ensures out@==suspend_service(t,j,*old(state)==State::Notified),
        out@.legal(w,cap),out@.count()==t.count(),final(free)@==old(free)@,*final(slot)==Some(body),
        if *old(state)==State::Notified {
            &&& *final(state)==State::Queued && final(tasks)@==old(tasks)@.push((index,body.0))
            &&& out@.end().jobs[j].rights==queue_ticket()
        } else {
            &&& *final(state)==State::Idle && final(tasks)@==old(tasks)@
            &&& out@.end().jobs[j].rights==idle_right()
        },
{
    let ghost woken=*state==State::Notified;
    let discarded=finish_service(slot,body,state,tasks,index);
    assert(discarded.is_none());
    dispatch_steps::release_index(slot,free,index);
    proof {suspend_right(t,cap,w,j,woken);}
    Ghost(suspend_service(t,j,woken))
}
}

verus! {
#[verifier::spinoff_prover]
fn pending_round<F,H>(ready:&mut ReadyCut,tasks:&mut VecDeque<(usize,u64)>,misses:&mut u16,
        arrivals:&mut VecDeque<Option<(usize,u64)>>,due:usize,index:usize,
        slot:&mut Option<(u64,F)>,control:&mut Option<Option<H>>,wake:H,state:&mut State,
        free:&mut Vec<usize>,wakes:usize,
        Ghost(t):Ghost<CounterTrace>,Ghost(j):Ghost<Job>,Ghost(cap):Ghost<nat>)
        ->(out:Ghost<CounterTrace>)
    requires old(ready).root,due<old(tasks)@.len()<usize::MAX,due<old(arrivals)@.len(),
        old(tasks)@[due as int].0==index,old(tasks)@[due as int].1==j.serial,
        old(slot).is_some(),old(slot).unwrap().0==j.serial,*old(control)==Some(None),*old(state)==State::Queued,!old(free)@.contains(index),
        t.legal(old(ready).worker as nat,cap),queued_local(t.end(),j,old(ready).worker as nat),
    ensures *final(slot)==*old(slot),*final(control)==Some(Some(wake)),final(free)@==old(free)@,
        out@.legal(old(ready).worker as nat,cap),out@.count()==t.count(),
        if wakes>0 {
            &&& *final(state)==State::Queued && final(tasks)@.len()>0
            &&& final(tasks)@.last()==(index,old(slot).unwrap().0)
            &&& out@.end().jobs[j].rights==queue_ticket()
        } else {
            &&& *final(state)==State::Idle && out@.end().jobs[j].rights==idle_right()
        },
{
    let ghost w=ready.worker as nat;
    let (body,Ghost(begun))=selected_body(ready,tasks,misses,arrivals,due,index,slot,control,wake,state,
        Ghost(t),Ghost(j),Ghost(cap));
    assert(live_poll(begun,cap,w,j,false));
    let Ghost(marked)=coalesce_poll(state,tasks,(index,body.0),wakes,Ghost(begun),Ghost(j),Ghost(w),Ghost(cap));
    suspend_live(slot,body,state,tasks,index,free,Ghost(marked),Ghost(j),Ghost(w),Ghost(cap))
}
}

verus! {
spec fn ask(t:CounterTrace,j:Job)->CounterTrace {
    t.append(j,Action::Request,t.count(),0)
}

spec fn interrupted_tail(t:CounterTrace,j:Job,early:bool)->CounterTrace {
    if early {
        ask(t,j).wake(j,notified_right()).append(j,Action::Local(Event::Pending,fresh()),t.count(),0)
    } else {
        ask(suspend_service(t,j,false),j).wake(j,fresh())
    }
}

proof fn record_request(t:CounterTrace,w:nat,j:Job,cap:nat)
    requires t.legal(w,cap),t.end().jobs.contains_key(j),
    ensures ask(t,j).legal(w,cap),ask(t,j).count()==t.count(),
        ask(t,j).end()==evolve(t.end(),j,Action::Request),
{
    extend_counters(t.states,t.events,cap,w,t.counts,t.drains,j,Action::Request,t.count(),0);
}

#[verifier::spinoff_prover]
proof fn interrupt_right(t:CounterTrace,cap:nat,w:nat,j:Job,early:bool)
    requires live_poll(t,cap,w,j,false),!t.end().jobs[j].aborted,
    ensures ({
        let u=interrupted_tail(t,j,early);
        &&& u.legal(w,cap) && u.count()==t.count()
        &&& u.end()==delivered(t.end(),j,early)
        &&& consistent(u.end(),cap) && held_for_callback(u.end(),j,w)
        &&& u.end().jobs[j].aborted && u.end().workers==t.end().workers
        &&& u.events.len()==t.events.len()+3
    }),
{
    trace(t.states,t.events,cap,t.events.len());
    assert(consistent(t.end(),cap));
    pending_converges(t.end(),j,w,cap,early);
    if early {
        record_request(t,w,j,cap);
        mark_wake(ask(t,j),cap,w,j,false);
        let notified=ask(t,j).wake(j,notified_right());
        suspend_right(notified,cap,w,j,true);
        let a=Action::Local(Event::Pending,fresh());
        extend_counters(notified.states,notified.events,cap,w,notified.counts,notified.drains,
            j,a,t.count(),0);
    } else {
        suspend_right(t,cap,w,j,false);
        let idle=suspend_service(t,j,false);
        record_request(idle,w,j,cap);
        assert(dispatch(idle_right(),Event::Wake,fresh()));
        append_wake(ask(idle,j),w,cap,j,fresh());
    }
}
}

verus! {
// AbortHandle disarms a remote registration and wakes the offered
// signal. It does not issue Event::Cancel on the local task.
#[verifier::spinoff_prover]
fn interrupt_requeue<F>(slot:&mut Option<(u64,F)>,body:(u64,F),state:&mut State,
        tasks:&mut VecDeque<(usize,u64)>,index:usize,free:&mut Vec<usize>,
        control:&mut Option<Option<(usize,u64)>>,early:bool,
        Ghost(t):Ghost<CounterTrace>,Ghost(j):Ghost<Job>,Ghost(w):Ghost<nat>,Ghost(cap):Ghost<nat>)
        ->(out:Ghost<CounterTrace>)
    requires old(slot).is_none(),body.0==j.serial,!old(free)@.contains(index),
        *old(state)==State::Running,*old(control)==Some(Some((index,body.0))),
        live_poll(t,cap,w,j,false),!t.end().jobs[j].aborted,
    ensures out@==interrupted_tail(t,j,early),out@.legal(w,cap),out@.count()==t.count(),
        *final(slot)==Some(body),*final(state)==State::Queued,final(control).is_none(),
        final(free)@==old(free)@,final(tasks)@==old(tasks)@.push((index,body.0)),
        consistent(out@.end(),cap),held_for_callback(out@.end(),j,w),
        out@.end().jobs[j].aborted,out@.end().workers==t.end().workers,
{
    proof {
        trace(t.states,t.events,cap,t.events.len());
        assert(consistent(t.end(),cap));
        interrupt_right(t,cap,w,j,early);
    }
    if early {
        let signal=request_across_pending(control,true,Ghost(t.end()),Ghost(cap),Ghost(j),Ghost(w));
        let _=signal_commit(state,tasks,signal.unwrap(),Event::Wake);
        assert(*state==State::Notified);
        let discarded=finish_service(slot,body,state,tasks,index);
        assert(discarded.is_none());
    } else {
        let discarded=finish_service(slot,body,state,tasks,index);
        assert(discarded.is_none() && *state==State::Idle);
        let signal=request_across_pending(control,false,Ghost(t.end()),Ghost(cap),Ghost(j),Ghost(w));
        let _=signal_commit(state,tasks,signal.unwrap(),Event::Wake);
    }
    dispatch_steps::release_index(slot,free,index);
    Ghost(interrupted_tail(t,j,early))
}
}

verus! {
#[verifier::spinoff_prover]
fn claim_cleanup<F>(ready:&mut ReadyCut,tasks:&mut VecDeque<(usize,u64)>,misses:&mut u16,
        arrivals:&mut VecDeque<Option<(usize,u64)>>,due:usize,index:usize,slot:&mut Option<(u64,F)>,
        free:&mut Vec<usize>,control:&Option<Option<(usize,u64)>>,state:&mut State)
        ->(out:(u64,F))
    requires old(ready).root,due<old(tasks)@.len()<usize::MAX,due<old(arrivals)@.len(),
        old(slot).is_some(),old(tasks)@[due as int]==(index,old(slot).unwrap().0),
        !old(free)@.contains(index),old(free).len() < usize::MAX,
        control.is_none(),*old(state)==State::Queued,
    ensures final(slot).is_none(),*final(state)==State::Terminal,Some(out)==*old(slot),
        final(free)@==old(free)@.push(index),
{
    let (tag,body)=take_due(ready,tasks,misses,arrivals,due,index,slot).unwrap();
    let action=signal_commit(state,tasks,(index,tag),Event::Begin);
    assert(action==Effect::Poll);
    assert(control.is_none());
    let terminal=signal_commit(state,tasks,(index,tag),Event::Ready);
    assert(terminal==Effect::Complete);
    dispatch_steps::release_index(slot,free,index);
    *state=lifecycle::retire(*state);
    (tag,body)
}
}

verus! {
// A destructor may reenter spawn after Lease::drop. A late ready token
// for the previous signal must leave the new resident untouched.
#[verifier::spinoff_prover]
fn replace_after_release<F>(slot:&mut Option<(u64,F)>,free:&mut Vec<usize>,index:usize,
        previous:u64,replacement:(u64,F))
    requires old(slot).is_none(),old(free)@.len()>0,old(free)@.last()==index,previous!=replacement.0,
    ensures *final(slot)==Some(replacement),final(free)@==old(free)@.drop_last(),
{
    let reserved=free.pop().unwrap();
    assert(reserved==index);
    dispatch_steps::install_job(slot,replacement);
    let same=match slot.as_ref() {Some(job)=>job.0==previous,None=>false};
    let stale=dispatch_steps::take_job(slot,same);
    assert(stale.is_none());
}
}

verus! {
#[verifier::spinoff_prover]
fn cleanup_turn<F,H,O>(ready:&mut ReadyCut,tasks:&mut VecDeque<(usize,u64)>,misses:&mut u16,
        arrivals:&mut VecDeque<Option<(usize,u64)>>,due:usize,index:usize,slot:&mut Option<(u64,F)>,
        free:&mut Vec<usize>,control:&mut Option<Option<(usize,u64)>>,state:&mut State,dst:&mut Locked<F,H>,movable:bool,
        observer:O,withdrawn:bool,pending:crate::live::Closing,
        Ghost(t):Ghost<CounterTrace>,Ghost(j):Ghost<Job>,Ghost(w):Ghost<nat>,Ghost(cap):Ghost<nat>)
        ->(out:(F,Option<O>,Result<Option<O>,u64>,Slot<u64,O>,crate::live::Closing,bool,Ghost<CounterTrace>))
    requires old(ready).root,old(ready).worker==w,due<old(tasks)@.len()<usize::MAX,due<old(arrivals)@.len(),
        old(slot).is_some(),old(slot).unwrap().0==j.serial,old(tasks)@[due as int]==(index,old(slot).unwrap().0),
        !old(free)@.contains(index),old(free).len() < usize::MAX,
        old(control).is_none(),*old(state)==State::Queued,movable==j.movable,
        t.legal(w,cap),consistent(t.end(),cap),held_for_callback(t.end(),j,w),t.end().jobs[j].aborted,
        lane_represents(*old(dst),t.end().workers[w],t.count().1),
        old(dst).live==t.count().0,pending.holds(t.count().1),
    ensures final(slot).is_none(),final(control).is_none(),*final(state)==State::Terminal,
        final(free)@==old(free)@.push(index),out.0==old(slot).unwrap().1,out.4.holds(0),out.5==pending.armed(),
        out.6@.legal(w,cap),out.6@.count()==(final(dst).live,0usize),
        final(dst).live+t.count().1+1==old(dst).live,
        out.6@.end().jobs[j].rights.destroyed==1,out.6@.end().jobs[j].rights.written==1,
        represents(out.6@.end().jobs[j].rights,out.3),
        if withdrawn {
            out.1==Some(observer) && out.2==Err(old(slot).unwrap().0) && out.3==Slot::<u64,O>::Taken
        } else {
            out.1.is_none() && out.2==Ok(Some(observer)) && out.3==Slot::<u64,O>::Finished(old(slot).unwrap().0)
        },
{
    let (tag,body)=claim_cleanup(ready,tasks,misses,arrivals,due,index,slot,free,control,state);
    let job=(movable,body,tag);
    assert(j==identity(j.home,job));
    let (_,retired,prior,result,receipt,rest,signal,_)=settle_interrupted(dst,control,job,observer,
        withdrawn,pending,Ghost(t.count().1),None,Ghost(t.end()),Ghost(cap),Ghost(j),Ghost(w));
    proof {append_cancel_sequence(t,w,cap,j,withdrawn,dst.live);}
    (retired,prior,result,receipt,rest,signal,Ghost(cancel_path(t,j,withdrawn,dst.live)))
}
}

verus! {
// Admit a wake from either side of Pending. All older ready signals may
// get a turn first, including when every owner turn also services root.
#[verifier::spinoff_prover]
fn cancel_and_repoll<F,H,O>(ready:&mut ReadyCut,tasks:&mut VecDeque<(usize,u64)>,misses:&mut u16,
        arrivals:&mut VecDeque<Option<(usize,u64)>>,index:usize,slot:&mut Option<(u64,F)>,body:(u64,F),
        free:&mut Vec<usize>,control:&mut Option<Option<(usize,u64)>>,state:&mut State,
        dst:&mut Locked<F,H>,movable:bool,early:bool,observer:O,withdrawn:bool,pending:crate::live::Closing,
        Ghost(t):Ghost<CounterTrace>,Ghost(j):Ghost<Job>,Ghost(w):Ghost<nat>,Ghost(cap):Ghost<nat>)
        ->(out:(F,Option<O>,Result<Option<O>,u64>,Slot<u64,O>,crate::live::Closing,bool,Ghost<CounterTrace>))
    requires old(ready).root,old(ready).worker==w,old(tasks)@.len()+1 < usize::MAX,
        old(tasks)@.len()<old(arrivals)@.len(),old(slot).is_none(),body.0==j.serial,
        !old(free)@.contains(index),old(free).len() < usize::MAX,*old(control)==Some(Some((index,body.0))),
        *old(state)==State::Running,movable==j.movable,
        live_poll(t,cap,w,j,false),!t.end().jobs[j].aborted,
        lane_represents(*old(dst),t.end().workers[w],t.count().1),
        old(dst).live==t.count().0,pending.holds(t.count().1),
    ensures final(slot).is_none(),final(control).is_none(),*final(state)==State::Terminal,
        final(free)@==old(free)@.push(index),out.0==body.1,out.4.holds(0),out.5==pending.armed(),
        out.6@.legal(w,cap),out.6@.count()==(final(dst).live,0usize),
        final(dst).live+t.count().1+1==old(dst).live,
        out.6@.end().jobs[j].rights.destroyed==1,out.6@.end().jobs[j].rights.written==1,
        represents(out.6@.end().jobs[j].rights,out.3),
        if withdrawn {
            out.1==Some(observer) && out.2==Err(body.0) && out.3==Slot::<u64,O>::Taken
        } else {
            out.1.is_none() && out.2==Ok(Some(observer)) && out.3==Slot::<u64,O>::Finished(body.0)
        },
{
    let due=tasks.len();
    let Ghost(requeued)=interrupt_requeue(slot,body,state,tasks,index,free,control,early,
        Ghost(t),Ghost(j),Ghost(w),Ghost(cap));
    assert(tasks@[due as int]==(index,body.0));
    cleanup_turn(ready,tasks,misses,arrivals,due,index,slot,free,control,state,dst,movable,
        observer,withdrawn,pending,Ghost(requeued),Ghost(j),Ghost(w),Ghost(cap))
}
}

verus! {
spec fn registry_free<F>(slots:Seq<Option<F>>,free:Seq<usize>)->bool {
    &&& free.no_duplicates()
    &&& forall|i:int| 0<=i<free.len() ==> {
        &&& (#[trigger] free[i]) < slots.len()
        &&& slots[free[i] as int].is_none()
    }
}

#[verifier::spinoff_prover]
fn reserve_vacant<F>(slots:&mut Vec<Option<F>>,free:&mut Vec<usize>)->(id:usize)
    requires registry_free(old(slots)@,old(free)@),
    ensures registry_free(final(slots)@,final(free)@),
        id < final(slots)@.len(),final(slots)@[id as int].is_none(),!final(free)@.contains(id),
        if old(free)@.len()==0 {
            id==old(slots)@.len() && final(slots)@==old(slots)@.push(None::<F>) && final(free)@==old(free)@
        } else {
            id==old(free)@.last() && final(slots)@==old(slots)@ && final(free)@==old(free)@.drop_last()
        },
{
    let id=dispatch_steps::reserve_index(slots,free);
    proof {
        let before=old(free)@;
        let rest=free@;
        if before.len()>0 {
            let end=before.len()-1;
            assert(before[end]==id);
            assert(id < slots@.len() && slots@[id as int].is_none());
            assert forall|i:int| 0<=i<rest.len() implies
                #[trigger] rest[i]==before[i] && rest[i]!=id by {
                assert(i<end);
                assert(before[i]!=before[end]);
            }
            assert forall|i:int,k:int| 0<=i<rest.len() && 0<=k<rest.len() && i!=k implies
                #[trigger] rest[i]!=#[trigger] rest[k] by {
                assert(before[i]!=before[k]);
            }
            assert(rest.no_duplicates());
            assert(!rest.contains(id));
        }
        assert forall|i:int| 0<=i<rest.len() implies {
            &&& (#[trigger] rest[i]) < slots@.len()
            &&& slots@[rest[i] as int].is_none()
        } by {
            assert(rest[i]==before[i]);
        }
    }
    id
}
}

verus! {
// A poll lease owns a vacant index which is absent from the free
// list. Releasing it and immediately admitting a nested job leaves
// every other free position and resident intact.
#[verifier::spinoff_prover]
fn reuse_lease<F>(slots:&mut Vec<Option<F>>,free:&mut Vec<usize>,index:usize)
    requires registry_free(old(slots)@,old(free)@),index < old(slots)@.len(),
        old(slots)@[index as int].is_none(),!old(free)@.contains(index),
    ensures final(slots)@==old(slots)@,final(free)@==old(free)@,
{
    dispatch_steps::release_index(&slots[index],free,index);
    proof {
        let prior=old(free)@;
        assert(free@==prior.push(index));
        assert(free@.no_duplicates());
        assert forall|i:int| 0<=i<free@.len() implies {
            &&& (#[trigger] free@[i]) < slots@.len()
            &&& slots@[free@[i] as int].is_none()
        } by {
            if i<prior.len() { assert(free@[i]==prior[i]); }
            else { assert(free@[i]==index); }
        }
        assert(registry_free(slots@,free@));
    }
    let reserved=reserve_vacant(slots,free);
    assert(reserved==index);
    assert(free@ =~= old(free)@);
}
}

verus! {
#[verifier::spinoff_prover]
proof fn edit_reserved<F>(before:Seq<Option<F>>,after:Seq<Option<F>>,free:Seq<usize>,id:usize)
    requires registry_free(before,free),!free.contains(id),before.len()==after.len(),
        forall|i:int| 0<=i<before.len() && i!=id ==> #[trigger] after[i]==before[i],
    ensures registry_free(after,free),
{
    assert forall|i:int| 0<=i<free.len() implies {
        &&& (#[trigger] free[i]) < after.len()
        &&& after[free[i] as int].is_none()
    } by {
        assert(free[i]!=id);
        assert(free[i] < before.len());
        assert(after[free[i] as int]==before[free[i] as int]);
    }
}

#[verifier::spinoff_prover]
fn install_active<F>(slots:&mut Vec<Option<(u64,F)>>,free:&mut Vec<usize>,
        tasks:&mut VecDeque<(usize,u64)>,body:(u64,F))->(index:usize)
    requires registry_free(old(slots)@,old(free)@),
    ensures registry_free(final(slots)@,final(free)@),
        !final(free)@.contains(index),index < final(slots)@.len(),
        final(slots)@[index as int]==Some(body),final(tasks)@==old(tasks)@.push((index,body.0)),
        old(slots)@.len()<=final(slots)@.len(),
        keeps(old(slots)@,old(free)@,final(slots)@,final(free)@),
        index==old(slots)@.len() || old(free)@.contains(index),
        forall|i:int| 0<=i<old(slots)@.len() && i!=index ==> #[trigger] final(slots)@[i]==old(slots)@[i],
{
    let prior_len=slots.len();
    assert(old(slots)@.len()==prior_len && prior_len<=usize::MAX);
    let index=reserve_vacant(slots,free);
    let ghost reserved=slots@;
    let tag=body.0;
    dispatch_steps::install_job(&mut slots[index],body);
    proof {
        assert(slots@==reserved.update(index as int,Some(body)));
        edit_reserved(reserved,slots@,free@,index);
        assert forall|i:int| 0<=i<old(slots)@.len() && i!=index implies
            #[trigger] slots@[i]==old(slots)@[i] by {
            assert(reserved[i]==old(slots)@[i]);
        }
    }
    proof {
        reservation_keeps(old(slots)@,old(free)@,slots@,free@,index);
        if old(free)@.len()>0 {
            assert(index==old(free)@[old(free)@.len()-1]);
            assert(old(free)@.contains(index));
        }
    }
    dispatch_steps::enqueue_task(tasks,(index,tag));
    index
}
}

verus! {
// The older deque entries are serviced at the FIFO cut. The registry
// is quiescent except for the designated occupant in this witness.
#[verifier::spinoff_prover]
fn admit_to_poll<F>(slots:&mut Vec<Option<(u64,F)>>,free:&mut Vec<usize>,body:(u64,F),
        ready:&mut ReadyCut,tasks:&mut VecDeque<(usize,u64)>,misses:&mut u16,
        arrivals:&mut VecDeque<Option<(usize,u64)>>,control:&mut Option<Option<(usize,u64)>>,
        Ghost(t):Ghost<CounterTrace>,Ghost(j):Ghost<Job>,Ghost(cap):Ghost<nat>)
        ->(out:(usize,(u64,F),State,Ghost<CounterTrace>))
    requires registry_free(old(slots)@,old(free)@),old(ready).root,
        old(tasks)@.len()+1 < usize::MAX,old(tasks)@.len()<old(arrivals)@.len(),
        *old(control)==Some(None),body.0==j.serial,t.legal(old(ready).worker as nat,cap),
        queued_local(t.end(),j,old(ready).worker as nat),
    ensures registry_free(final(slots)@,final(free)@),!final(free)@.contains(out.0),
        out.0 < final(slots)@.len(),final(slots)@[out.0 as int].is_none(),
        out.1==body,out.2==State::Running,*final(control)==Some(Some((out.0,body.0))),
        out.3@==begin_due(t,j),out.3@.count()==t.count(),live_poll(out.3@,cap,old(ready).worker as nat,j,false),
        forall|i:int| 0<=i<old(slots)@.len() && i!=out.0 ==> #[trigger] final(slots)@[i]==old(slots)@[i],
{
    let due=tasks.len();
    let tag=body.0;
    let index=install_active(slots,free,tasks,body);
    let ghost installed=slots@;
    let mut state=State::Queued;
    assert(tasks@[due as int]==(index,tag));
    let (held,poll_history)=selected_body(ready,tasks,misses,arrivals,due,index,&mut slots[index],
        control,(index,tag),&mut state,Ghost(t),Ghost(j),Ghost(cap));
    proof {
        assert(slots@==installed.update(index as int,None));
        edit_reserved(installed,slots@,free@,index);
        assert forall|i:int| 0<=i<old(slots)@.len() && i!=index implies
            #[trigger] slots@[i]==old(slots)@[i] by {
            assert(installed[i]==old(slots)@[i]);
        }
    }
    (index,held,state,poll_history)
}
}

verus! {
// All nonfree positions survive, not just the current lease. An
// occupied position need not disclose a signal or payload identity.
spec fn keeps<T>(before:Seq<Option<T>>,free:Seq<usize>,after:Seq<Option<T>>,rest:Seq<usize>)->bool {
    &&& before.len()<=after.len()
    &&& forall|i:int| #![trigger after[i]] 0<=i<before.len() && !free.contains(i as usize) ==>
        after[i]==before[i] && !rest.contains(i as usize)
}

proof fn follow_kept<T>(a:Seq<Option<T>>,f:Seq<usize>,b:Seq<Option<T>>,g:Seq<usize>,
        c:Seq<Option<T>>,h:Seq<usize>)
    requires keeps(a,f,b,g),keeps(b,g,c,h),
    ensures keeps(a,f,c,h),
{
    assert forall|i:int| #![trigger c[i]] 0<=i<a.len() && !f.contains(i as usize) implies
        c[i]==a[i] && !h.contains(i as usize) by {
        assert(b[i]==a[i]);
        assert(!g.contains(i as usize));
        assert(0<=i<b.len());
        assert(c[i]==b[i]);
    }
}

proof fn reservation_keeps<T>(before:Seq<Option<T>>,free:Seq<usize>,
        after:Seq<Option<T>>,rest:Seq<usize>,index:usize)
    requires before.len()<=after.len(),before.len()<=usize::MAX,
        forall|i:int| 0<=i<before.len() && i!=index ==> #[trigger] after[i]==before[i],
        if free.len()==0 {index==before.len() && rest==free}
            else {index==free.last() && rest==free.drop_last()},
    ensures keeps(before,free,after,rest),
{
    assert forall|i:int| #![trigger after[i]] 0<=i<before.len() && !free.contains(i as usize) implies
        after[i]==before[i] && !rest.contains(i as usize) by {
        if free.len()>0 {
            assert(index==free[free.len()-1]);
            assert(i as usize as int==i);
            assert(i!=index);
            assert forall|k:int|0<=k<rest.len() implies #[trigger] rest[k]!=i by {
                assert(rest[k]==free[k]);
            }
        }
        assert(i!=index);
    }
}
}

verus! {
#[verifier::spinoff_prover]
fn nested_offers<F>(slots:&mut Vec<Option<(u64,F)>>,free:&mut Vec<usize>,
        tasks:&mut VecDeque<(usize,u64)>,offers:Vec<(u64,F)>)
    requires registry_free(old(slots)@,old(free)@),
    ensures registry_free(final(slots)@,final(free)@),
        keeps(old(slots)@,old(free)@,final(slots)@,final(free)@),
        final(tasks)@.len()==old(tasks)@.len()+offers.len(),
        final(tasks)@.take(old(tasks)@.len() as int)==old(tasks)@,
        delivered_prefix(final(slots)@,final(free)@,final(tasks)@,old(tasks)@.len() as int,
            offers@,offers.len() as int),
{
    let ghost n=old(tasks)@.len() as int;
    assert(tasks@.take(n) =~= old(tasks)@);
    for item in it: offers
        invariant
            registry_free(slots@,free@),keeps(old(slots)@,old(free)@,slots@,free@),
            n==old(tasks)@.len(),it.seq()==offers@,
            tasks@.len()==n+it.index(),tasks@.take(n)==old(tasks)@,
            delivered_prefix(slots@,free@,tasks@,n,offers@,it.index() as int),
    {
        let ghost previous=slots@;
        let ghost prior=free@;
        let ghost prefix=tasks@;
        let index=install_active(slots,free,tasks,item);
        proof {
            assert(tasks@==prefix.push((index,item.0)));
            assert(tasks@.take(n) =~= prefix.take(n));
            follow_kept(old(slots)@,old(free)@,previous,prior,slots@,free@);
            let offset=prefix.len()-n;
            assert(offers@[offset]==item);
            deliver_one(previous,prior,slots@,free@,prefix,index,n,offers@,offset);
        }
    }
}
}

verus! {
// The lease spans the poll and all nested admissions. Pending restores
// its own slot after those arrivals. Cancelling yields the value for
// destruction while the slot is still unavailable for reuse.
#[verifier::spinoff_prover]
fn finish_with_offers<F>(slots:&mut Vec<Option<(u64,F)>>,free:&mut Vec<usize>,
        tasks:&mut VecDeque<(usize,u64)>,index:usize,body:(u64,F),
        state:&mut State,offers:Vec<(u64,F)>)->(out:Option<(u64,F)>)
    requires registry_free(old(slots)@,old(free)@),index < old(slots)@.len(),
        old(slots)@[index as int].is_none(),!old(free)@.contains(index),running(*old(state)),
    ensures registry_free(final(slots)@,final(free)@),index < final(slots)@.len(),
        !final(free)@.contains(index),*final(state)==step(*old(state),Event::Pending).0,
        if *old(state)==State::Cancelling {
            out==Some(body) && final(slots)@[index as int].is_none()
        } else {
            out.is_none() && final(slots)@[index as int]==Some(body)
        },
        final(tasks)@.len()==old(tasks)@.len()+offers.len()+(if *old(state)==State::Notified {1int} else {0int}),
        *old(state)==State::Notified ==> final(tasks)@.last()==(index,body.0),
        final(tasks)@.take(old(tasks)@.len() as int)==old(tasks)@,
        delivered_prefix(final(slots)@,final(free)@,final(tasks)@,old(tasks)@.len() as int,
            offers@,offers.len() as int),
{
    nested_offers(slots,free,tasks,offers);
    assert(slots@[index as int]==old(slots)@[index as int]);
    assert(!free@.contains(index));
    let ghost arrivals=tasks@;
    let ghost before=slots@;
    let discarded=finish_service(&mut slots[index],body,state,tasks,index);
    proof {
        edit_reserved(before,slots@,free@,index);
        let n=old(tasks)@.len() as int;
        assert(tasks@.take(n) =~= arrivals.take(n));
        assert(tasks@.take(arrivals.len() as int) =~= arrivals);
        preserve_arrivals(before,slots@,free@,arrivals,tasks@,index,n,offers@);
    }
    discarded
}
}

verus! {
// Each nested admission has a distinct resident, including when the
// payloads or model serials happen to coincide. Prior queue entries
// can still be stale, so only the dedicated suffix carries this claim.
spec fn delivered_prefix<F>(slots:Seq<Option<(u64,F)>>,free:Seq<usize>,
        tasks:Seq<(usize,u64)>,start:int,offers:Seq<(u64,F)>,count:int)->bool {
    &&& 0<=count<=offers.len() && 0<=start && start+count<=tasks.len()
    &&& forall|i:int| #![trigger tasks[start+i]] 0<=i<count ==> {
        let task=tasks[start+i];
        &&& task.0 < slots.len() && !free.contains(task.0)
        &&& slots[task.0 as int]==Some(offers[i])
        &&& task.1==offers[i].0
    }
    &&& forall|i:int,j:int| #![trigger tasks[start+i],tasks[start+j]] 0<=i<j<count ==>
        tasks[start+i].0!=tasks[start+j].0
}

#[verifier::spinoff_prover]
proof fn deliver_one<F>(old_rows:Seq<Option<(u64,F)>>,prior:Seq<usize>,
        rows:Seq<Option<(u64,F)>>,free:Seq<usize>,q:Seq<(usize,u64)>,index:usize,
        start:int,offers:Seq<(u64,F)>,count:int)
    requires delivered_prefix(old_rows,prior,q,start,offers,count),
        q.len()==start+count,count < offers.len(),keeps(old_rows,prior,rows,free),
        index==old_rows.len() || prior.contains(index),
        index < rows.len(),!free.contains(index),rows[index as int]==Some(offers[count]),
    ensures delivered_prefix(rows,free,q.push((index,offers[count].0)),start,offers,count+1),
{
    let after=q.push((index,offers[count].0));
    assert(after[start+count]==(index,offers[count].0));
    assert forall|i:int| #![trigger after[start+i]] 0<=i<count implies {
        let task=after[start+i];
        &&& task.0!=index && task.0<rows.len() && !free.contains(task.0)
        &&& rows[task.0 as int]==Some(offers[i]) && task.1==offers[i].0
    } by {
        let task=q[start+i];
        assert(task==after[start+i]);
        assert(task.0<old_rows.len() && !prior.contains(task.0));
        assert(rows[task.0 as int]==old_rows[task.0 as int]);
    }
    assert forall|i:int,j:int| #![trigger after[start+i],after[start+j]] 0<=i<j<count+1 implies
        after[start+i].0!=after[start+j].0 by {
        if j<count {
            assert(after[start+i]==q[start+i]);
            assert(after[start+j]==q[start+j]);
        }
    }
}
}

verus! {
// The parent resolves its lease after the nested arrivals. Existing
// ready-prefix jobs must retain both their body and signal identity.
#[verifier::spinoff_prover]
proof fn preserve_arrivals<F>(before:Seq<Option<(u64,F)>>,after:Seq<Option<(u64,F)>>,
        free:Seq<usize>,prior:Seq<(usize,u64)>,next:Seq<(usize,u64)>,index:usize,
        start:int,offers:Seq<(u64,F)>)
    requires index < before.len(),before[index as int].is_none(),before.len()==after.len(),
        forall|i:int| 0<=i<before.len() && i!=index ==> #[trigger] after[i]==before[i],
        delivered_prefix(before,free,prior,start,offers,offers.len() as int),
        prior.len()<=next.len(),next.take(prior.len() as int)==prior,
    ensures delivered_prefix(after,free,next,start,offers,offers.len() as int),
{
    assert forall|i:int| #![trigger next[start+i]] 0<=i<offers.len() implies {
        let task=next[start+i];
        &&& task.0 < after.len() && !free.contains(task.0)
        &&& after[task.0 as int]==Some(offers[i]) && task.1==offers[i].0
    } by {
        let task=prior[start+i];
        assert(task==next[start+i]);
        assert(before[task.0 as int]==Some(offers[i]));
        assert(task.0!=index);
    }
    assert forall|i:int,j:int| #![trigger next[start+i],next[start+j]] 0<=i<j<offers.len() implies
        next[start+i].0!=next[start+j].0 by {
        assert(next[start+i]==prior[start+i]);
        assert(next[start+j]==prior[start+j]);
    }
}
}


verus! {
// A nested child is selected by its receipt in the old FIFO. The
// owner keeps its reservation until the lease resolves, not just
// until the Vec entry becomes empty.
#[verifier::spinoff_prover]
fn select_arrival<F,H>(ready:&mut ReadyCut,tasks:&mut VecDeque<(usize,u64)>,misses:&mut u16,
        arrivals:&mut VecDeque<Option<(usize,u64)>>,due:usize,index:usize,
        slots:&mut Vec<Option<(u64,F)>>,free:&Vec<usize>,
        control:&mut Option<Option<H>>,wake:H,state:&mut State,
        Ghost(start):Ghost<int>,Ghost(offers):Ghost<Seq<(u64,F)>>,
        Ghost(t):Ghost<CounterTrace>,Ghost(j):Ghost<Job>,Ghost(cap):Ghost<nat>)
        ->(out:((u64,F),Ghost<CounterTrace>))
    requires old(ready).root,due<old(tasks)@.len()<usize::MAX,due<old(arrivals)@.len(),
        registry_free(old(slots)@,free@),
        delivered_prefix(old(slots)@,free@,old(tasks)@,start,offers,offers.len() as int),
        start<=due<start+offers.len(),old(tasks)@[due as int].0==index,
        old(tasks)@[due as int].1==j.serial,*old(control)==Some(None),*old(state)==State::Queued,
        t.legal(old(ready).worker as nat,cap),queued_local(t.end(),j,old(ready).worker as nat),
    ensures *final(state)==State::Running,*final(control)==Some(Some(wake)),
        registry_free(final(slots)@,free@),!free@.contains(index),
        index < final(slots)@.len(),final(slots)@[index as int].is_none(),
        out.0==offers[due-start],out.1@==begin_due(t,j),out.1@.legal(old(ready).worker as nat,cap),
        running_owner(out.1@.end(),j,old(ready).worker as nat),out.1@.count()==t.count(),
        out.1@.end().jobs[j].rights.polling==1,
        forall|i:int| 0<=i<old(slots)@.len() && i!=index ==> #[trigger] final(slots)@[i]==old(slots)@[i],
        forall|i:int| #![trigger old(tasks)@[start+i]] 0<=i<offers.len() && start+i!=due ==>
            final(slots)@[old(tasks)@[start+i].0 as int]==Some(offers[i]),
{
    let ghost q=tasks@;
    let ghost pos=due-start;
    assert(q[start+pos]==q[due as int]);
    assert(index < slots@.len() && !free@.contains(index));
    assert(slots@[index as int]==Some(offers[pos]));
    assert(offers[pos].0==j.serial);
    let chosen=selected_body(ready,tasks,misses,arrivals,due,index,&mut slots[index],
        control,wake,state,Ghost(t),Ghost(j),Ghost(cap));
    proof {
        edit_reserved(old(slots)@,slots@,free@,index);
        assert forall|i:int| #![trigger q[start+i]] 0<=i<offers.len() && start+i!=due implies
            slots@[q[start+i].0 as int]==Some(offers[i]) by {
            let tag=q[start+i];
            assert(old(slots)@[tag.0 as int]==Some(offers[i]));
            if i<pos {assert(q[start+i].0!=q[start+pos].0);}
            else {assert(q[start+pos].0!=q[start+i].0);}
            assert(slots@[tag.0 as int]==old(slots)@[tag.0 as int]);
        }
    }
    chosen
}
}

verus! {
// A root Pending can be followed by an I/O callback spanning close.
// Poller::turn and the locked close sample are inputs. Close is sticky,
// so the immediate second dispatch sees the same closed bit.
fn callback_stop(served:bool,closed:bool)->(exit:bool)
    ensures exit==(served && closed),
{
    // CALLBACK_STOP
}

#[verifier::spinoff_prover]
fn detach_after_root_stop<F,H>(inbox:&mut Locked<F,H>,served:bool,order:&Vec<usize>,
        drains:&Vec<bool>,prior_count:usize,armed:bool,Ghost(f):Ghost<Fleet>,Ghost(w):Ghost<nat>,
        Ghost(cap):Ghost<nat>)->(out:Option<(Vec<(bool,F,u64)>,bool,Ghost<Fleet>)>)
    requires consistent(f,cap),f.workers.contains_key(w),
        lane_represents(*old(inbox),f.workers[w],prior_count),
        order.len()==old(inbox).queue.len(),
        forall|i:int|0<=i<order.len() ==> #[trigger] order@[i]<order.len()-i,
    ensures out.is_some()==(served && old(inbox).closed),
        if out.is_none() {*final(inbox)==*old(inbox)} else {
            let (tokens,asked,end)=out.unwrap();
            &&& tokens.len()==old(inbox).queue.len()
            &&& retirement_log(old(inbox).queue@,order@,tokens@)
            &&& queue_ids(w,tokens@).no_duplicates()
            &&& queue_ids(w,tokens@).to_set()==f.workers[w].queued
            &&& return_records(f,end@,w,cap,f.workers[w].queued)
            &&& asked==(armed && tokens.len()>0)
            &&& final(inbox).closed && final(inbox).queue.len()==0
            &&& final(inbox).live+prior_count+tokens.len()==old(inbox).live
            &&& consistent(end@,cap) && end@.workers.contains_key(w)
            &&& end@.workers[w].queued.is_empty()
        },
{
    if !callback_stop(served,inbox.closed) {
        return None;
    }
    let mut detached=detach_closed(inbox,Ghost(f),Ghost(w),Ghost(cap),Ghost(prior_count));
    let result=finish_closed(inbox,&mut detached,order,drains,prior_count,armed,Ghost(f),Ghost(w),Ghost(cap));
    Some(result)
}
}
