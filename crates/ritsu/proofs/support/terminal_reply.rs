// Generated in the linked worker module by scripts/vacancy-proof.py.
// The poll and destructor outcomes represent returning user callbacks.
mod terminal {
use super::super::{Action,Fleet,Job,Slot,release_action,consistent,follows,observe,
    owes_result,resolve_after_refill,resolve_pair,withdraw_pair,withdraw,disarm,Event,wake_interval,
    allowed,evolve,preserve,ties,resolution,polling_right,notified_right,
    joined_after_refill,complete_after_refill,cleared_right,taken_right,
    queue_or_join,released_local,owner_retire,take_ticket};
use super::{worker_plan,registration_plan,release_receipt};
use std::task::Poll;
use vstd::prelude::*;

// CLIENT_PANICS

verus! {
// CLIENT_SINK

enum Destination { Worker, Handle, Caller }

spec fn waiting_result(f:Fleet,j:Job,w:nat,cancelled:bool)->bool {
    if cancelled {
        released_local(f,j,w) && f.jobs[j].aborted && f.jobs[j].rights==owner_retire(take_ticket())
    } else {owes_result(f,j,w)}
}
spec fn settled(f:Fleet,j:Job)->Fleet {
    let r=f.jobs[j].rights;
    if r==polling_right() || r==notified_right() {
        let p=evolve(f,j,Action::Local(Event::Wake,resolution(r)));
        joined_after_refill(p,j)
    } else {
        let cleared=evolve(f,j,Action::Local(Event::Wake,cleared_right()));
        evolve(cleared,j,Action::Local(Event::Wake,taken_right()))
    }
}

// On withdrawal before publication there is no public Finished slot.
// Publication and disposal form one abstract step in that case. The
// concrete worker receives the rejected value in the same transition.
#[verifier::spinoff_prover]
proof fn consume_released(f:Fleet,cap:nat,j:Job,w:nat,other:Job,cancelled:bool)
    requires consistent(f,cap),f.workers[w].held.contains(other),
        waiting_result(f,j,w,cancelled) ||
        (!cancelled && released_local(f,j,w) && f.jobs[j].rights==notified_right()),
    ensures ({
        let done=settled(f,j);
        &&& consistent(done,cap) && done.workers==f.workers
        &&& done.jobs[other]==f.jobs[other] && done.jobs.contains_key(j) && done.jobs[j].released
        &&& done.jobs[j].rights==taken_right() && !allowed(done,cap,j,Action::Release)
    }),
{
    assert(ties(f,w,j));
    assert(j!=other);
    if cancelled {
        assert(owner_retire(take_ticket())!=polling_right());
        assert(queue_or_join(owner_retire(take_ticket()),cleared_right()));
        preserve(f,cap,j,Action::Local(Event::Wake,cleared_right()));
        let cleared=evolve(f,j,Action::Local(Event::Wake,cleared_right()));
        assert(queue_or_join(cleared_right(),taken_right()));
        preserve(cleared,cap,j,Action::Local(Event::Wake,taken_right()));
        return;
    }
    let r=f.jobs[j].rights;
    let p=evolve(f,j,Action::Local(Event::Wake,resolution(r)));
    assert(queue_or_join(r,resolution(r)));
    preserve(f,cap,j,Action::Local(Event::Wake,resolution(r)));
    complete_after_refill(p,j,other,cap);
}

#[verifier::spinoff_prover]
fn deliver<R,B,O>(worker:&mut Option<Option<B>>,result:R,observer:O,early:bool,late:bool,cancelled:bool,
        Ghost(states):Ghost<Seq<Fleet>>,Ghost(events):Ghost<Seq<(Job,Action)>>,
        Ghost(cap):Ghost<nat>,Ghost(j):Ghost<Job>,Ghost(w):Ghost<nat>,Ghost(other):Ghost<Job>)
        ->(out:(Option<B>,(Option<O>,Option<O>),Destination,R))
    requires states.len()==events.len()+1,
        consistent(states[0],cap),follows(states,events,cap),waiting_result(states[0],j,w,cancelled),
        forall|i:int|0<=i<events.len() ==> #[trigger] release_action(states[i],j,events[i]),
        states[events.len() as int].workers[w].held.contains(other),
    ensures final(worker).is_none(),out.0==match *old(worker) {Some(prior)=>prior,None=>None},
        out.1==if early {(Some(observer),None)} else {(None,Some(observer))},
        out.2==if early {Destination::Worker} else if late {Destination::Handle} else {Destination::Caller},
        out.3==result,({
            let done=settled(states[events.len() as int],j);
            &&& consistent(done,cap) && done.jobs[j].rights==taken_right()
            &&& !allowed(done,cap,j,Action::Release) && done.workers[w].held.contains(other)
        }),
{
    proof {
        wake_interval(states,events,events.len(),j,w,cap);
        consume_released(states[events.len() as int],cap,j,w,other,cancelled);
    }
    if early {
        let mut slot=Slot::<R,O>::Waiting(Some(observer));
        let (wake,prior)=withdraw_pair(worker,&mut slot);
        let Slot::Waiting(removed)=prior else {assert(false);unreachable!()};
        let (stale,rejected)=resolve_pair(worker,&mut slot,result);
        assert(stale.is_none() && slot==Slot::<R,O>::Taken);
        let Err(value)=rejected else {assert(false);unreachable!()};
        return (wake,(removed,None),Destination::Worker,value);
    }
    let (retired,parent,mut reply)=if cancelled {
        let mut slot=Slot::<R,O>::Waiting(Some(observer));
        let (prior,signal)=resolve_pair(worker,&mut slot,result);
        let Ok(wake)=signal else {assert(false);unreachable!()};
        (prior,wake,slot)
    } else {
        resolve_after_refill(worker,result,observer,
            Ghost(states),Ghost(events),Ghost(cap),Ghost(j),Ghost(w),Ghost(other))
    };
    let (first,dest)=if late {
        let (stale,prior)=withdraw_pair(worker,&mut reply);
        assert(stale.is_none());
        (prior,Destination::Handle)
    } else {
        let (prior,unused)=observe(&mut reply,None);
        (prior,Destination::Caller)
    };
    let (again,extra)=observe(&mut reply,None);
    assert(again==Slot::<R,O>::Taken);
    let Slot::Finished(owned)=first else {assert(false);unreachable!()};
    (retired,(None,parent),dest,owned)
}


// A terminal poll or cancelled PinnedDrop enters Submitted::settle. A replacement
// job can hold the released seat before the old observer gets its reply.
// Return cleanup tokens instead of invoking arbitrary Drop code here.
#[verifier::spinoff_prover]
fn settle_refilled<T,P,B,O>(worker:&mut Option<Option<B>>,live:&mut usize,observer:O,
        observed:Option<Result<Poll<T>,P>>,destruction:Result<(),P>,early:bool,late:bool,
        Ghost(states):Ghost<Seq<Fleet>>,Ghost(events):Ghost<Seq<(Job,Action)>>,
        Ghost(cap):Ghost<nat>,Ghost(j):Ghost<Job>,Ghost(w):Ghost<nat>,Ghost(other):Ghost<Job>)
        ->(out:(Option<B>,(Option<O>,Option<O>),Sink<T,P>,Destination))
    requires observed!=Some(Ok(Poll::Pending)),states.len()==events.len()+1,
        observed.is_none() ==> old(worker).is_none(),
        consistent(states[0],cap),follows(states,events,cap),waiting_result(states[0],j,w,observed.is_none()),
        *old(live)==states[0].workers[w].live+1,
        forall|i:int|0<=i<events.len() ==> #[trigger] release_action(states[i],j,events[i]),
        states[events.len() as int].workers[w].held.contains(other),
    ensures final(worker).is_none(),*final(live)+1==*old(live),
        out.0==match *old(worker) {Some(prior)=>prior,None=>None},
        out.1==if early {(Some(observer),None)} else {(None,Some(observer))},
        selected(out.2,observed,destruction),
        out.3==if early {Destination::Worker} else if late {Destination::Handle} else {Destination::Caller},
        consistent(settled(states[events.len() as int],j),cap),
        settled(states[events.len() as int],j).jobs[j].rights==taken_right(),
        settled(states[events.len() as int],j).workers[w].held.contains(other),
{
    let cancelled=observed.is_none();
    if cancelled {
        let plan=worker_plan(worker,false);
        assert(plan==Some(false));
    }
    // CLIENT_POLL
    // CLIENT_SETTLE
    let receipt=Sink{returned:true,result:Some(owned),rejected:displaced,extra:secondary};
    (retired,marks,receipt,destination)
}

// The same caller may see a panic in poll and in Drop. Keep both
// allocations linear through the refill, then consume each from the
// unique destination selected by the worker. The alternative branch
// returns a successful output displaced by a destructor panic.
#[verifier::spinoff_prover]
fn failure_owners<P,B,O>(worker:&mut Option<Option<B>>,live:&mut usize,observer:O,
        original:P,destructor:P,fail_poll:bool,early:bool,late:bool,
        Ghost(states):Ghost<Seq<Fleet>>,Ghost(events):Ghost<Seq<(Job,Action)>>,
        Ghost(cap):Ghost<nat>,Ghost(j):Ghost<Job>,Ghost(w):Ghost<nat>,Ghost(other):Ghost<Job>)
        ->(out:(P,P,Destination,Option<B>,(Option<O>,Option<O>)))
    requires states.len()==events.len()+1,
        consistent(states[0],cap),follows(states,events,cap),owes_result(states[0],j,w),
        *old(live)==states[0].workers[w].live+1,
        forall|i:int|0<=i<events.len() ==> #[trigger] release_action(states[i],j,events[i]),
        states[events.len() as int].workers[w].held.contains(other),
    ensures *final(live)+1==*old(live),final(worker).is_none(),
        out.0==if fail_poll {original} else {destructor},
        out.1==if fail_poll {destructor} else {original},
        out.2==if early {Destination::Worker} else if late {Destination::Handle} else {Destination::Caller},
        out.3==match *old(worker) {Some(prior)=>prior,None=>None},
        out.4==if early {(Some(observer),None)} else {(None,Some(observer))},
        settled(states[events.len() as int],j).jobs[j].rights==taken_right(),
        settled(states[events.len() as int],j).workers[w].held.contains(other),
{
    let first=super::Storage::create(original);
    let second=super::Storage::create(destructor);
    let outcome=if fail_poll {Err(first)} else {Ok(Poll::Ready(first))};
    let (retired,marks,sink,who)=settle_refilled(worker,live,observer,Some(outcome),Err(second),
        early,late,Ghost(states),Ghost(events),Ghost(cap),Ghost(j),Ghost(w),Ghost(other));
    let Some(Err(Some(primary)))=sink.result else {assert(false);unreachable!()};
    let (poll_value,cleanup_value)=if fail_poll {
        assert(sink.rejected.is_none());
        (primary,sink.extra.unwrap())
    } else {
        assert(sink.extra.is_none());
        let Some(Ok(displaced))=sink.rejected else {assert(false);unreachable!()};
        (displaced,primary)
    };
    let (a,left)=poll_value.clear(Ghost(original));
    let (b,right)=cleanup_value.clear(Ghost(destructor));
    left.reclaim();
    right.reclaim();
    if fail_poll {(a,b,who,retired,marks)} else {(b,a,who,retired,marks)}
}

spec fn cancelled_cut(f:Fleet,j:Job,asked_early:bool)->Fleet {
    evolve(super::claimed_local(super::delivered(f,j,asked_early),j),j,Action::Release)
}

// A request owns the wake on either side of Pending. The resulting
// claim goes directly to pinned drop. Its returned seat may be reused
// before the observer sees cancellation or the destructor's panic.
#[verifier::spinoff_prover]
fn pending_cleanup<P,B,O>(worker:&mut Option<Option<B>>,live:&mut usize,observer:O,
        stack:Vec<(bool,Option<B>)>,destruction:Result<(),P>,asked_early:bool,early:bool,late:bool,
        Ghost(f):Ghost<Fleet>,Ghost(states):Ghost<Seq<Fleet>>,Ghost(events):Ghost<Seq<(Job,Action)>>,
        Ghost(cap):Ghost<nat>,Ghost(j):Ghost<Job>,Ghost(w):Ghost<nat>,Ghost(other):Ghost<Job>)
        ->(out:(Option<B>,(Option<O>,Option<O>),Sink<(),P>,Destination,Vec<B>))
    requires consistent(f,cap),super::running_owner(f,j,w),!f.jobs[j].aborted,
        stack.len()>0 ==> !f.workers[w].closed,
        old(worker).is_some(),old(worker).unwrap().is_some(),*old(live)==f.workers[w].live,
        states.len()==events.len()+1,states[0]==cancelled_cut(f,j,asked_early),
        follows(states,events,cap),
        forall|i:int|0<=i<events.len() ==> #[trigger] release_action(states[i],j,events[i]),
        states[events.len() as int].workers[w].held.contains(other),
    ensures final(worker).is_none(),*final(live)+1==*old(live),out.0.is_some(),
        out.4@.push(out.0.unwrap())==registrations(old(worker).unwrap().unwrap(),stack@,stack.len() as nat),
        stack.len()==0 ==> out.0==old(worker).unwrap(),
        out.1==if early {(Some(observer),None)} else {(None,Some(observer))},
        out.2.result==Some(Err(destruction.err())),out.2.extra.is_none(),
        out.3==if early {Destination::Worker} else if late {Destination::Handle} else {Destination::Caller},
        cancelled_cut(f,j,true)==cancelled_cut(f,j,false),
        settled(states[events.len() as int],j).jobs[j].rights==taken_right(),
        settled(states[events.len() as int],j).workers[w].held.contains(other),
{
    let retired=if stack.is_empty() {Vec::new()} else {
        rearm_all(worker,stack,Ghost(f),Ghost(cap),Ghost(j),Ghost(w))
    };
    let signal=super::request_across_pending(worker,asked_early,Ghost(f),Ghost(cap),Ghost(j),Ghost(w));
    proof {
        let held=super::delivered(f,j,asked_early);
        let repeat=evolve(held,j,Action::Request);
        assert(repeat.jobs[j]==held.jobs[j]);
        assert(repeat.jobs =~= held.jobs);
        assert(repeat==held);
        super::cancel_install(held,j,w,cap,early);
        assert(waiting_result(states[0],j,w,true));
    }
    let (prior,marks,sink,who)=settle_refilled::<(),P,B,O>(worker,live,observer,None,destruction,
        early,late,Ghost(states),Ghost(events),Ghost(cap),Ghost(j),Ghost(w),Ghost(other));
    assert(prior.is_none());
    (signal,marks,sink,who,retired)
}

// A detached owner leaves the worker armed. A compact cancellation
// handle keeps its small relay alive until the terminal wake runs.
enum Subscription<O,K> {
    Parent(O),
    Keep(K),
}

fn detach_slot<R,H>(slot:&mut Slot<R,H>,relay:Option<H>)->(out:(Slot<R,H>,Option<H>))
    ensures out.0==*old(slot),
        match *old(slot) {
            Slot::Waiting(_)=>out.1.is_none() && *final(slot)==match relay {
                Some(keep)=>Slot::<R,H>::Waiting(Some(keep)),
                None=>Slot::<R,H>::Taken,
            },
            _=>out.1==relay && *final(slot)==Slot::<R,H>::Taken,
        },
{
    // CLIENT_DETACH
}

fn wake_detached<R,H>(slot:&mut Slot<R,H>)->(out:Slot<R,H>)
    ensures out==*old(slot),*final(slot)==Slot::<R,H>::Taken,
{
    // CLIENT_WAKE_DETACHED
}

#[verifier::spinoff_prover]
fn detach_delivery<T,B,O,K>(value:T,wake:B,parent:O,relay:Option<K>,before:bool,abort:bool)
        ->(out:(T,Option<B>,Option<B>,O,Option<K>))
    ensures out.0==value,out.3==parent,out.4==relay,
        if before && abort {out.1==Some(wake) && out.2.is_none()}
        else {out.1.is_none() && out.2==Some(wake)},
{
    let payload=super::Storage::create(value);
    let mut worker=Some(Some(wake));
    let mut slot=Slot::Waiting(Some(Subscription::Parent(parent)));
    let keep=match relay {Some(k)=>Some(Subscription::Keep(k)),None=>None};
    let (owned,signalled,retired,original,closed)=if before {
        let (prior,unused)=detach_slot(&mut slot,keep);
        assert(unused.is_none());
        let Slot::Waiting(Some(Subscription::Parent(old)))=prior else {assert(false);unreachable!()};
        let signal=if abort {disarm(&mut worker)} else {None};
        if abort {
            let repeat=disarm(&mut worker);
            assert(repeat.is_none());
        }
        let (stale,notice)=resolve_pair(&mut worker,&mut slot,payload);
        match notice {
            Err(rejected)=>{assert(relay.is_none());(rejected,signal,stale,old,None)},
            Ok(Some(Subscription::Keep(token)))=>{
                let prior=wake_detached(&mut slot);
                let Slot::Finished(output)=prior else {assert(false);unreachable!()};
                (output,signal,stale,old,Some(token))
            },
            _=>{assert(false);unreachable!()}
        }
    } else {
        let (stale,notice)=resolve_pair(&mut worker,&mut slot,payload);
        let Ok(Some(Subscription::Parent(old)))=notice else {assert(false);unreachable!()};
        let (prior,unused)=detach_slot(&mut slot,keep);
        let Slot::Finished(output)=prior else {assert(false);unreachable!()};
        let token=match unused {
            Some(Subscription::Keep(token))=>Some(token),
            None=>None,
            _=>{assert(false);unreachable!()}
        };
        let signal=if abort {disarm(&mut worker)} else {None};
        (output,signal,stale,old,token)
    };
    let again=withdraw(&mut slot);
    assert(again==Slot::<super::Storage<T>,Subscription<O,K>>::Taken && worker.is_none());
    let (output,clear)=owned.clear(Ghost(value));
    clear.reclaim();
    (output,signalled,retired,original,closed)
}

// One detach settles the old result while a new job occupies its
// capacity. Later calls through stale handles have no live reservation.
#[verifier::spinoff_prover]
fn detached_lifetime<T,B,O,K>(value:T,wake:B,parent:O,relay:Option<K>,before:bool,abort:bool,
        Ghost(states):Ghost<Seq<Fleet>>,Ghost(events):Ghost<Seq<(Job,Action)>>,
        Ghost(tail):Ghost<Seq<Fleet>>,Ghost(later):Ghost<Seq<(Job,Action)>>,
        Ghost(cap):Ghost<nat>,Ghost(j):Ghost<Job>,Ghost(w):Ghost<nat>,Ghost(other):Ghost<Job>)
        ->(out:(T,Option<B>,Option<B>,O,Option<K>))
    requires states.len()==events.len()+1,consistent(states[0],cap),
        follows(states,events,cap),owes_result(states[0],j,w),
        forall|i:int|0<=i<events.len() ==> #[trigger] release_action(states[i],j,events[i]),
        states.last().workers[w].held.contains(other),states.last().jobs[j].aborted==(before && abort),
        abort ==> before,
        tail.len()==later.len()+1,tail[0]==settled(states.last(),j),follows(tail,later,cap),
    ensures out.0==value,out.3==parent,out.4==relay,
        if states.last().jobs[j].aborted {out.1==Some(wake) && out.2.is_none()}
        else {out.1.is_none() && out.2==Some(wake)},
        states.last().jobs[j].aborted==(states[0].jobs[j].aborted
            || super::super::requested_during(events,events.len(),j)),
        tail[0].workers==states.last().workers,tail[0].jobs[other]==states.last().jobs[other],
        consistent(tail.last(),cap),tail.last().jobs[j].rights==taken_right(),
        !allowed(tail.last(),cap,j,Action::Release),!allowed(tail.last(),cap,j,Action::Admit),
        forall|d:nat| #[trigger] tail.last().workers.contains_key(d) ==>
            !tail.last().workers[d].held.contains(j) && !tail.last().workers[d].queued.contains(j),
{
    proof {
        assert(states.last()==states[events.len() as int]);
        assert(tail.last()==tail[later.len() as int]);
        wake_interval(states,events,events.len(),j,w,cap);
        consume_released(states.last(),cap,j,w,other,false);
        super::super::settled_history(tail,later,later.len(),j,cap);
    }
    detach_delivery(value,wake,parent,relay,before,abort)
}

// Keep the public discriminant and recovery code. Project the owned
// boxed mutex to a single cell holding the concrete panic payload.
enum Reason<P> {
    Cancelled,
    Panic(super::Storage<P>),
}
struct JoinError<P>(Reason<P>);

impl<P> JoinError<P> {
    spec fn contains(&self,expected:Option<P>)->bool {
        match self.0 {
            Reason::Cancelled=>expected.is_none(),
            Reason::Panic(storage)=>expected.is_some() && storage.owns(expected),
        }
    }

    fn cancelled()->(out:Self)
        ensures out.contains(None),
    {
        // ERROR_CANCELLED
    }

    fn panic(payload:P)->(out:Self)
        ensures out.contains(Some(payload)),
    {
        // ERROR_PANIC
    }

    fn is_cancelled(&self)->(out:bool)
        ensures out==(self.0 is Cancelled),
    {
        // ERROR_KIND
    }

    fn is_panic(&self)->(out:bool)
        ensures out==(self.0 is Panic),
    {
        // ERROR_STATUS
    }

    fn try_into_panic(self,Ghost(expected):Ghost<Option<P>>)->(out:Result<P,Self>)
        requires self.contains(expected),
        ensures match out {
            Ok(payload)=>expected==Some(payload),
            Err(error)=>expected.is_none() && error==self,
        },
    {
        // ERROR_EXTRACT
    }
}

spec fn stores<T,P>(wrapped:Result<T,JoinError<P>>,expected:Result<T,Option<P>>)->bool {
    match (wrapped,expected) {
        (Ok(a),Ok(b))=>a==b,
        (Err(error),Err(payload))=>error.contains(payload),
        _=>false,
    }
}

fn enclose<T,P>(value:Result<T,Option<P>>)->(out:Result<T,JoinError<P>>)
    ensures stores(out,value),
{
    match value {
        Ok(v)=>Ok(v),
        Err(None)=>Err(JoinError::cancelled()),
        Err(Some(p))=>Err(JoinError::panic(p)),
    }
}

// Detached cleanup releases the same resource but never calls a
// public extraction method on behalf of the absent user.
fn recover<T,P>(wrapped:Result<T,JoinError<P>>,discarded:bool,Ghost(expected):Ghost<Result<T,Option<P>>>)
        ->(out:Result<T,Option<P>>)
    requires stores(wrapped,expected),
    ensures out==expected,
{
    match wrapped {
        Ok(value)=>Ok(value),
        Err(error)=>{
            let ghost payload=match expected {Err(p)=>p,Ok(_)=>None};
            if discarded {
                match error.0 {
                    Reason::Cancelled=>Err(None),
                    Reason::Panic(storage)=>{
                        let (original,freed)=storage.clear(Ghost(payload.unwrap()));
                        freed.reclaim();
                        Err(Some(original))
                    }
                }
            } else {
                let failed=error.is_panic();
                match error.try_into_panic(Ghost(payload)) {
                    Err(cancelled)=>{assert(!failed && cancelled==error);Err(None)},
                    Ok(panic)=>{assert(failed);Err(Some(panic))}
                }
            }
        }
    }
}

// The input is a stack of poll outcomes. A turn that reuses a waker
// adds no ownership. A changed waker replaces the active one, which
// moves to the ordered retirement list.
spec fn registrations<B>(first:B,stack:Seq<(bool,Option<B>)>,n:nat)->Seq<B>
    recommends n<=stack.len(),
    decreases n,
{
    if n==0 {seq![first]} else {
        let prior=registrations(first,stack,(n-1) as nat);
        match stack[stack.len()-n].1 {Some(wake)=>prior.push(wake),None=>prior}
    }
}

#[verifier::spinoff_prover]
fn rearm_all<B>(worker:&mut Option<Option<B>>,mut stack:Vec<(bool,Option<B>)>,
        Ghost(run):Ghost<Fleet>,Ghost(cap):Ghost<nat>,Ghost(j):Ghost<Job>,Ghost(w):Ghost<nat>)
        ->(retired:Vec<B>)
    requires consistent(run,cap),super::running_owner(run,j,w),!run.jobs[j].aborted,
        !run.workers[w].closed,old(worker).is_some(),old(worker).unwrap().is_some(),
    ensures final(worker).is_some(),final(worker).unwrap().is_some(),
        retired@.push(final(worker).unwrap().unwrap())==
            registrations(old(worker).unwrap().unwrap(),stack@,stack.len() as nat),
{
    let ghost first=worker.unwrap().unwrap();
    let ghost inputs=stack@;
    let mut prior=Vec::<B>::new();
    while !stack.is_empty()
        invariant
            consistent(run,cap),super::running_owner(run,j,w),!run.jobs[j].aborted,!run.workers[w].closed,
            worker.is_some(),worker.unwrap().is_some(),
            stack.len()<=inputs.len(),prior.len()+stack.len()<=inputs.len(),
            forall|i:int|0<=i<stack.len() ==> #[trigger] stack@[i]==inputs[i],
            prior@.push(worker.unwrap().unwrap())==
                registrations(first,inputs,(inputs.len()-stack.len()) as nat),
        decreases stack.len(),
    {
        let ghost n=(inputs.len()-stack.len()) as nat;
        let ghost pre=stack@;
        let ghost active=worker.unwrap().unwrap();
        assert(pre[pre.len()-1]==inputs[pre.len()-1]);
        let (early,replace)=stack.pop().unwrap();
        let (started,obsolete)=super::repoll(worker,replace,early,Ghost(run),Ghost(j),Ghost(w),Ghost(cap));
        assert(started);
        assert(inputs[inputs.len()-(n+1)]==(early,replace));
        assert forall|i:int|0<=i<stack.len() implies #[trigger] stack@[i]==inputs[i] by {
            assert(pre[i]==inputs[i]);
        }
        if let Some(old)=obsolete {
            assert(old==active && replace.is_some());
            prior.push(old);
        }
        assert(prior@.push(worker.unwrap().unwrap())==registrations(first,inputs,n+1));
    }
    prior
}

// The old observer is already armed and will_wake is false. There are
// two lock intervals. A terminal worker may run while the clone is made,
// otherwise dropping the displaced observer can synchronously abort.
#[verifier::spinoff_prover]
fn replacement<H,B,O,R>(handle:&mut Option<H>,worker:&mut Option<Option<B>>,
        slot:&mut Slot<R,O>,candidate:O,during_clone:Option<R>)
        ->(out:(Option<H>,Option<B>,Option<O>,Option<O>,Option<R>,bool))
    requires old(handle).is_some(),old(worker).is_some(),
        match *old(slot) {Slot::Waiting(Some(_))=>true,_=>false},
    ensures final(worker).is_none(),out.1==old(worker).unwrap(),
        out.2==match *old(slot) {Slot::Waiting(before)=>before,_=>None},
        out.4==during_clone,out.5==during_clone.is_some(),
        match during_clone {
            Some(_)=>final(handle).is_none() && out.0==*old(handle)
                && *final(slot)==Slot::<R,O>::Taken && out.3==Some(candidate),
            None=>*final(handle)==*old(handle) && out.0.is_none()
                && *final(slot)==Slot::<R,O>::Waiting(Some(candidate)) && out.3.is_none(),
        },
{
    let same=false;
    // PROBE_PLAN
    assert(!keep && register);
    let (route,signalled)=if let Some(result)=during_clone {
        let (obsolete,signal)=resolve_pair(worker,slot,result);
        let Ok(prior)=signal else {assert(false);unreachable!()};
        (obsolete,prior)
    } else {(None,None)};
    let wake=Some(candidate);
    // PROBE_OBSERVE
    match previous {
        Slot::Waiting(observer)=>{
            let cancel=disarm(worker);
            (released,cancel,observer,unused,None,false)
        },
        Slot::Finished(result)=>(released,route,signalled,unused,Some(result),true),
        Slot::Taken=>{assert(false);unreachable!()},
    }
}

// Consume both outcomes of the clone race. Even if retiring the old
// observer requests cancellation, a running poll may publish a result.
#[verifier::spinoff_prover]
fn replacement_receipt<T,B,O,H>(value:T,route:B,original:O,candidate:O,handle:H,during:bool)
        ->(out:(T,B,Option<O>,Option<O>,Option<O>,H))
    ensures out.0==value,out.1==route,out.5==handle,
        if during {
            out.2.is_none() && out.3==Some(original) && out.4==Some(candidate)
        } else {
            out.2==Some(original) && out.3==Some(candidate) && out.4.is_none()
        },
{
    let payload=super::Storage::create(value);
    let ghost ptr=payload.ptr;
    let mut ticket=Some(handle);
    let mut worker=Some(Some(route));
    let mut slot=Slot::<super::Storage<T>,O>::Waiting(Some(original));
    let (body,wake,retired,signal,unused,released)=if during {
        let (old,b,called,spare,result,ready)=
            replacement(&mut ticket,&mut worker,&mut slot,candidate,Some(payload));
        assert(ready);
        (result.unwrap(),b.unwrap(),None,called,spare,old.unwrap())
    } else {
        let (old,b,removed,spare,result,ready)=
            replacement(&mut ticket,&mut worker,&mut slot,candidate,None);
        assert(!ready && result.is_none() && old.is_none());
        let (keep,register)=registration_plan(&slot,true);
        assert(keep && !register);
        let (again,notice)=resolve_pair(&mut worker,&mut slot,payload);
        assert(again.is_none());
        let Ok(called)=notice else {assert(false);unreachable!()};
        let (keep,register)=registration_plan(&slot,false);
        assert(!keep && !register);
        let (previous,extra)=observe(&mut slot,None);
        let old=release_receipt(&mut ticket,&previous);
        assert(extra.is_none());
        let Slot::Finished(output)=previous else {assert(false);unreachable!()};
        (output,b.unwrap(),removed,called,spare,old.unwrap())
    };
    assert(worker.is_none() && ticket.is_none() && body.ptr==ptr);
    let stale=withdraw(&mut slot);
    assert(stale==Slot::<super::Storage<T>,O>::Taken);
    let (owned,clear)=body.clear(Ghost(value));
    clear.reclaim();
    (owned,wake,retired,signal,unused,released)
}

enum Observation<O> {Live, Withdrawn, Detached(Option<O>)}

spec fn expected_routes<O>(observer:Option<O>,mode:Observation<O>)->(Option<O>,Option<O>) {
    match mode {
        Observation::Live=>(None,observer),
        Observation::Withdrawn=>(observer,None),
        Observation::Detached(relay)=>(observer,relay),
    }
}

// No worker waker is armed before the first user poll.
#[verifier::spinoff_prover]
fn unstarted_delivery<P,O>(result:Result<(),Option<P>>,observer:Option<O>,cancelled:bool,mode:Observation<O>)
        ->(out:(Result<(),Option<P>>,Option<O>,Option<O>))
    ensures out.0==result,
        (out.1,out.2)==expected_routes(observer,mode),
{
    let mut worker=if cancelled {None} else {Some(None::<()>)};
    let mut slot=Slot::<Result<(),JoinError<P>>,O>::Waiting(observer);
    let (previous,discarded,keep)=match mode {
        Observation::Live=>(None,false,false),
        Observation::Withdrawn=>{
            let (wake,prior)=withdraw_pair(&mut worker,&mut slot);
            assert(wake.is_none());
            let Slot::Waiting(removed)=prior else {assert(false);unreachable!()};
            (removed,true,false)
        },
        Observation::Detached(relay)=>{
            let compact=relay.is_some();
            let (prior,unused)=detach_slot(&mut slot,relay);
            assert(unused.is_none());
            let Slot::Waiting(removed)=prior else {assert(false);unreachable!()};
            (removed,true,compact)
        },
    };
    let ghost expected=result;
    let wrapped=enclose(result);
    let (route,signal)=resolve_pair(&mut worker,&mut slot,wrapped);
    assert(route.is_none() && worker.is_none());
    let (issued,received)=match signal {
        Ok(parent)=>{
            let prior=if keep {
                wake_detached(&mut slot)
            } else {
                let (ready,unused)=observe(&mut slot,None);
                ready
            };
            let Slot::Finished(payload)=prior else {assert(false);unreachable!()};
            (parent,payload)
        },
        Err(payload)=>(None,payload),
    };
    assert(slot==Slot::<Result<(),JoinError<P>>,O>::Taken);
    let value=recover(received,discarded,Ghost(expected));
    (value,previous,issued)
}

// Consume a typed token from the closed fleet's retirement log.
// The fleet has already accounted for the release of its reservation.
#[verifier::spinoff_prover]
fn unstarted_result<F,P,O>(tokens:&mut Vec<(bool,super::Storage<F>,u64)>,at:usize,
        destruction:Result<(),P>,observer:Option<O>,cancelled:bool,mode:Observation<O>,Ghost(original):Ghost<F>,
        Ghost(source):Ghost<Seq<(bool,super::Storage<F>,u64)>>,Ghost(order):Ghost<Seq<usize>>)
        ->(out:(u64,F,Sink<(),P>,Option<O>,Option<O>))
    requires super::super::retirement_log(source,order,old(tokens)@),at<old(tokens).len(),
        old(tokens)@[at as int].1.owns(Some(original)),
    ensures final(tokens)@==old(tokens)@.remove(at as int),out.1==original,
        selected(out.2,None,destruction),
        (out.3,out.4)==expected_routes(observer,mode),
        ({
            let before=super::super::pending_batch(source,order,at as nat);
            let packet=before[order[at as int] as int];
            &&& packet.1.owns(Some(original))
            &&& packet.2==out.0
        }),
{
    assert(super::super::retirement_entry(source,order,old(tokens)@,at as int));
    let (_policy,storage,serial)=tokens.remove(at);
    let mut panics=Panics{caught:false,reported:None,later:None};
    let value=None::<()>;
    // CLOSE_SETTLE
    let (owned,removed,issued)=unstarted_delivery(result,observer,cancelled,mode);
    let sink=Sink{returned:true,result:Some(owned),rejected:rejected,extra:panics.later};
    (serial,body,sink,removed,issued)
}

// Select any one destructor position in a nonempty detached queue.
// The linked drain determines its packet. Keep the other retirement
// tokens available for their own callbacks without cloning them.
type Retired<F>=(bool,super::Storage<F>,u64);

#[verifier::spinoff_prover]
fn close_to_receipt<F,H,P,O>(lane:&mut crate::Locked<super::Storage<F>,H>,
        q:&mut super::AdmissionDeque<Retired<F>>,order:&Vec<usize>,drains:&Vec<bool>,count:usize,armed:bool,
        at:usize,destruction:Result<(),P>,observer:Option<O>,cancelled:bool,mode:Observation<O>,
        Ghost(original):Ghost<F>,Ghost(run):Ghost<Fleet>,Ghost(w):Ghost<nat>,Ghost(cap):Ghost<nat>,
        Ghost(s):Ghost<Seq<usize>>,Ghost(f):Ghost<Seq<usize>>,Ghost(m):Ghost<Seq<usize>>)
        ->(out:(Vec<Retired<F>>,bool,Ghost<Fleet>,(u64,F,Sink<(),P>,Option<O>,Option<O>),Ghost<Seq<Retired<F>>>))
    requires consistent(run,cap),run.workers.contains_key(w),super::realizes(old(q),s,f,m,w),
        super::super::retiring(*old(lane),super::items(old(q),s),run.workers[w],count),
        order.len()==s.len(),at<order.len(),
        forall|i:int| 0<=i<order.len() ==> #[trigger] order@[i]<order.len()-i,
        ({
            let before=super::super::pending_batch(super::items(old(q),s),order@,at as nat);
            &&& order@[at as int]<before.len()
            &&& before[order@[at as int] as int].1.owns(Some(original))
        }),
    ensures out.0.len()+1==s.len(),out.1==armed,
        super::super::retirement_log(super::items(old(q),s),order@,out.4@),
        out.4@.len()==s.len(),out.0@==out.4@.remove(at as int),
        out.3.0==out.4@[at as int].2,out.3.1==original,selected(out.3.2,None,destruction),
        (out.3.3,out.3.4)==expected_routes(observer,mode),
        final(lane).live+count+s.len()==old(lane).live,
        consistent(out.2@,cap),out.2@.workers.contains_key(w),out.2@.workers[w].queued.is_empty(),
        final(q).len==0,
        forall|i:int| 0<=i<final(q).cells.len() ==> (#[trigger] final(q).cells[i].value).is_none(),
{
    let ghost source=super::items(q,s);
    let (mut tokens,asked,last)=super::closed_links(lane,q,order,drains,count,armed,
        Ghost(run),Ghost(w),Ghost(cap),Ghost(s),Ghost(f),Ghost(m));
    let ghost all=tokens@;
    assert(super::super::retirement_entry(source,order@,all,at as int));
    let receipt=unstarted_result(&mut tokens,at,destruction,observer,cancelled,mode,
        Ghost(original),Ghost(source),Ghost(order@));
    (tokens,asked,last,receipt,Ghost(all))
}

// Construct a complete one-job witness from the empty fleet, without
// assuming a linked representation, a retirement trace or an allocation.
#[verifier::spinoff_prover]
fn issue_and_close<F,H,P,O>(body:F,serial:u64,waiter:Option<H>,destruction:Result<(),P>,
        observer:Option<O>,cancelled:bool,mode:Observation<O>,Ghost(w):Ghost<nat>)
        ->(out:(Option<H>,u64,F,Sink<(),P>,Option<O>,Option<O>))
    ensures out.0==waiter,out.1==serial,out.2==body,selected(out.3,None,destruction),
        (out.4,out.5)==expected_routes(observer,mode),
{
    let ghost empty=Seq::<usize>::empty();
    let ghost start=super::boot(w,w);
    let ghost job=super::identity(w,(false,(),serial));
    let ghost admitted=evolve(start,job,Action::Admit);
    let ghost stopped=evolve(admitted,job,Action::Stop(w));
    proof {
        super::initial(Set::<nat>::empty().insert(w).insert(w),1);
        assert(consistent(start,1));
    }
    let ghost original=body;
    let storage=super::Storage::create(body);
    let mut q=super::start(Ghost(w));
    let mut live=0usize;
    let handle=super::offer_unit(&mut q,&mut live,storage,serial,
        Ghost(start),Ghost(w),Ghost(empty));
    let ghost slots=super::unit_slot();
    proof {
        assert(consistent(admitted,1));
        preserve(admitted,1,job,Action::Stop(w));
    }
    // The queue field is represented by q. The empty Vec is the
    // placeholder left in the lane after the detached move.
    let mut lane=crate::Locked::<super::Storage<F>,H>{
        refusing:false,closed:false,live:live,movable:0,queue:Vec::new(),
        waiter:waiter,work:true,idle:false,
    };
    let wake=super::super::stop_entry(&mut lane);
    let mut detached=super::start(Ghost(w));
    std::mem::swap(&mut q,&mut detached);
    let mut order=Vec::new();
    order.push(0usize);
    proof {
        assert(q.len==0);
        assert(super::carries(&detached,slots,empty,empty,admitted,w,1,0));
        let packets=super::items(&detached,slots);
        assert(packets[0]==(false,storage,handle));
        assert(super::super::retiring(lane,packets,stopped.workers[w],0));
        assert(super::super::pending_batch(packets,order@,0)==packets);
        assert forall|i:int|0<=i<order.len() implies #[trigger] order@[i]<order.len()-i by {}
    }
    let ghost packets=super::items(&detached,slots);
    let (others,asked,_last,receipt,log)=close_to_receipt(&mut lane,&mut detached,&order,&Vec::new(),
        0,false,0,destruction,observer,cancelled,mode,Ghost(original),Ghost(stopped),
        Ghost(w),Ghost(1nat),Ghost(slots),Ghost(empty),Ghost(empty));
    assert(others.len()==0 && !asked && lane.live==0 && detached.len==0);
    assert(super::super::retirement_entry(packets,order@,log@,0));
    (wake,receipt.0,receipt.1,receipt.2,receipt.3,receipt.4)
}

// Until the newly appended packet is selected, every earlier removal
// is strictly before it. Its index is always the last remaining one.
#[verifier::spinoff_prover]
fn locate_tail<T>(order:&Vec<usize>,Ghost(before):Ghost<Seq<T>>,Ghost(packet):Ghost<T>)
        ->(at:usize)
    requires order.len()==before.len()+1,
        forall|i:int| 0<=i<order.len() ==> #[trigger] order@[i]<order.len()-i,
    ensures at<order.len(),({
        let batch=super::super::pending_batch(before.push(packet),order@,at as nat);
        &&& order@[at as int]<batch.len()
        &&& batch[order@[at as int] as int]==packet
    }),
{
    let ghost source=before.push(packet);
    let mut i=0usize;
    while i<order.len()-1
        invariant source==before.push(packet),i<order.len(),({
            let batch=super::super::pending_batch(source,order@,i as nat);
            &&& batch.len()+i==order.len()
            &&& batch[batch.len()-1]==packet
        }),
            forall|j:int| 0<=j<order.len() ==> #[trigger] order@[j]<order.len()-j,
        decreases order.len()-i,
    {
        let key=order[i];
        if key==order.len()-i-1 {
            proof {
                let batch=super::super::pending_batch(before.push(packet),order@,i as nat);
                assert(order@[i as int]==key);
                assert(key==batch.len()-1);
                assert(batch[key as int]==packet);
            }
            return i;
        }
        proof {
            let rest=super::super::pending_batch(source,order@,i as nat);
            let next=super::super::pending_batch(source,order@,(i+1) as nat);
            assert(key<rest.len()-1);
            assert(next==rest.remove(key as int));
            assert(next[next.len()-1]==rest[rest.len()-1]);
        }
        i+=1;
    }
    assert(order@[i as int]==0);
    i
}

// Admit one fresh packet into an arbitrary consistent worker, then
// close it without an intervening dispatch. The order may name any
// sequence of valid removals, including storage order after slot reuse.
#[verifier::spinoff_prover]
fn append_and_close<F,H,P,O>(q:&mut super::AdmissionDeque<Retired<F>>,live:&mut usize,returned:usize,
        order:&Vec<usize>,drains:&Vec<bool>,waiter:Option<H>,body:F,serial:u64,movable:bool,
        destruction:Result<(),P>,observer:Option<O>,cancelled:bool,mode:Observation<O>,
        Ghost(run):Ghost<Fleet>,Ghost(w):Ghost<nat>,Ghost(cap):Ghost<nat>,
        Ghost(s):Ghost<Seq<usize>>,Ghost(f):Ghost<Seq<usize>>,Ghost(m):Ghost<Seq<usize>>)
        ->(out:(Vec<Retired<F>>,Option<H>,(u64,F,Sink<(),P>,Option<O>,Option<O>),Ghost<Fleet>))
    requires consistent(run,cap),super::carries(old(q),s,f,m,run,w,*old(live),returned),
        old(q).cells.len()<usize::MAX,!run.workers[w].closed,run.workers[w].live<cap,
        !run.jobs.contains_key(super::identity(w,(movable,(),serial))),
        order.len()==s.len()+1,
        forall|i:int|0<=i<order.len() ==> #[trigger] order@[i]<order.len()-i,
    ensures final(q).len==0,*final(live)+returned+s.len()==*old(live),out.0.len()==s.len(),
        out.1==waiter,out.2.0==serial,out.2.1==body,selected(out.2.2,None,destruction),
        (out.2.3,out.2.4)==expected_routes(observer,mode),
        consistent(out.3@,cap),out.3@.workers.contains_key(w),out.3@.workers[w].queued.is_empty(),
{
    let ghost before=super::items(q,s);
    let ghost slot=super::fresh(q);
    let ghost original=body;
    let packet=(movable,super::Storage::create(body),serial);
    let ghost job=super::identity(w,packet);
    let ghost admitted=evolve(run,job,Action::Admit);
    let ghost stopped=evolve(admitted,job,Action::Stop(w));
    let handle=super::issue_link(q,live,returned,packet,Ghost(s),Ghost(f),Ghost(m),
        Ghost(run),Ghost(w),Ghost(cap));
    let ghost ids=s.push(slot);
    let ghost holes=super::remaining(f);
    let ghost moves=super::added(s,m,slot,movable);
    let mut lane=crate::Locked::<super::Storage<F>,H>{
        refusing:false,closed:false,live:*live,movable:q.movable,queue:Vec::new(),
        waiter:waiter,work:true,idle:false,
    };
    let wake=super::super::stop_entry(&mut lane);
    let mut detached=super::start(Ghost(w));
    std::mem::swap(q,&mut detached);
    proof {
        preserve(admitted,cap,job,Action::Stop(w));
        assert(super::carries(&detached,ids,holes,moves,admitted,w,*live,0));
        assert(super::super::retiring(lane,super::items(&detached,ids),stopped.workers[w],0));
    }
    let at=locate_tail::<Retired<F>>(order,Ghost(before),Ghost(packet));
    let (others,asked,last,receipt,log)=close_to_receipt(&mut lane,&mut detached,order,drains,
        0,false,at,destruction,observer,cancelled,mode,Ghost(original),Ghost(stopped),
        Ghost(w),Ghost(cap),Ghost(ids),Ghost(holes),Ghost(moves));
    assert(super::super::retirement_entry(before.push(packet),order@,log@,at as int));
    assert(receipt.0==handle);
    *live=lane.live;
    (others,wake,receipt,last)
}
}
}
