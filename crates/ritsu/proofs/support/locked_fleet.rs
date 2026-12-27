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

spec fn represents<F,H>(physical:Locked<F,H>,s:Inbox,returned:usize)->bool {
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
        represents(*old(inbox),f.workers[w],returned),old(inbox).live<=cap,
        !old(inbox).closed,!old(inbox).refusing,f.workers[w].live<cap,movable ==> directory,
        !f.jobs.contains_key(identity(w,(movable,future,serial))),
    ensures out==(serial,old(inbox).waiter),({
        let j=identity(w,(movable,future,serial));
        let after=evolve(f,j,Action::Admit);
        &&& allowed(f,cap as nat,j,Action::Admit)
        &&& consistent(after,cap as nat)
        &&& represents(*final(inbox),after.workers[w],0)
        &&& final(inbox).queue@==old(inbox).queue@.push((movable,future,serial))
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
    ensures queue_ids(w,q.remove(at)).no_duplicates(),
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
        Ghost(f):Ghost<Fleet>,Ghost(w):Ghost<nat>,Ghost(cap):Ghost<nat>,Ghost(returns):Ghost<usize>)
        ->(out:((bool,F,u64),bool))
    requires consistent(f,cap),f.workers.contains_key(w),
        represents(*old(inbox),f.workers[w],returns),!old(inbox).closed,old(inbox).queue.len()>0,
        if old(inbox).queue@[0].0 {directory && old(inbox).movable>0}
        else {old(inbox).movable<old(inbox).queue.len()},
    ensures out.0==old(inbox).queue@[0],out.1==(old(inbox).queue.len()>1),({
        let j=identity(w,out.0);
        let after=evolve(f,j,Action::Install(w));
        &&& allowed(f,cap,j,Action::Install(w))
        &&& consistent(after,cap)
        &&& represents(*final(inbox),after.workers[w],returns)
        &&& after.jobs[j].owner==w && after.jobs[j].local && !after.jobs[j].released
    }),
{
    let ghost q=old(inbox).queue@;
    let ghost j=identity(w,q[0]);
    proof {
        assert(queue_ids(w,q)[0]==j);
        assert(f.workers[w].queued.contains(j));
        assert(ties(f,w,j));
        assert(allowed(f,cap,j,Action::Install(w)));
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
        represents(*old(src),f.workers[victim as nat],stale),
        represents(*old(dst),f.workers[id as nat],returned),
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
            &&& represents(*final(src),after.workers[victim as nat],stale)
            &&& represents(*final(dst),after.workers[id as nat],0)
            &&& held_for_callback(after,j,id as nat)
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
        represents(physical,states[n as int].workers[lane],returned),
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
fn retire_closed<F,H>(dst:&mut Locked<F,H>,Ghost(states):Ghost<Seq<Fleet>>,
        Ghost(events):Ghost<Seq<(Job,Action)>>,Ghost(cap):Ghost<nat>,
        Ghost(j):Ghost<Job>,Ghost(w):Ghost<nat>,Ghost(at):Ghost<int>)
    requires states.len()==events.len()+1,consistent(states[0],cap),
        follows(states,events,cap),held_for_callback(states[0],j,w),
        forall|i:int|0<=i<events.len() ==> concurrent(j,events[i]),
        0<=at<states.len(),states[at].workers[w].closed,
        represents(*old(dst),states[events.len() as int].workers[w],0),
        old(dst).queue.len()<old(dst).live,
    ensures final(dst).closed,final(dst).live+1==old(dst).live,final(dst).queue@==old(dst).queue@,({
        let end=states[events.len() as int];
        let next=evolve(end,j,Action::Release);
        &&& consistent(next,cap)
        &&& represents(*final(dst),next.workers[w],0)
        &&& !allowed(next,cap,j,Action::Release)
        &&& forall|k:nat|k!=w && end.workers.contains_key(k) ==>
            #[trigger] next.workers[k]==end.workers[k]
    }),
{
    proof {
        let end=states[events.len() as int];
        callback_interval(states,events,cap,events.len(),j,w);
        assert(end.workers.contains_key(w));
        callback_excludes_fifo(states,events,cap,events.len(),j,w,w,*old(dst),0);
        retire_after_callback(states,events,cap,j,w,at);
        assert(ties(end,w,j));
        assert(end.workers[w].closed);
        assert(end.workers[w].queued.remove(j) =~= end.workers[w].queued);
    }
    let (posted,asked)=crate::live::post(false);
    posted.drain(&mut dst.live);
}
}

// A competing submitter may already have refilled the victim when an
// abort races the transfer callback. The moved job is never polled and
// the victim's replacement remains untouched by the destination release.
verus! {
spec fn aborted_claim(f:Fleet,j:Job)->Fleet {
    let a=evolve(f,j,Action::Local(Event::Wake,queue_ticket()));
    evolve(a,j,Action::Local(Event::Wake,take_ticket()))
}

#[verifier::spinoff_prover]
fn retire_requested<F,H,O>(dst:&mut Locked<F,H>,job:(bool,F,u64),observer:O,withdrawn:bool,
        Ghost(states):Ghost<Seq<Fleet>>,Ghost(events):Ghost<Seq<(Job,Action)>>,
        Ghost(cap):Ghost<nat>,Ghost(j):Ghost<Job>,Ghost(w):Ghost<nat>,Ghost(at):Ghost<int>,
        Ghost(other):Ghost<Job>)
        ->(out:(F,u64,Option<O>,Option<O>))
    requires states.len()==events.len()+1,consistent(states[0],cap),
        follows(states,events,cap),held_for_callback(states[0],j,w),
        forall|i:int|0<=i<events.len() ==> concurrent(j,events[i]),
        0<=at<events.len(),events[at]==(j,Action::Request),j==identity(j.home,job),
        j.home!=w,j!=other,states[events.len() as int].jobs.contains_key(other),
        states[events.len() as int].jobs[other].owner==j.home,
        represents(*old(dst),states[events.len() as int].workers[w],0),
        old(dst).queue.len()<old(dst).live,!old(dst).closed,
    ensures final(dst).live+1==old(dst).live,final(dst).queue@==old(dst).queue@,
        out.0==job.1,out.1==j.serial,
        if withdrawn {out.2==Some(observer) && out.3.is_none()}
        else {out.2.is_none() && out.3==Some(observer)},({
            let end=states[events.len() as int];
            let claimed=aborted_claim(end,j);
            let next=evolve(claimed,j,Action::Release);
            &&& consistent(next,cap)
            &&& represents(*final(dst),next.workers[w],0)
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
        abort_held(end,cap,j,w,other);
        assert(ties(end,w,j));
        assert(end.workers[w].queued.remove(j) =~= end.workers[w].queued);
    }
    let result=crate::live::aborted(job,observer,withdrawn);
    let (posted,asked)=crate::live::post(false);
    posted.drain(&mut dst.live);
    result
}
}
