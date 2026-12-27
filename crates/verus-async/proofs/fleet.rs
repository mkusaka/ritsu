// Inductive closure over arbitrarily many locked inboxes. See
// docs/worker-induction.md for the cuts and implementation assumptions.
#![allow(dead_code)]
include!("stealing.rs");

mod execution {
use super::{Job,Inbox,eligible,admit,remove,claim,receive};
include!("remote.rs");

verus! {
struct Record {
    owner: nat,
    local: bool,
    aborted: bool,
    released: bool,
    rights: Rights,
}

struct Fleet {
    workers: Map<nat,Inbox>,
    jobs: Map<Job,Record>,
}

spec fn fresh()->Rights {
    Rights { state:State::Queued, owed:1, queued:0, claimed:0, polling:0,
        cleanup:0, destroyed:0, written:0, available:0, consumed:0 }
}

spec fn sound(r:Record)->bool {
    &&& valid(r.rights)
    &&& !r.local && !r.released ==> r.rights==fresh()
    &&& r.released ==> r.rights.state==State::Terminal || r.rights.polling==1
    &&& r.rights.destroyed==1 ==> r.released
    &&& r.rights.written==1 ==> r.released
}

spec fn ties(f:Fleet,w:nat,j:Job)->bool {
    let member=f.jobs.contains_key(j) && f.jobs[j].owner==w && !f.jobs[j].released;
    &&& f.workers[w].held.contains(j)==member
    &&& f.workers[w].queued.contains(j)==(member && !f.jobs[j].local)
}

spec fn consistent(f:Fleet,cap:nat)->bool {
    &&& 0<cap<=usize::MAX
    &&& forall|w:nat| #[trigger] f.workers.contains_key(w) ==> (
        f.workers[w].worker==w && super::valid(f.workers[w],cap))
    &&& forall|j:Job| #[trigger] f.jobs.contains_key(j) ==> (
        sound(f.jobs[j]) && f.workers.contains_key(f.jobs[j].owner))
    &&& forall|w:nat,j:Job| f.workers.contains_key(w) ==> #[trigger] ties(f,w,j)
}

proof fn initial(workers:Set<nat>,cap:nat)
    requires 0<cap<=usize::MAX,
    ensures consistent(Fleet{
        workers:Map::new(workers,|w:nat|Inbox{
            worker:w,closed:false,live:0,held:Set::empty(),queued:Set::empty()}),
        jobs:Map::empty(),
    },cap),
{}

proof fn exclusive(f:Fleet,cap:nat,w:nat,v:nat)
    requires consistent(f,cap),w!=v,f.workers.contains_key(w),f.workers.contains_key(v),
    ensures f.workers[w].held.disjoint(f.workers[v].held),
{
    assert forall|j:Job| #[trigger] f.workers[w].held.contains(j) implies
        !f.workers[v].held.contains(j) by {
        assert(ties(f,w,j));
        assert(ties(f,v,j));
    }
}

enum Action {
    Admit,
    Install(nat),
    Request,
    Local(Event,Rights),
    Release,
    Stop(nat),
}

spec fn allowed(f:Fleet,cap:nat,j:Job,a:Action)->bool {
    let r=f.jobs[j];
    let s=f.workers[r.owner];
    match a {
        Action::Admit=> !f.jobs.contains_key(j) && f.workers.contains_key(j.home)
            && !f.workers[j.home].closed && f.workers[j.home].live<cap,
        Action::Stop(w)=>f.workers.contains_key(w),
        _=>f.jobs.contains_key(j) && match a {
            Action::Install(w)=> !r.released && !r.local && f.workers.contains_key(w)
                && if w==r.owner {!s.closed} else {eligible(s,f.workers[w],j,cap)},
            Action::Request=>true,
            Action::Local(e,t)=> {
                &&& r.local || r.released
                &&& dispatch(r.rights,e,t) || queue_or_join(r.rights,t)
                // An aborted registration skips user polling. A request
                // racing a previously authorized poll may lose to Ready.
                &&& e==Event::Begin && dispatch(r.rights,e,t) ==> !r.aborted
                &&& !r.released ==> t.written==0 && t.destroyed==0
                &&& r.released ==> !(e==Event::Pending && dispatch(r.rights,e,t))
            },
            Action::Release=> !r.released && (s.closed || r.rights.polling==1 || r.rights.cleanup==1 || (r.local && r.aborted && r.rights.claimed==1)),
            _=>false,
        },
    }
}

spec fn evolve(f:Fleet,j:Job,a:Action)->Fleet {
    let r=f.jobs[j];
    let s=f.workers[r.owner];
    let (workers,next)=match a {
        Action::Admit=>(f.workers.insert(j.home,admit(f.workers[j.home],j)),
            Record{owner:j.home,local:false,aborted:false,released:false,rights:fresh()}),
        Action::Install(w)=>(
            if w==r.owner {f.workers.insert(w,claim(s,j))}
            else {f.workers.insert(r.owner,remove(s,j)).insert(w,receive(f.workers[w],j))},
            Record{owner:if cfg!(forget_thief_control) {r.owner} else {w},local:true,..r}),
        Action::Request=>(f.workers,Record{aborted:true,..r}),
        Action::Local(_,t)=>(f.workers,Record{rights:t,..r}),
        Action::Release=>(f.workers.insert(r.owner,remove(s,j)),Record{
            released:true,rights:if r.rights.polling==1 {r.rights} else {owner_retire(r.rights)},..r}),
        Action::Stop(w)=>(f.workers.insert(w,Inbox{closed:true,..f.workers[w]}),r),
    };
    Fleet{workers,jobs:if a is Stop {f.jobs} else {f.jobs.insert(j,next)}}
}

proof fn preserve(f:Fleet,cap:nat,j:Job,a:Action)
    requires consistent(f,cap),allowed(f,cap,j,a),
    ensures consistent(evolve(f,j,a),cap),
{
    let g=evolve(f,j,a);
    let r=f.jobs[j];
    let s=f.workers[r.owner];
    match a {
        Action::Admit=>{
            assert(ties(f,j.home,j));
            super::admission(f.workers[j.home],j,cap);
            spawn();
        },
        Action::Install(w)=>{
            assert(ties(f,r.owner,j));
            if w==r.owner {super::local_claim(s,j,cap);}
            else {
                exclusive(f,cap,r.owner,w);
                super::transfer(s,f.workers[w],j,cap);
            }
        },
        Action::Local(e,t)=>{
            conservation(r.rights,t,e);
            if dispatch(r.rights,e,t) {apply_refines_dispatch(r.rights,e,t);}
        },
        Action::Release=>{
            assert(ties(f,r.owner,j));
            super::release(s,j,cap);
            if r.rights.polling!=1 {retire_invalidates_tickets(r.rights);}
        },
        _=>{},
    }
    assert forall |w:nat| #[trigger] g.workers.contains_key(w) implies
        g.workers[w].worker==w && super::valid(g.workers[w],cap) by {
        match a {Action::Stop(v)=>{if v==w {super::close(f.workers[w],f.workers[w],j,cap);}},_=>{}}
    }
    assert forall |k:Job| #[trigger] g.jobs.contains_key(k) implies
        sound(g.jobs[k]) && g.workers.contains_key(g.jobs[k].owner) by {
        if k==j {match a { Action::Local(e,t)=>{assert(sound(r));}, _=>{} }}
    }
    assert forall|w:nat,k:Job| g.workers.contains_key(w) implies #[trigger] ties(g,w,k) by {
        assert(ties(f,w,k));
        match a {Action::Install(v)=>{if v==w || r.owner==w {}}, _=>{}}
    }
}
proof fn no_reuse(f:Fleet,cap:nat,j:Job,a:Action,k:Job)
    requires consistent(f,cap),allowed(f,cap,j,a),f.jobs.contains_key(k),
    ensures ({
        let g=evolve(f,j,a);
        let r=f.jobs[k];
        let t=g.jobs[k];
        &&& g.jobs.contains_key(k) && !allowed(g,cap,k,Action::Admit)
        &&& r.aborted ==> t.aborted
        &&& r.local ==> t.local && r.owner==t.owner
        &&& r.released ==> t.released && !allowed(g,cap,k,Action::Release)
        &&& r.rights.destroyed<=t.rights.destroyed<=1
        &&& r.rights.written<=t.rights.written<=1
        &&& r.rights.consumed<=t.rights.consumed<=1
        &&& t.aborted ==> forall|u:Rights| #![trigger dispatch(t.rights,Event::Begin,u)]
            !allowed(g,cap,k,Action::Local(Event::Begin,u))
                || !dispatch(t.rights,Event::Begin,u)
    }),
{
    preserve(f,cap,j,a);
    if j==k {
        match a {
            Action::Local(e,t)=>conservation(f.jobs[k].rights,t,e),
            Action::Release=>{
                if f.jobs[k].rights.polling!=1 {retire_invalidates_tickets(f.jobs[k].rights);}
            },
            _=>{},
        }
    }
}

fn abort<W>(Ghost(f):Ghost<Fleet>,Ghost(cap):Ghost<nat>,Ghost(j):Ghost<Job>,
            worker:&mut Option<Option<W>>)->(out:Option<W>)
    requires consistent(f,cap),allowed(f,cap,j,Action::Request),
        f.jobs[j].aborted ==> old(worker).is_none(),
    ensures consistent(evolve(f,j,Action::Request),cap),
        evolve(f,j,Action::Request).jobs[j].aborted && final(worker).is_none(),
        out==match *old(worker) {Some(w)=>w,None=>None},
{
    proof { preserve(f,cap,j,Action::Request); }
    disarm(worker)
}

// At the cut after taking both locks and draining the destination's
// deferred returns, the executable counter updates agree with the transfer.
fn move_credit(Ghost(f): Ghost<Fleet>, Ghost(cap): Ghost<nat>,
        Ghost(j): Ghost<Job>, Ghost(w): Ghost<nat>, src: &mut usize, dst: &mut usize)
    requires consistent(f,cap), allowed(f,cap,j,Action::Install(w)),
        w!=f.jobs[j].owner,
        *old(src)==f.workers[f.jobs[j].owner].live, *old(dst)==f.workers[w].live,
    ensures ({
        let g=evolve(f,j,Action::Install(w));
        &&& consistent(g,cap) && g.jobs[j].owner==w
        &&& *final(src)==g.workers[f.jobs[j].owner].live && *final(dst)==g.workers[w].live
        &&& *final(src)+*final(dst)==*old(src)+*old(dst)
    }),
{
    proof {
        preserve(f,cap,j,Action::Install(w));
        exclusive(f,cap,f.jobs[j].owner,w);
        super::transfer(f.workers[f.jobs[j].owner],f.workers[w],j,cap);
    }
    transfer_live(src,dst);
}

// The destination closed while the successful thief was executing a
// notification. Account for the transferred credit at its new owner.
// The physical pending count can be drained later by that inbox.
#[verifier::spinoff_prover]
fn abandoned_transfer<R,W>(Ghost(f):Ghost<Fleet>,Ghost(cap):Ghost<nat>,Ghost(j):Ghost<Job>,
        Ghost(w):Ghost<nat>,src:&mut usize,dst:&mut usize,slot:&mut Slot<R,W>,cancelled:R)
        ->(out:Result<Option<W>,R>)
    requires consistent(f,cap),allowed(f,cap,j,Action::Install(w)),w!=f.jobs[j].owner,
        *old(src)==f.workers[f.jobs[j].owner].live,*old(dst)==f.workers[w].live,
        matches!(*old(slot),Slot::Waiting(_)),
    ensures *final(src)+1==*old(src),*final(dst)==*old(dst),
        *final(slot)==Slot::<R,W>::Finished(cancelled),
        out==match *old(slot) {Slot::Waiting(observer)=>Ok(observer),_=>Err(cancelled)},
        ({
            let moved=evolve(f,j,Action::Install(w));
            let stopped=evolve(moved,j,Action::Stop(w));
            let retired=evolve(stopped,j,Action::Release);
            &&& allowed(moved,cap,j,Action::Stop(w)) && allowed(stopped,cap,j,Action::Release)
            &&& consistent(retired,cap) && !allowed(retired,cap,j,Action::Release)
            &&& retired.jobs[j].owner==w && retired.jobs[j].released
            &&& retired.workers[w].live==*final(dst)
            &&& retired.workers[f.jobs[j].owner].live==*final(src)
            &&& tickets(retired.jobs[j].rights)+retired.jobs[j].rights.polling==0
            &&& retired.jobs[j].rights.cleanup==1
        }),
{
    let ghost previous=*slot;
    let ghost moved=evolve(f,j,Action::Install(w));
    let ghost stopped=evolve(moved,j,Action::Stop(w));
    let ghost retired=evolve(stopped,j,Action::Release);
    move_credit(Ghost(f),Ghost(cap),Ghost(j),Ghost(w),src,dst);
    proof {
        assert(sound(f.jobs[j]));
        assert(moved.jobs[j].rights==fresh());
        assert(*dst==*old(dst)+1);
        preserve(moved,cap,j,Action::Stop(w));
        preserve(stopped,cap,j,Action::Release);
        retire_invalidates_tickets(fresh());
        assert(retired.jobs[j].rights==owner_retire(fresh()));
    }
    if !cfg!(omit_destination_return_control) {
        let _=release_live(dst,None);
    }
    let mut worker=Some(None::<u8>);
    let (route,out)=resolve_pair(&mut worker,slot,cancelled);
    assert(route.is_none() && worker.is_none());
    proof {
        let t=cleanup_refines_sender_drop(fresh(),previous,cancelled,*slot,out);
        // The queue_or_join side discharges cleanup. No wake dispatch
        // is needed for this state change.
        assert(queue_or_join(retired.jobs[j].rights,t));
        let settle=Action::Local(Event::Wake,t);
        assert(allowed(retired,cap,j,settle));
        preserve(retired,cap,j,settle);
        let done=evolve(retired,j,settle);
        assert(done.jobs[j].rights.destroyed==1);
        assert(done.jobs[j].rights.written==1);
        assert(!allowed(done,cap,j,Action::Release));
    }
    out
}

// Receipt retirement means no further public read is possible. Probing
// the underlying slot a second time must still find no payload.
#[verifier::spinoff_prover]
fn consume_abandoned<R,W>(Ghost(f):Ghost<Fleet>,Ghost(cap):Ghost<nat>,Ghost(j):Ghost<Job>,
        Ghost(w):Ghost<nat>,src:&mut usize,dst:&mut usize,parent:Option<W>,cancelled:R)
        ->(out:(Option<W>,R))
    requires consistent(f,cap),allowed(f,cap,j,Action::Install(w)),w!=f.jobs[j].owner,
        *old(src)==f.workers[f.jobs[j].owner].live,*old(dst)==f.workers[w].live,
    ensures *final(src)+1==*old(src),*final(dst)==*old(dst),out==(parent,cancelled),
{
    let mut slot=Slot::Waiting(parent);
    let result=abandoned_transfer(Ghost(f),Ghost(cap),Ghost(j),Ghost(w),src,dst,&mut slot,cancelled);
    let Ok(observer)=result else {assert(false);unreachable!()};
    let (first,unused)=observe(&mut slot,None);
    assert(unused.is_none());
    let (stale,_)=observe(&mut slot,None);
    assert(stale==Slot::<R,W>::Taken && slot==Slot::<R,W>::Taken);
    let Slot::Finished(value)=first else {assert(false);unreachable!()};
    (observer,value)
}

// Matching a state here can generate the next state, which triggers
// the same quantifier again. Matching the event avoids that chain.
spec fn follows(states:Seq<Fleet>,events:Seq<(Job,Action)>,cap:nat)->bool {
        forall|i:int| 0<=i<events.len() ==> (
            allowed(states[i],cap,(#[trigger] events[i]).0,events[i].1)
            && states[i+1]==evolve(states[i],events[i].0,events[i].1))
}

proof fn trace(states:Seq<Fleet>,events:Seq<(Job,Action)>,cap:nat,n:nat)
    requires states.len()==events.len()+1, n<=events.len(), consistent(states[0],cap),
        follows(states,events,cap),
    ensures consistent(states[n as int],cap),
    decreases n,
{
    if n>0 {
        trace(states,events,cap,(n-1) as nat);
        let i=n-1;
        let (j,a)=events[i];
        assert(states[i+1]==evolve(states[i],j,a));
        preserve(states[i],cap,j,a);
    }
}


spec fn held_for_callback(f:Fleet,j:Job,w:nat)->bool {
    &&& f.jobs.contains_key(j)
    &&& f.jobs[j].local && f.jobs[j].owner==w && !f.jobs[j].released
    &&& f.jobs[j].rights==fresh()
}

spec fn concurrent(j:Job,step:(Job,Action))->bool {
    step.0!=j || step.1 is Stop || step.1 is Request
        || (cfg!(release_while_held_control) && step.1 is Release)
}

// During a returning vacancy callback no other thread may poll the
// transferred payload. Requests and closure are allowed at any point.
#[verifier::spinoff_prover]
proof fn callback_interval(states:Seq<Fleet>,events:Seq<(Job,Action)>,cap:nat,
        n:nat,j:Job,w:nat)
    requires states.len()==events.len()+1,n<=events.len(),consistent(states[0],cap),
        follows(states,events,cap),held_for_callback(states[0],j,w),
        forall|i:int|0<=i<n ==> concurrent(j,events[i]),
    ensures consistent(states[n as int],cap),held_for_callback(states[n as int],j,w),
        states[0].jobs[j].aborted ==> states[n as int].jobs[j].aborted,
        (forall|i:int|0<=i<n && (#[trigger] events[i])==(j,Action::Request)
            ==> states[n as int].jobs[j].aborted),
        (forall|i:int|0<=i<=n && (#[trigger] states[i]).workers[w].closed
            ==> states[n as int].workers[w].closed),
    decreases n,
{
    if n>0 {
        callback_interval(states,events,cap,(n-1) as nat,j,w);
        let i=n-1;
        let pre=states[i];
        let (k,a)=events[i];
        let post=states[i+1];
        assert(post==evolve(pre,k,a));
        assert(concurrent(j,events[i]));
        no_reuse(pre,cap,k,a,j);
        preserve(pre,cap,k,a);
        match a {
            Action::Stop(_)=>{},
            Action::Request=>{},
            _=>{assert(k!=j);}
        }
        assert forall|q:int|0<=q<n && (#[trigger] events[q])==(j,Action::Request)
                implies post.jobs[j].aborted by {
            if q<i {assert(pre.jobs[j].aborted);}
            else {assert(k==j && a==Action::Request);}
        }
        assert(pre.workers[w].closed ==> post.workers[w].closed);
        assert forall|k:int|0<=k<=n && (#[trigger] states[k]).workers[w].closed
                implies post.workers[w].closed by {
            if k<=i {assert(pre.workers[w].closed);}
        }
    }
}

#[verifier::spinoff_prover]
proof fn retire_after_callback(states:Seq<Fleet>,events:Seq<(Job,Action)>,cap:nat,
        j:Job,w:nat,at:int)
    requires states.len()==events.len()+1,consistent(states[0],cap),
        follows(states,events,cap),held_for_callback(states[0],j,w),
        forall|i:int|0<=i<events.len() ==> concurrent(j,events[i]),
        0<=at<states.len(),states[at].workers[w].closed,
    ensures ({
        let end=states[events.len() as int];
        let next=evolve(end,j,Action::Release);
        &&& allowed(end,cap,j,Action::Release)
        &&& consistent(next,cap) && next.jobs[j].owner==w
        &&& next.jobs[j].released && !allowed(next,cap,j,Action::Release)
        &&& next.jobs[j].rights==owner_retire(fresh())
        &&& next.workers[w].live+1==end.workers[w].live
    }),
{
    callback_interval(states,events,cap,events.len(),j,w);
    let end=states[events.len() as int];
    assert(end.workers[w].closed);
    assert(ties(end,w,j));
    super::release(end.workers[w],j,cap);
    preserve(end,cap,j,Action::Release);
}

spec fn queue_ticket()->Rights {
    Rights{owed:0,queued:1,..fresh()}
}
spec fn take_ticket()->Rights {
    Rights{queued:0,claimed:1,..queue_ticket()}
}

// The cancellation request is recorded while the callback still owns
// the moved entry. A different task may already occupy the source.
#[verifier::spinoff_prover]
proof fn abort_held(f:Fleet,cap:nat,j:Job,w:nat)
    requires consistent(f,cap),held_for_callback(f,j,w),f.jobs[j].aborted,
    ensures ({
        let a=evolve(f,j,Action::Local(Event::Wake,queue_ticket()));
        let b=evolve(a,j,Action::Local(Event::Wake,take_ticket()));
        let c=evolve(b,j,Action::Release);
        &&& consistent(c,cap)
        &&& allowed(b,cap,j,Action::Release)
        &&& c.workers[w].live+1==f.workers[w].live
        &&& c.workers[w].queued==f.workers[w].queued
        &&& c.workers[w].closed==f.workers[w].closed && c.workers[w].worker==w
        &&& forall|k:nat|k!=w && f.workers.contains_key(k) ==> #[trigger] c.workers[k]==f.workers[k]
        &&& forall|other:Job|other!=j && f.jobs.contains_key(other) ==> #[trigger] c.jobs[other]==f.jobs[other]
        &&& c.jobs[j].rights==owner_retire(take_ticket()) && c.jobs[j].released
        &&& !allowed(c,cap,j,Action::Release)
        &&& forall|u:Rights| #![trigger dispatch(take_ticket(),Event::Begin,u)]
            dispatch(take_ticket(),Event::Begin,u) ==> !allowed(b,cap,j,Action::Local(Event::Begin,u))
    }),
{
    let publish=Action::Local(Event::Wake,queue_ticket());
    let claim=Action::Local(Event::Wake,take_ticket());
    let a=evolve(f,j,publish);
    let b=evolve(a,j,claim);
    assert(queue_or_join(fresh(),queue_ticket()));
    preserve(f,cap,j,publish);
    assert(queue_or_join(queue_ticket(),take_ticket()));
    preserve(a,cap,j,claim);
    no_reuse(a,cap,j,claim,j);
    assert(ties(b,w,j));
    assert(b.workers[w].queued.remove(j) =~= b.workers[w].queued);
    super::release(b.workers[w],j,cap);
    preserve(b,cap,j,Action::Release);
}
}
}
